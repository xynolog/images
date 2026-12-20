//! Tagging: a tag on each passage that serves as one of the job's categories
//! of its schema.
//!
//! Each category is a unit of its own, taken in the job's order, each over
//! the whole text: one cursor for them all would skip text for every category
//! but one.

use std::collections::BTreeMap;

use xynolog::types::{
    JobProgress, JobProgressAnalyzingTags, JobProgressCompleteCreated,
    JobProgressCompletedItemsItem, JobProgressCreatingTagAnnotations, JobProgressCurrent,
    JobProgressCurrentKind, JobProgressLoading, JobProgressMessage, MarkJobDone, Motivation,
    TagSchema, TaggingJobParams,
};
use xynolog_inference::client::InferenceClient;

use super::unit::{Asks, Seen, Told, Unit};
use super::{Marking, any};
use crate::failure::{UnknownCategory, WorkError};
use crate::reports::{percentage, report};
use crate::work::Ended;

impl<Model: InferenceClient> Marking<'_, Model> {
    pub(super) async fn tagged(
        &self,
        params: &TaggingJobParams,
        schema: &TagSchema,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let analyzing =
            || JobProgressMessage::JobProgressAnalyzingTags(JobProgressAnalyzingTags::new());
        let loading = JobProgressMessage::JobProgressLoading(JobProgressLoading::new());
        self.reports.say(report(10.0, loading));
        self.reports.say(report(30.0, analyzing()));

        // One for every category: they share a motivation, and a tag's body states its category, so only true repeats are
        // taken out.
        let mut seen = Seen::default();
        // What earlier attempts committed is the job's too. What they found, and what made nothing, is added a category at
        // a time, below.
        let cursors = self.job.record().unit_cursors.values();
        let mut created: u64 = cursors.map(|cursor| cursor.emitted).sum();
        let (mut found, mut errors) = (0, 0);
        let mut by_category: BTreeMap<String, u64> = BTreeMap::new();
        let mut completed: Vec<JobProgressCompletedItemsItem> = Vec::new();
        // The categories whose walk reached the end of the text: what a cancellation names.
        let mut finished = Vec::new();

        let total = params.categories.len();
        for (place, name) in params.categories.iter().enumerate() {
            // Between 30 and 60, by the categories done and how far through this one the job is.
            let say = |share: f64| {
                let at = percentage(30, 30, (place as f64 + share) / total as f64);
                self.reports.say(JobProgress {
                    current: Some(JobProgressCurrent {
                        kind: JobProgressCurrentKind::Category,
                        value: name.clone(),
                    }),
                    processed: Some(place as u64),
                    total: Some(total as u64),
                    completed_items: Some(completed.clone()),
                    ..report(at, analyzing())
                });
            };
            say(0.0);
            let Some(category) = schema.tags.iter().find(|tag| tag.name == *name) else {
                return Err(WorkError::UnknownCategory(UnknownCategory {
                    category: name.clone(),
                    schema_id: schema.id.clone(),
                }));
            };
            let asks = Asks::Tags {
                params,
                schema,
                category,
            };
            let (kb, model, cancelled) = (self.at.kb, self.at.model, self.job.cancelled());
            let left = self.left(name);
            let mut unit = Unit::taken_up(kb, model, self.source, asks, cancelled, left).await?;
            // What earlier attempts committed for this category is in the count by category, as it is in the job's. It is
            // put there once: a category the job names twice is walked twice, and its cursor counted once.
            if unit.counts.emitted > 0 {
                by_category
                    .entry(name.clone())
                    .or_insert(unit.counts.emitted);
            }
            let tell = |told| match told {
                Told::At(share) => say(share),
                Told::Counted(_) | Told::Unchecked | Told::UnderReported(_) => {}
            };
            while let Some(piece) = unit.next(&mut seen, &tell).await? {
                // By category, what is committed: the repeats are out.
                let emitted = piece.annotations.len() as u64;
                if emitted > 0 {
                    *by_category.entry(name.clone()).or_default() += emitted;
                }
                created += emitted;
                let message = JobProgressCreatingTagAnnotations::new(created);
                let message = JobProgressMessage::JobProgressCreatingTagAnnotations(message);
                self.reports.say(report(60.0, message));
                self.commit(name, piece.annotations, piece.cursor).await?;
            }
            if unit.is_finished() {
                finished.push(name.clone());
            }
            if self.cancelled() {
                return Ok(Ended::Cancelled(finished));
            }
            found += unit.counts.found;
            errors += unit.counts.errors;
            completed.push(JobProgressCompletedItemsItem::new(name, unit.counts.found));
        }

        let message = JobProgressCompleteCreated::new(created, Motivation::Tagging);
        let message = JobProgressMessage::JobProgressCompleteCreated(message);
        self.reports.say(report(100.0, message));
        Ok(Ended::Completed(MarkJobDone {
            errors: any(errors),
            by_category: Some(by_category),
            ..MarkJobDone::new(found, created)
        }))
    }
}
