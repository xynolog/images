//! One unit of a `mark` job: one walk over the whole text, asking for one
//! thing.

use std::collections::HashSet;

use serde_json::Value;
use tokio::sync::watch;
use xynolog::annotations::reconcile;
use xynolog::errors::SpanRefusal;
use xynolog::text_offsets::Offsets;
use xynolog::types::{
    Annotation, AnnotationBodies, AnnotationBody, AnnotationId, AssessingJobParams, BodyPurpose,
    CommentingJobParams, HighlightingJobParams, KbDid, LinkingJobParams, Motivation, TagCategory,
    TagSchema, TaggingJobParams, TextSpan, UnitCursor,
};
use xynolog_inference::client::InferenceClient;
use xynolog_text::estimate_tokens;

use super::{plain, textual};
use crate::anchor_audit::note_anchor;
use crate::answer_formats::AnswerFormat;
use crate::chunk_plan::{
    AdaptiveChunk, ChunkCallResult, ChunkWalk, Counted, DetectionBudget, assert_not_truncated,
    call_chunk_subdividing, derive_detection_budget,
};
use crate::chunk_size::CallOutcome;
use crate::failure::{CallError, UnderReportedPiece, WorkError};
use crate::inference_call::bounded_generate_structured;
use crate::mentions::{held_to_count, read_mentions};
use crate::parsers::{read_assessments, read_comments, read_highlights, read_tags};
use crate::prompts::{
    assessment_prompt, comment_prompt, count_prompt, highlight_prompt, mention_prompt, tag_prompt,
};
use crate::said;
use crate::source::Source;
use crate::telemetry::DetectionLabel;

/// The temperature of every call a detection makes: the same text is to be
/// read the same way twice.
pub(crate) const DETECTION_TEMPERATURE: f64 = 0.0;

/// The most a count may answer: one element of one number, with the white
/// space a model may lay it out in.
pub(crate) const COUNT_MAX_TOKENS: u64 = 32;

