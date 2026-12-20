//! Linking: a reference at each mention of one of the job's entity types,
//! linked to nothing yet.
//!
//! Each entity type is a unit of its own, with its own extraction, its own
//! commits and its own cursor, and as many are with the model at once as the
//! provider says it has room for. Once a type's last piece is committed the
//! type is said to be finished, and not before: a type whose commit failed is
//! not finished, and a later attempt does it again.

use std::sync::{Mutex, MutexGuard};

use futures::{StreamExt, TryStreamExt, stream};
use xynolog::types::{
    JobProgress, JobProgressCompleteCreated, JobProgressCompletedItemsItem,
    JobProgressCompletedItemsItemUnderReported, JobProgressCurrent, JobProgressCurrentKind,
    JobProgressDetectingEntities, JobProgressLoading, JobProgressMessage,
    JobProgressRequestParamsItem, JobProgressRequestParamsItemLabel, LinkingJobParams, MarkJobDone,
    Motivation,
};
use xynolog_inference::client::InferenceClient;

use super::unit::{Asks, Seen, Told, Unit};
use super::{Marking, any};
use crate::failure::{UnderReportedPiece, WorkError};
use crate::reports::{percentage, report};
use crate::work::Ended;

/// What a linking job has counted so far, over every entity type and, where
/// it does not say otherwise, over every attempt.
struct Linked {
    found: u64,
    emitted: u64,
    errors: u64,
    /// What the counts of the pieces accepted so far come to. Nought until a
    /// piece is counted, and of this attempt alone.
    expected: u64,
    /// The pieces kept though under-reported, and those kept with their check
    /// not run. Of this attempt alone.
    under_reported_pieces: u64,
    unchecked_pieces: u64,
    /// How many entity types are finished. One that nothing says what it
    /// found is among them, and is not listed below.
    finished: u64,
    /// What each finished type came to, in the order they finished.
    completed: Vec<JobProgressCompletedItemsItem>,
    /// The types this attempt finished, in the order they finished.
    finished_now: Vec<String>,
}

/// A linking job as its types are worked on, several at once.
struct Linking<'a, Model> {
    job: &'a Marking<'a, Model>,
    params: &'a LinkingJobParams,
    linked: Mutex<Linked>,
}

impl<Model: InferenceClient> Marking<'_, Model> {
    pub(super) async fn linked(
        &self,
        params: &LinkingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let loading = JobProgressMessage::JobProgressLoading(JobProgressLoading::new());
        let mut begun = report(10.0, loading);
        begun.request_params = asked_with(params);
        self.reports.say(begun);

        let record = self.job.record();
        // The types an earlier attempt finished are the job's all the same: they are among the finished from the first
        // report, in the job's order, each with what its cursor counted. One the record holds no cursor for is
        // finished, and nothing says what it found.
        let (earlier, left): (Vec<&String>, Vec<&String>) = params
            .entity_types
            .iter()
            .partition(|entity_type| record.completed_units.contains(entity_type));
        // A cursor is held for every unit the job has begun, the finished among them, so the counts are the whole job's
        // from the first report.
        let cursors = || record.unit_cursors.values();
        let linking = Linking {
            job: self,
            params,
            linked: Mutex::new(Linked {
                found: cursors().map(|cursor| cursor.found).sum(),
                emitted: cursors().map(|cursor| cursor.emitted).sum(),
                errors: cursors().map(|cursor| cursor.errors).sum(),
                expected: 0,
                under_reported_pieces: 0,
                unchecked_pieces: 0,
                finished: earlier.len() as u64,
                completed: earlier
                    .into_iter()
                    .filter_map(|entity_type| {
                        let ended = self.left(entity_type)?;
                        Some(completed(entity_type, ended.found, ended.emitted, None))
                    })
                    .collect(),
                finished_now: Vec::new(),
            }),
        };
        let types: Vec<_> = left
            .into_iter()
            .map(|entity_type| linking.link(entity_type))
            .collect();
        // The first type to fail fails the job, and ends whatever the others are doing.
        stream::iter(types)
            .buffer_unordered(self.at.model.max_concurrency().max(1))
            .try_collect::<()>()
            .await?;

        let linked = linking.linked.into_inner().expect("no type panicked");
        if self.cancelled() {
            return Ok(Ended::Cancelled(linked.finished_now));
        }
        let created = JobProgressCompleteCreated::new(linked.emitted, Motivation::Linking);
        self.reports.say(JobProgress {
            entities_expected: any(linked.expected),
            completed_items: Some(linked.completed),
            request_params: asked_with(params),
            ..report(
                100.0,
                JobProgressMessage::JobProgressCompleteCreated(created),
            )
        });
        Ok(Ended::Completed(MarkJobDone {
            errors: any(linked.errors),
            under_reported_pieces: any(linked.under_reported_pieces),
            unchecked_pieces: any(linked.unchecked_pieces),
            ..MarkJobDone::new(linked.found, linked.emitted)
        }))
    }
}

