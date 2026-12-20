//! Highlighting, commenting and assessing: a job of one unit, named by its
//! motivation.

use xynolog::types::{
    AssessingJobParams, CommentingJobParams, HighlightingJobParams, JobProgressAnalyzing,
    JobProgressCompleteCreated, JobProgressCreatingAnnotations, JobProgressLoading,
    JobProgressMessage, JobProgressRequestParamsItem, JobProgressRequestParamsItemLabel,
    MarkJobDone, Motivation,
};
use xynolog_inference::client::InferenceClient;

use super::unit::{Asks, Seen, Told, Unit};
use super::{Marking, any};
use crate::failure::WorkError;
use crate::numbers::written;
use crate::reports::{percentage, report};
use crate::work::Ended;

/// What a job was asked with, for every report to repeat: its instructions,
/// its tone and its density, those it has, in that order.
///
/// The words are the job's own, less the white space at their ends, and
/// blank ones are not said. `None` for a job that has none of the three: a
/// report then states no such list, where an empty one would be shown as an
/// empty box.
fn asked_with(
    instructions: Option<&str>,
    tone: Option<&str>,
    density: Option<f64>,
) -> Option<Vec<JobProgressRequestParamsItem>> {
    use JobProgressRequestParamsItemLabel::{Density, Instructions, Tone};
    let item = |label, value| JobProgressRequestParamsItem { label, value };
    let words = |label, words: Option<&str>| {
        let words = words?.trim();
        (!words.is_empty()).then(|| item(label, words.to_owned()))
    };
    let density = density.map(|density| item(Density, written(density)));
    let asked: Vec<_> = [
        words(Instructions, instructions),
        words(Tone, tone),
        density,
    ]
    .into_iter()
    .flatten()
    .collect();
    (!asked.is_empty()).then_some(asked)
}

impl<Model: InferenceClient> Marking<'_, Model> {
    pub(super) async fn highlighted(
        &self,
        params: &HighlightingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let asked = asked_with(params.instructions.as_deref(), None, params.density);
        self.passages(Motivation::Highlighting, Asks::Highlights(params), asked)
            .await
    }

    pub(super) async fn commented(
        &self,
        params: &CommentingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let tone = params.tone.map(|tone| tone.as_str());
        let asked = asked_with(params.instructions.as_deref(), tone, params.density);
        self.passages(Motivation::Commenting, Asks::Comments(params), asked)
            .await
    }

    pub(super) async fn assessed(
        &self,
        params: &AssessingJobParams,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let tone = params.tone.map(|tone| tone.as_str());
        let asked = asked_with(params.instructions.as_deref(), tone, params.density);
        self.passages(Motivation::Assessing, Asks::Assessments(params), asked)
            .await
    }

    async fn passages(
        &self,
        motivation: Motivation,
        asks: Asks<'_>,
        asked_with: Option<Vec<JobProgressRequestParamsItem>>,
    ) -> Result<Ended<MarkJobDone>, WorkError> {
        let name = motivation.as_str();
        let say = |percentage, message| {
            let mut said = report(percentage, message);
            said.request_params = asked_with.clone();
            self.reports.say(said);
        };
        let analyzing = || JobProgressMessage::JobProgressAnalyzing(JobProgressAnalyzing::new());
        let loading = JobProgressMessage::JobProgressLoading(JobProgressLoading::new());
        say(10.0, loading);
        say(30.0, analyzing());

        let left = self.left(name);
        let (kb, model, cancelled) = (self.at.kb, self.at.model, self.job.cancelled());
        let mut unit = Unit::taken_up(kb, model, self.source, asks, cancelled, left).await?;
        let mut seen = Seen::default();
        // Between 30 and 60, by how far through the text the job is.
        let tell = |told| match told {
            Told::At(share) => say(percentage(30, 30, share), analyzing()),
            Told::Counted(_) | Told::Unchecked | Told::UnderReported(_) => {}
        };
        while let Some(piece) = unit.next(&mut seen, &tell).await? {
            let created = JobProgressCreatingAnnotations::new(piece.cursor.emitted);
            say(
                60.0,
                JobProgressMessage::JobProgressCreatingAnnotations(created),
            );
            self.commit(name, piece.annotations, piece.cursor).await?;
        }
        if self.cancelled() {
            // Its one unit is finished, and named, where the piece it was on was the text's last.
            let finished = unit.is_finished().then(|| name.to_owned());
            return Ok(Ended::Cancelled(finished.into_iter().collect()));
        }
        let counts = unit.counts;
        let created = JobProgressCompleteCreated::new(counts.emitted, motivation);
        say(
            100.0,
            JobProgressMessage::JobProgressCompleteCreated(created),
        );
        Ok(Ended::Completed(MarkJobDone {
            errors: any(counts.errors),
            ..MarkJobDone::new(counts.found, counts.emitted)
        }))
    }
}
