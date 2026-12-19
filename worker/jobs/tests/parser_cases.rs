//! What the worker reads from a model's reply, held to Protocol's
//! `specs/src/worker/parser-cases.json`.
//!
//! It is the table every worker runs, so that one reply is read into the
//! same items, or refused the same way, whichever language read it. A case is
//! one piece of work: the whole text is asked about in one call, a stand-in
//! provider answers, and the worker hands on what it read or is refused with a
//! failure.
//!
//! The asking is this runner's: which call is made of the provider, around
//! which words, is not the crate's yet. What is made of each answer, and
//! whether a piece is asked about again, is the crate's.

use std::cell::Cell;
use std::path::Path;

use serde_json::json;
use tokio::sync::watch;
use xynolog::protocol_data::{
    WorkerParserCasesCasesItem, WorkerParserCasesCount, WorkerParserCasesItemsItem,
    WorkerParserCasesMotivation, WorkerParserCasesReadRead, WorkerParserCasesReply,
    worker_parser_cases,
};
use xynolog::types::{InferenceLimits, KbDid, QuotedText, TextSpan};
use xynolog_inference::client::{InferenceClient, Limits};
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_inference_drivers::mock::{MockInferenceClient, Replies};
use xynolog_worker_jobs::answer_formats::AnswerFormat;
use xynolog_worker_jobs::chunk_plan::{
    ChunkCallResult, ChunkWalk, Counted, assert_not_truncated, call_chunk_subdividing,
    derive_detection_budget,
};
use xynolog_worker_jobs::failure::{CallError, UnderReportedPiece};
use xynolog_worker_jobs::mentions::{Mention, MentionsRead, held_to_count, read_mentions};
use xynolog_worker_jobs::parsers::{
    Anchored, AssessmentMatch, CommentMatch, TagMatch, read_assessments, read_comments,
    read_highlights, read_tags,
};
use xynolog_worker_jobs::telemetry::DetectionLabel;

/// Wide enough that a case's text is a single piece, as the table says of its
/// provider.
fn limits() -> Limits {
    Limits {
        wire: InferenceLimits::new(1_000_000, 1_000_000),
        output_tokens_per_hour: Some(3_600_000_000),
    }
}

/// A provider that answers `text`, whose model stopped for `stop_reason`.
fn answering(text: &str, stop_reason: &str) -> MockInferenceClient {
    MockInferenceClient::new(Replies::of(text, stop_reason), limits())
}

fn count(stated: i64) -> u64 {
    u64::try_from(stated).expect("the table states a count")
}

/// A case, whether its reply is read or refused.
struct Case {
    why: String,
    motivation: WorkerParserCasesMotivation,
    text: String,
    category: Option<String>,
    entity_type: Option<String>,
    reply: WorkerParserCasesReply,
    count: Option<WorkerParserCasesCount>,
    count_calls: Option<i64>,
    calls: i64,
    outcome: Result<WorkerParserCasesReadRead, Refusal>,
}

/// A failure as the table describes one: its name, and its stop reason where
/// it has one.
#[derive(Debug, PartialEq)]
struct Refusal {
    name: String,
    stop_reason: Option<String>,
}

fn case_of(item: WorkerParserCasesCasesItem) -> Case {
    match item {
        WorkerParserCasesCasesItem::Read(case) => Case {
            why: case.why,
            motivation: case.motivation,
            text: case.text,
            category: case.category,
            entity_type: case.entity_type,
            reply: case.reply,
            count: case.count,
            count_calls: case.count_calls,
            calls: case.calls,
            outcome: Ok(case.read),
        },
        WorkerParserCasesCasesItem::Refused(case) => Case {
            outcome: Err(Refusal {
                name: case
                    .refused
                    .name
                    .unwrap_or_else(|| panic!("{}: a refusal with no name", case.why)),
                stop_reason: case.refused.stop_reason,
            }),
            why: case.why,
            motivation: case.motivation,
            text: case.text,
            category: case.category,
            entity_type: case.entity_type,
            reply: case.reply,
            count: case.count,
            count_calls: case.count_calls,
            calls: case.calls,
        },
    }
}

/// What a kind of reply is read as.
#[derive(Debug, PartialEq)]
enum Items {
    Highlights(Anchored<TextSpan>),
    Comments(Anchored<CommentMatch>),
    Assessments(Anchored<AssessmentMatch>),
    Tags(Anchored<TagMatch>),
    Mentions(MentionsRead),
}

/// What the worker handed on of a case's one piece. Nothing is counted,
/// under-reported or unchecked of any call but a linking one.
#[derive(Debug, PartialEq)]
struct HandedOn {
    items: Items,
    counted: Vec<u64>,
    under_reported: Vec<UnderReportedPiece>,
    unchecked: usize,
}