/// What a unit asks of each piece of its text.
pub(super) enum Asks<'a> {
    Highlights(&'a HighlightingJobParams),
    Comments(&'a CommentingJobParams),
    Assessments(&'a AssessingJobParams),
    /// The passages that serve as one category of the job's schema. The
    /// category is the schema's own word and not the model's.
    Tags {
        params: &'a TaggingJobParams,
        schema: &'a TagSchema,
        category: &'a TagCategory,
    },
    /// The mentions of one entity type. One call could ask for several, and
    /// its reply would repeat the spans of each: a unit is one type's.
    Mentions {
        params: &'a LinkingJobParams,
        entity_type: &'a str,
    },
}

/// What a reply's elements came to: an annotation of each proposal the text
/// holds, in their order, and how many proposals it holds nowhere.
struct Made {
    annotations: Vec<Annotation>,
    nowhere: u64,
}

impl Asks<'_> {
    /// What its calls and its anchors are counted under.
    fn label(&self) -> DetectionLabel {
        match self {
            Asks::Highlights(_) => DetectionLabel::Highlight,
            Asks::Comments(_) => DetectionLabel::Comment,
            Asks::Assessments(_) => DetectionLabel::Assessment,
            Asks::Tags { .. } => DetectionLabel::Tag,
            Asks::Mentions { .. } => DetectionLabel::Reference,
        }
    }

    /// Whose a reply is said to be, where one is refused.
    fn whose(&self) -> String {
        match self {
            Asks::Mentions { .. } => "Entity extraction".to_owned(),
            Asks::Highlights(_) | Asks::Comments(_) | Asks::Assessments(_) | Asks::Tags { .. } => {
                format!("{} detection", self.label().as_str())
            }
        }
    }

    fn answered_in(&self) -> AnswerFormat {
        match self {
            Asks::Highlights(_) => AnswerFormat::Highlighting,
            Asks::Comments(_) => AnswerFormat::Commenting,
            Asks::Assessments(_) => AnswerFormat::Assessing,
            Asks::Tags { .. } => AnswerFormat::Tagging,
            Asks::Mentions { .. } => AnswerFormat::Linking,
        }
    }

    fn prompt(&self, piece: &str) -> String {
        match self {
            Asks::Highlights(params) => highlight_prompt(piece, params),
            Asks::Comments(params) => comment_prompt(piece, params),
            Asks::Assessments(params) => assessment_prompt(piece, params),
            Asks::Tags {
                params,
                schema,
                category,
            } => tag_prompt(piece, schema, category, params.source_language.as_deref()),
            Asks::Mentions {
                params,
                entity_type,
            } => mention_prompt(
                piece,
                &[entity_type],
                params.include_descriptive_references == Some(true),
                params.source_language.as_deref(),
            ),
        }
    }

    /// Read a reply's `elements`, look for each proposal in the whole text,
    /// and build the annotation of each one found.
    ///
    /// A highlight has no body. A comment's is a list of one body of text. An
    /// assessment's is one body and no list: whoever reads one reads its
    /// `value` straight off the body. A tag's is the category, and the
    /// schema's id, which is the one trace of which schema a tag is of. A
    /// reference's is a list of one body that tags the entity type, and it is
    /// what a later binding adds the linked resource to.
    fn made_of(
        &self,
        kb: &KbDid,
        elements: &[Value],
        source: &Source<'_>,
    ) -> Result<Made, SpanRefusal> {
        let text = source.text();
        match self {
            Asks::Highlights(_) => {
                let read = read_highlights(kb, elements, text);
                made(read.matches, read.dropped, |span| {
                    source.annotation(Motivation::Highlighting, &span, None)
                })
            }
            Asks::Comments(params) => {
                let read = read_comments(kb, elements, text);
                let language = params.language.as_deref();
                made(read.matches, read.dropped, |found| {
                    let body = textual(&found.comment, BodyPurpose::Commenting, language);
                    let body = AnnotationBodies::List(vec![body]);
                    source.annotation(Motivation::Commenting, &found.span, Some(body))
                })
            }
            Asks::Assessments(params) => {
                let read = read_assessments(kb, elements, text);
                let language = params.language.as_deref();
                made(read.matches, read.dropped, |found| {
                    let body = textual(&found.assessment, BodyPurpose::Assessing, language);
                    let body = AnnotationBodies::AnnotationBody(body);
                    source.annotation(Motivation::Assessing, &found.span, Some(body))
                })
            }
            Asks::Tags {
                params,
                schema,
                category,
            } => {
                let read = read_tags(kb, elements, text, &category.name);
                let language = params.language.as_deref();
                made(read.matches, read.dropped, |found| {
                    let of_the_schema = plain(&schema.id, BodyPurpose::Classifying);
                    let body = AnnotationBodies::List(vec![
                        textual(&found.category, BodyPurpose::Tagging, language),
                        AnnotationBody::TextualBody(of_the_schema),
                    ]);
                    source.annotation(Motivation::Tagging, &found.span, Some(body))
                })
            }
            Asks::Mentions {
                params,
                entity_type,
            } => {
                let read = read_mentions(elements, &[entity_type]);
                // A mention of another type was proposed and makes nothing: it is counted with those whose text is
                // nowhere.
                let mut nowhere = read.dropped;
                let mut spans = Vec::new();
                for mention in read.mentions {
                    let Some(found) = reconcile(text, &mention.quoted) else {
                        said::mention_not_found(&mention.quoted.exact, &mention.entity_type)
                            .write();
                        nowhere += 1;
                        continue;
                    };
                    note_anchor(kb, self.label(), &mention.quoted.exact, &found);
                    spans.push(TextSpan::from(found));
                }
                let language = params.language.as_deref();
                made(spans, nowhere, |span| {
                    let body = textual(entity_type, BodyPurpose::Tagging, language);
                    let body = AnnotationBodies::List(vec![body]);
                    source.annotation(Motivation::Linking, &span, Some(body))
                })
            }
        }
    }
}

fn made<Found>(
    found: Vec<Found>,
    nowhere: u64,
    annotation: impl Fn(Found) -> Result<Annotation, SpanRefusal>,
) -> Result<Made, SpanRefusal> {
    Ok(Made {
        annotations: found
            .into_iter()
            .map(annotation)
            .collect::<Result<_, _>>()?,
        nowhere,
    })
}

/// What takes the repeats out of each piece's annotations, over the pieces of
/// one unit, or of one job whose units share a motivation.
///
/// Two annotations alike in motivation, place and body are one, and that is
/// what an annotation's id is worked out from: the second of an id is a
/// repeat. Two things make them. Pieces overlap, so a span at a cut is
/// proposed twice. And each proposal is looked for in the text alone, so
/// several of the same words, with nothing to tell them apart, are found at
/// the first place the text has them. Two annotations of one place with
/// different bodies are not repeats: one name as two entity types, two
/// comments on one passage.
#[derive(Default)]
pub(super) struct Seen(HashSet<AnnotationId>);

impl Seen {
    fn less_repeats(&mut self, mut annotations: Vec<Annotation>) -> Vec<Annotation> {
        annotations.retain(|annotation| self.0.insert(annotation.id.clone()));
        annotations
    }
}

/// What a unit tells of itself while a piece of it is asked about.
pub(super) enum Told {
    /// It stands at this share of the text, from 0 to 1: said at each
    /// boundary between pieces, and every fifteen seconds while a piece is
    /// with the model.
    At(f64),
    /// A piece is accepted, and a count says this many mentions are in it.
    Counted(u64),
    /// A piece is accepted with its check not run: its count failed, or
    /// answered none.
    Unchecked,
    /// A piece is accepted though its count says more was there.
    UnderReported(UnderReportedPiece),
}

/// What a unit has counted, over every attempt, and where its walk stands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) struct Counts {
    /// The offset the unit's next piece starts at, or the length of the text
    /// after its last.
    next: u64,
    pub found: u64,
    pub emitted: u64,
    pub errors: u64,
}