impl<Model: InferenceClient> Linking<'_, Model> {
    async fn link(&self, entity_type: &str) -> Result<(), WorkError> {
        // A type with no name is none to ask about, and one whose turn comes once the job is cancelled is not begun.
        if entity_type.is_empty() || self.job.cancelled() {
            return Ok(());
        }
        self.say_where_it_stands(entity_type);

        let asks = Asks::Mentions {
            params: self.params,
            entity_type,
        };
        let (at, left) = (self.job.at, self.job.left(entity_type));
        let cancelled = self.job.job.cancelled();
        let mut unit =
            Unit::taken_up(at.kb, at.model, self.job.source, asks, cancelled, left).await?;
        let mut seen = Seen::default();
        let under_reported = Mutex::new(None);
        let tell = |told| match told {
            // While a piece is with the model, and at each boundary between pieces, the job says again where it stands.
            Told::At(_) => self.say_where_it_stands(entity_type),
            Told::Counted(mentions) => {
                self.counted().expected += mentions;
                self.say_where_it_stands(entity_type);
            }
            Told::Unchecked => self.counted().unchecked_pieces += 1,
            Told::UnderReported(verdict) => {
                let mut sum = under_reported.lock().expect("nothing panics over a sum");
                *sum = Some(added(sum.take(), verdict));
            }
        };
        while let Some(piece) = unit.next(&mut seen, &tell).await? {
            let emitted = piece.annotations.len() as u64;
            self.job
                .commit(entity_type, piece.annotations, piece.cursor)
                .await?;
            {
                let mut linked = self.counted();
                linked.found += piece.found;
                linked.emitted += emitted;
                linked.errors += piece.errors;
            }
            self.say_unless_cancelled(entity_type);
        }
        // A cancellation stopped the type with text left: it is not finished.
        if !unit.is_finished() {
            return Ok(());
        }
        // Every piece of the type is committed. Only now is it finished.
        let checkpoint = self.job.stood.finished(entity_type);
        self.job.job.checkpoint(checkpoint).await?;
        let kept = under_reported
            .into_inner()
            .expect("nothing panics over a sum");
        {
            let mut linked = self.counted();
            linked.finished += 1;
            linked.finished_now.push(entity_type.to_owned());
            linked.under_reported_pieces += kept.as_ref().map_or(0, |kept| kept.pieces);
            let counts = unit.counts;
            let item = completed(entity_type, counts.found, counts.emitted, kept);
            linked.completed.push(item);
        }
        self.say_unless_cancelled(entity_type);
        Ok(())
    }

    fn counted(&self) -> MutexGuard<'_, Linked> {
        self.linked.lock().expect("nothing panics over a count")
    }

    /// A cancelled job has stopped with its piece's commit, and says nothing
    /// after it.
    fn say_unless_cancelled(&self, entity_type: &str) {
        if !self.job.cancelled() {
            self.say_where_it_stands(entity_type);
        }
    }

    /// Say where the job stands while it works on `entity_type`. Types finish
    /// in no order, so it is how many are done, and not which.
    fn say_where_it_stands(&self, entity_type: &str) {
        let total = self.params.entity_types.len() as u64;
        let linked = self.counted();
        let message = JobProgressDetectingEntities::new(entity_type);
        let message = JobProgressMessage::JobProgressDetectingEntities(message);
        let at = percentage(20, 60, linked.finished as f64 / total as f64);
        self.job.reports.say(JobProgress {
            current: Some(JobProgressCurrent {
                kind: JobProgressCurrentKind::EntityType,
                value: entity_type.to_owned(),
            }),
            processed: Some(linked.finished),
            total: Some(total),
            entities_found: Some(linked.found),
            entities_expected: any(linked.expected),
            entities_emitted: Some(linked.emitted),
            completed_items: Some(linked.completed.clone()),
            request_params: asked_with(self.params),
            ..report(at, message)
        });
    }
}

/// What a job was asked with, for every report to repeat: its entity types.
fn asked_with(params: &LinkingJobParams) -> Option<Vec<JobProgressRequestParamsItem>> {
    Some(vec![JobProgressRequestParamsItem {
        label: JobProgressRequestParamsItemLabel::EntityTypes,
        value: params.entity_types.join(", "),
    }])
}

/// What a finished entity type came to.
fn completed(
    entity_type: &str,
    found: u64,
    persisted: u64,
    under_reported: Option<JobProgressCompletedItemsItemUnderReported>,
) -> JobProgressCompletedItemsItem {
    JobProgressCompletedItemsItem {
        persisted_count: Some(persisted),
        under_reported,
        ..JobProgressCompletedItemsItem::new(entity_type, found)
    }
}

/// The under-reports of a type with one more of them.
fn added(
    sum: Option<JobProgressCompletedItemsItemUnderReported>,
    verdict: UnderReportedPiece,
) -> JobProgressCompletedItemsItemUnderReported {
    let (pieces, found, counted) =
        sum.map_or((0, 0, 0), |sum| (sum.pieces, sum.found, sum.counted));
    JobProgressCompletedItemsItemUnderReported {
        pieces: pieces + 1,
        found: found + verdict.found,
        counted: counted + verdict.counted,
    }
}