/// What a case states was read.
fn stated(case: &Case, read: &WorkerParserCasesReadRead) -> HandedOn {
    let passages = || {
        read.items.iter().map(|item| match item {
            WorkerParserCasesItemsItem::Passage(passage) => {
                let span = TextSpan {
                    prefix: passage.prefix.clone(),
                    suffix: passage.suffix.clone(),
                    ..TextSpan::new(count(passage.start), count(passage.end), &*passage.exact)
                };
                (span, passage)
            }
            WorkerParserCasesItemsItem::Mention(_) => {
                panic!("{}: a passage is stated with no offsets", case.why)
            }
        })
    };
    let said = |member: &Option<String>| {
        member
            .clone()
            .unwrap_or_else(|| panic!("{}: a passage lacks what was said of it", case.why))
    };
    let dropped = count(read.dropped);
    let items = match case.motivation {
        WorkerParserCasesMotivation::Highlighting => Items::Highlights(Anchored {
            matches: passages().map(|(span, _)| span).collect(),
            dropped,
        }),
        WorkerParserCasesMotivation::Commenting => Items::Comments(Anchored {
            matches: passages()
                .map(|(span, passage)| CommentMatch {
                    span,
                    comment: said(&passage.comment),
                })
                .collect(),
            dropped,
        }),
        WorkerParserCasesMotivation::Assessing => Items::Assessments(Anchored {
            matches: passages()
                .map(|(span, passage)| AssessmentMatch {
                    span,
                    assessment: said(&passage.assessment),
                })
                .collect(),
            dropped,
        }),
        WorkerParserCasesMotivation::Tagging => Items::Tags(Anchored {
            matches: passages()
                .map(|(span, passage)| TagMatch {
                    span,
                    category: said(&passage.category),
                })
                .collect(),
            dropped,
        }),
        WorkerParserCasesMotivation::Linking => Items::Mentions(MentionsRead {
            mentions: read
                .items
                .iter()
                .map(|item| match item {
                    WorkerParserCasesItemsItem::Mention(mention) => Mention {
                        quoted: QuotedText {
                            prefix: mention.prefix.clone(),
                            suffix: mention.suffix.clone(),
                            ..QuotedText::new(&*mention.exact)
                        },
                        entity_type: mention.entity_type.clone(),
                    },
                    WorkerParserCasesItemsItem::Passage(_) => {
                        panic!("{}: a mention is stated with offsets", case.why)
                    }
                })
                .collect(),
            dropped,
        }),
    };
    if case.motivation == WorkerParserCasesMotivation::Linking {
        assert!(
            read.counted.is_some() && read.under_reported.is_some() && read.unchecked.is_some(),
            "{}: a linking case states what was counted, under-reported and unchecked",
            case.why
        );
    }
    HandedOn {
        items,
        counted: read.counted.iter().flatten().copied().map(count).collect(),
        under_reported: read
            .under_reported
            .iter()
            .flatten()
            .map(|verdict| UnderReportedPiece {
                found: count(verdict.found),
                counted: count(verdict.counted),
                piece_chars: count(verdict.piece_chars),
            })
            .collect(),
        unchecked: read.unchecked.map_or(0, count) as usize,
    }
}

/// A failure, described as the table describes one. Any other is no refusal.
fn described(failure: &CallError, why: &str) -> Refusal {
    match failure {
        CallError::Deterministic(_) => Refusal {
            name: "DeterministicJobError".to_owned(),
            stop_reason: None,
        },
        CallError::Inference(InferenceError::StructuredRead(unread)) => Refusal {
            name: "StructuredReadError".to_owned(),
            stop_reason: Some(unread.stop_reason.clone()),
        },
        other => panic!("{why}: no case is refused with {other:?}"),
    }
}