/// What one piece gave.
pub(super) struct Piece {
    /// The annotations to commit: the piece's, less the repeats.
    pub annotations: Vec<Annotation>,
    /// What the piece's reply proposed.
    pub found: u64,
    /// How many of those made no annotation.
    pub errors: u64,
    /// The unit's cursor once the piece is committed.
    pub cursor: UnitCursor,
}

/// A unit being walked. Whoever walks it takes a piece, commits it, and takes
/// the next, until there is none: at the end of the text, or at a
/// cancellation, which [`Unit::is_finished`] tells apart.
pub(super) struct Unit<'a, Model> {
    kb: &'a KbDid,
    model: &'a Model,
    source: &'a Source<'a>,
    asks: Asks<'a>,
    cancelled: watch::Receiver<bool>,
    budget: DetectionBudget,
    left: Option<&'a UnitCursor>,
    last: Option<(AdaptiveChunk, CallOutcome)>,
    pub counts: Counts,
}

impl<'a, Model: InferenceClient> Unit<'a, Model> {
    /// A unit as its job takes it up: at the cursor an earlier attempt left
    /// it at, counts and all, or at the start of the text with nothing
    /// counted. The model's limits are asked for, and nothing else of it yet.
    pub(super) async fn taken_up(
        kb: &'a KbDid,
        model: &'a Model,
        source: &'a Source<'a>,
        asks: Asks<'a>,
        cancelled: watch::Receiver<bool>,
        left: Option<&'a UnitCursor>,
    ) -> Result<Unit<'a, Model>, WorkError> {
        let limits = model.limits().await.map_err(CallError::from)?;
        let budget = derive_detection_budget(&limits, estimate_tokens(&asks.prompt("")), 1)
            .map_err(CallError::from)?;
        if let Asks::Mentions { entity_type, .. } = asks {
            said::extraction_begun(entity_type, Offsets::of(source.text()).len(), &budget).write();
        }
        Ok(Unit {
            kb,
            model,
            source,
            asks,
            cancelled,
            budget,
            left,
            last: None,
            counts: left.map_or_else(Counts::default, |left| Counts {
                next: left.next,
                found: left.found,
                emitted: left.emitted,
                errors: left.errors,
            }),
        })
    }

    /// Whether the walk has reached the end of the text.
    pub(super) fn is_finished(&self) -> bool {
        self.counts.next >= Offsets::of(self.source.text()).len() as u64
    }

    /// The next piece, asked about and read, or none where the text has ended
    /// or a cancellation has named the job. A piece is cut only once the one
    /// before is done with, at a size its cost decides.
    pub(super) async fn next(
        &mut self,
        seen: &mut Seen,
        tell: &impl Fn(Told),
    ) -> Result<Option<Piece>, WorkError> {
        let walk = ChunkWalk {
            text: self.source.text(),
            budget: &self.budget,
            cancelled: &self.cancelled,
        };
        let chunk = match &self.last {
            None => walk.first(self.left),
            Some((last, outcome)) => {
                let next = walk.after(last, outcome);
                if let Some(chunk) = &next {
                    tell(stands_at(chunk));
                }
                next
            }
        };
        let Some(chunk) = chunk else {
            return Ok(None);
        };
        let asked = call_chunk_subdividing(
            self.kb,
            self.asks.label(),
            &chunk.piece,
            self.budget.overlap,
            |piece| self.ask(&chunk, piece, tell),
            |verdict| tell(Told::UnderReported(verdict)),
            |counted| {
                tell(match counted {
                    Counted::Mentions(mentions) => Told::Counted(mentions),
                    Counted::Nothing => Told::Unchecked,
                });
            },
        )
        .await?;
        let made = self.asks.made_of(self.kb, &asked.items, self.source)?;
        let found = made.annotations.len() as u64 + made.nowhere;
        let annotations = seen.less_repeats(made.annotations);
        self.counts = Counts {
            next: chunk.next,
            found: self.counts.found + found,
            emitted: self.counts.emitted + annotations.len() as u64,
            errors: self.counts.errors + made.nowhere,
        };
        let cursor = UnitCursor {
            next: self.counts.next,
            size: chunk.size,
            found: self.counts.found,
            emitted: self.counts.emitted,
            errors: self.counts.errors,
        };
        self.last = Some((chunk, asked.outcome));
        Ok(Some(Piece {
            annotations,
            found,
            errors: made.nowhere,
            cursor,
        }))
    }

    /// Ask the model about `piece`, `chunk` itself or a part of it.
    async fn ask(
        &self,
        chunk: &AdaptiveChunk,
        piece: String,
        tell: &impl Fn(Told),
    ) -> Result<ChunkCallResult, CallError> {
        let output_budget = self.budget.bounds.output_budget;
        let response = bounded_generate_structured(
            self.kb,
            self.model,
            &self.asks.prompt(&piece),
            output_budget,
            DETECTION_TEMPERATURE,
            self.asks.answered_in().element(),
            // Still with the model, and where the piece began.
            || tell(stands_at(chunk)),
        )
        .await?;
        if let Asks::Mentions { .. } = self.asks {
            said::extraction_answered(chunk, &piece, response.items.len()).write();
        }
        // Before anything is made of it: a reply cut off mid-array still reads as an array.
        assert_not_truncated(
            &response.stop_reason,
            &self.asks.whose(),
            chunk.at,
            chunk.total_chars,
            output_budget,
        )?;
        // A reply that was read whole may still have missed mentions, and only a count can say so. Whether one is asked
        // for is the provider's to say.
        let counted = match self.asks {
            Asks::Mentions { entity_type, .. } if self.model.verify_detection_yield() => {
                let asked = bounded_generate_structured(
                    self.kb,
                    self.model,
                    &count_prompt(&piece, &[entity_type]),
                    COUNT_MAX_TOKENS,
                    DETECTION_TEMPERATURE,
                    AnswerFormat::Count.element(),
                    || {},
                )
                .await;
                Some(held_to_count(asked, &piece, &response.items)?)
            }
            _ => None,
        };
        Ok(ChunkCallResult {
            items: response.items,
            usage: response.usage,
            counted,
        })
    }
}

/// Where the job stands while `chunk` is asked about: where the chunk begins.
fn stands_at(chunk: &AdaptiveChunk) -> Told {
    Told::At(chunk.at as f64 / chunk.total_chars as f64)
}