/// Ask about a case's text as the table says, and answer what was handed on
/// or refused, how many times the model was asked for items, and how many
/// times for a count.
async fn run(case: &Case) -> (Result<HandedOn, Refusal>, usize, usize) {
    let kb = KbDid::new("did:web:parser.example").expect("a knowledge base's DID");
    let (label, format) = match case.motivation {
        WorkerParserCasesMotivation::Highlighting => {
            (DetectionLabel::Highlight, AnswerFormat::Highlighting)
        }
        WorkerParserCasesMotivation::Commenting => {
            (DetectionLabel::Comment, AnswerFormat::Commenting)
        }
        WorkerParserCasesMotivation::Assessing => {
            (DetectionLabel::Assessment, AnswerFormat::Assessing)
        }
        WorkerParserCasesMotivation::Tagging => (DetectionLabel::Tag, AnswerFormat::Tagging),
        WorkerParserCasesMotivation::Linking => (DetectionLabel::Reference, AnswerFormat::Linking),
    };
    let model = match &case.reply {
        WorkerParserCasesReply::Elements(reply) => {
            answering(&json!(reply.elements).to_string(), &reply.stop_reason)
        }
        WorkerParserCasesReply::Text(reply) => answering(&reply.text, &reply.stop_reason),
    };
    // Asked of a client of its own, so that each is answered by its own script; `None` where the script is a failure.
    let counter = case.count.as_ref().map(|scripted| match scripted {
        WorkerParserCasesCount::Elements(reply) => Some(answering(
            &json!(reply.elements).to_string(),
            &reply.stop_reason,
        )),
        WorkerParserCasesCount::Text(reply) => Some(answering(&reply.text, &reply.stop_reason)),
        WorkerParserCasesCount::Fails(_) => None,
    });

    let budget = derive_detection_budget(&limits(), 0, 1).expect("the window is wide");
    let output_budget = budget.bounds.output_budget;
    let (_job, cancelled) = watch::channel(false);
    let walk = ChunkWalk {
        text: &case.text,
        budget: &budget,
        cancelled: &cancelled,
    };
    let chunk = walk.first(None).expect("a case's text has a first piece");
    let (mut counted, mut under_reported) = (Vec::new(), Vec::new());
    let count_calls = Cell::new(0);
    let (model, counter, count_calls) = (&model, &counter, &count_calls);
    let (at, total_chars) = (chunk.at, chunk.total_chars);
    let asked = call_chunk_subdividing(
        &kb,
        label,
        &chunk.piece,
        budget.overlap,
        |piece: String| async move {
            let response = model
                .generate_structured(&piece, output_budget, 0.0, format.element())
                .await?;
            assert_not_truncated(
                &response.stop_reason,
                "The case's",
                at,
                total_chars,
                output_budget,
            )?;
            // The provider verifies yield exactly when the case scripts a count.
            let counted = match counter {
                None => None,
                Some(counter) => {
                    count_calls.set(count_calls.get() + 1);
                    let asked = match counter {
                        Some(counter) => counter
                            .generate_structured(&piece, 32, 0.0, AnswerFormat::Count.element())
                            .await
                            .map_err(CallError::from),
                        None => Err(CallError::from(InferenceError::from(
                            ProviderStatusError::new("scripted by the table".to_owned(), 500),
                        ))),
                    };
                    Some(held_to_count(asked, &piece, &response.items)?)
                }
            };
            Ok(ChunkCallResult {
                items: response.items,
                usage: response.usage,
                counted,
            })
        },
        |verdict| under_reported.push(verdict),
        |count| counted.push(count),
    )
    .await;

    let handed_on = match asked {
        Err(failure) => Err(described(&failure, &case.why)),
        Ok(asked) => {
            assert_eq!(
                walk.after(&chunk, &asked.outcome),
                None,
                "{}: the text is asked about in more than one piece",
                case.why
            );
            let elements = &asked.items;
            let items = match case.motivation {
                WorkerParserCasesMotivation::Highlighting => {
                    Items::Highlights(read_highlights(&kb, elements, &case.text))
                }
                WorkerParserCasesMotivation::Commenting => {
                    Items::Comments(read_comments(&kb, elements, &case.text))
                }
                WorkerParserCasesMotivation::Assessing => {
                    Items::Assessments(read_assessments(&kb, elements, &case.text))
                }
                WorkerParserCasesMotivation::Tagging => {
                    let category = case.category.as_deref();
                    let category = category.expect("a tagging case states its category");
                    Items::Tags(read_tags(&kb, elements, &case.text, category))
                }
                WorkerParserCasesMotivation::Linking => {
                    let entity_type = case.entity_type.as_deref();
                    let entity_type = entity_type.expect("a linking case states its entity type");
                    Items::Mentions(read_mentions(elements, &[entity_type]))
                }
            };
            let mentions = |each: &Counted| match each {
                Counted::Mentions(mentions) => Some(*mentions),
                Counted::Nothing => None,
            };
            Ok(HandedOn {
                items,
                unchecked: counted.iter().filter(|it| mentions(it).is_none()).count(),
                counted: counted.iter().filter_map(mentions).collect(),
                under_reported,
            })
        }
    };
    (handed_on, model.calls().len(), count_calls.get())
}

#[tokio::test]
async fn each_reply_is_read_or_refused_as_the_table_says() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    let cases: Vec<Case> = worker_parser_cases(&protocol)
        .expect("the parser table is read as its type")
        .cases
        .into_iter()
        .map(case_of)
        .collect();
    for (motivation, at_least) in [
        (WorkerParserCasesMotivation::Highlighting, 8),
        (WorkerParserCasesMotivation::Commenting, 4),
        (WorkerParserCasesMotivation::Assessing, 4),
        (WorkerParserCasesMotivation::Tagging, 3),
        (WorkerParserCasesMotivation::Linking, 22),
    ] {
        let found = cases.iter().filter(|case| case.motivation == motivation);
        assert!(
            found.count() >= at_least,
            "the parser table has fewer {} cases than it did: a gate that runs less passes on silence",
            motivation.as_str()
        );
    }

    for case in &cases {
        let (handed_on, calls, count_calls) = run(case).await;
        match (&handed_on, &case.outcome) {
            (Ok(handed_on), Ok(read)) => {
                assert_eq!(handed_on, &stated(case, read), "{}", case.why);
            }
            (Err(refused), Err(refusal)) => assert_eq!(refused, refusal, "{}", case.why),
            (handed_on, outcome) => {
                panic!(
                    "{}: {handed_on:?}, where the table says {outcome:?}",
                    case.why
                )
            }
        }
        assert_eq!(calls as u64, count(case.calls), "{}", case.why);
        // Only a linking call counts, and only of a provider that verifies yield.
        assert_eq!(
            count_calls as u64,
            case.count_calls.map_or(0, count),
            "{}",
            case.why
        );
    }
}
