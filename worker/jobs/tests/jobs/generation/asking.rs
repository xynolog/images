//! The one call a generation makes, what is made of its answer, and what is
//! refused before any call. What the prompt says is
//! `tests/generation_prompts.rs`'s to hold.

use std::time::Duration;

use opentelemetry::trace::SpanKind;
use serde_json::{Value, json};
use tokio::time::{Instant, timeout};
use xynolog::service_texts::{
    worker_messages_errors_limits_refused, worker_messages_errors_over_window,
    worker_messages_said_limits_from_anthropic,
};
use xynolog::timing::GENERATION_STALL_ASSUMED_TOKENS_COUNT;
use xynolog::types::{FailureClass, InferenceLimits, SupportedMediaType};
use xynolog_inference::client::Limits;
use xynolog_inference::error::{InferenceError, ProviderStatusError};
use xynolog_text::estimate_tokens;
use xynolog_worker_jobs::failure::{CallError, WorkError};
use xynolog_worker_jobs::generation::prompt::generation_prompt;

use super::compiler::Compiler;
use super::made::{DoesYieldJobs, context, generating, job, params_of, pdf_job};
use super::writer::{Asked, Writer};
use xynolog_worker_jobs::testing::recorded::{recorded_kb, spans_of};
use xynolog_worker_jobs::testing::{Rig, window};

fn prompt_of(job: &Value, written_as: SupportedMediaType) -> String {
    generation_prompt(&params_of(job), written_as, None).expect("the context names resources")
}

#[tokio::test(start_paused = true)]
async fn a_generation_is_one_call_for_text_with_the_job_s_length_and_temperature() {
    // Y2.
    let assumed = GENERATION_STALL_ASSUMED_TOKENS_COUNT as u64;
    for (stated, max_tokens, temperature) in [
        (json!({ "maxTokens": 300, "temperature": 0.2 }), 300, 0.2),
        // A job that states neither is given the length the spec assumes of one and a temperature of 0.7.
        (json!({}), assumed, 0.7),
        // Nought is a temperature a job can state, and is not taken for none stated.
        (json!({ "temperature": 0 }), assumed, 0.0),
    ] {
        let rig = Rig::for_a_job();
        let writer = Writer::writing(&["# Engines\n\nThey were never built."]);
        let job = job(stated);

        rig.written(job.clone(), &writer).await.result();

        let prompt = prompt_of(&job, SupportedMediaType::TextMarkdown);
        assert_eq!(
            writer.asked(),
            [Asked {
                prompt,
                max_tokens,
                temperature
            }]
        );
    }
}

#[tokio::test]
async fn the_prompt_sent_is_the_one_of_the_format_the_job_writes() {
    for (job, written_as) in [
        (
            job(json!({ "outputMediaType": "text/markdown" })),
            SupportedMediaType::TextMarkdown,
        ),
        (
            job(json!({ "outputMediaType": "text/plain" })),
            SupportedMediaType::TextPlain,
        ),
        (pdf_job(json!({})), SupportedMediaType::ApplicationPdf),
    ] {
        let rig = Rig::for_a_job();
        let writer = Writer::writing(&["= T"]);
        rig.compiled(job.clone(), &writer, &Compiler::recording())
            .await
            .result();
        assert_eq!(writer.prompts(), [prompt_of(&job, written_as)]);
    }
}

#[tokio::test(start_paused = true)]
async fn only_a_model_cut_off_at_its_length_makes_a_document_that_is_not_whole() {
    // Y3.
    for (stop_reason, truncated) in [
        ("max_tokens", true),
        ("end_turn", false),
        ("stop_sequence", false),
        ("unknown", false),
    ] {
        let rig = Rig::for_a_job();
        let writer = Writer::stopped_for(stop_reason, "They were never");
        let made = rig.written(job(json!({})), &writer).await;
        assert_eq!(made.result()["truncated"], truncated, "{stop_reason}");
        // Cut off or not, what the model wrote is kept.
        assert_eq!(rig.document(), "They were never");
    }
}

#[tokio::test(start_paused = true)]
async fn the_document_is_the_answer_less_its_fence_and_the_white_space_at_its_ends() {
    // Y3.
    for (answer, document) in [
        ("# Engines\n\nBody.", "# Engines\n\nBody."),
        ("\n\n  # Engines\n\nBody.  \n\n", "# Engines\n\nBody."),
        (
            "\n```markdown\n# Engines\n\nBody.\n```\n",
            "# Engines\n\nBody.",
        ),
        ("```md\n# Engines\n\nBody.\n```", "# Engines\n\nBody."),
        ("```typst\n= Engines\nBody.\n```", "= Engines\nBody."),
        ("```\n# Engines\n\nBody.\n```", "# Engines\n\nBody."),
        // One around a document that has its own ends at the last.
        (
            "```markdown\n# Engines\n\n```\ncode\n```\n\nBody.\n```",
            "# Engines\n\n```\ncode\n```\n\nBody.",
        ),
        // A fence the model never closed is taken off all the same.
        ("```markdown\n# Engines\n\nBody.", "# Engines\n\nBody."),
        // One with nothing after its first line has no document in it.
        ("```markdown", ""),
        // A fence inside the document is the document's.
        (
            "# Engines\n\n```\ncode\n```\n\nBody.",
            "# Engines\n\n```\ncode\n```\n\nBody.",
        ),
        ("", ""),
        // The next line (U+0085) is white space. The byte order mark and a unit separator are not.
        ("\u{85}\u{2003}Body.\u{3000}\u{85}", "Body."),
        ("\u{feff}Body.\u{feff}", "\u{feff}Body.\u{feff}"),
        ("\u{1f}Body.\u{1f}", "\u{1f}Body.\u{1f}"),
    ] {
        let rig = Rig::for_a_job();
        rig.written(job(json!({})), &Writer::writing(&[answer]))
            .await
            .result();
        assert_eq!(rig.document(), document, "{answer:?}");
    }
}

// ── a prompt and a length over the one window a model has for both ──────

/// What a prompt of 300 tokens' length is estimated at, and `tokens` fewer
/// than it and that length together.
fn over_the_window_by(tokens: u64, job: &Value) -> (u64, u64) {
    let prompt = prompt_of(job, SupportedMediaType::TextMarkdown);
    let prompt_tokens = estimate_tokens(&prompt) as u64;
    (prompt_tokens, prompt_tokens + 300 - tokens)
}

#[tokio::test(start_paused = true)]
async fn a_job_one_token_over_a_shared_window_is_refused_as_deterministic_and_the_model_is_not_asked()
 {
    // Y2.
    let job = job(json!({ "maxTokens": 300 }));
    let (prompt_tokens, context_tokens) = over_the_window_by(1, &job);
    let writer =
        Writer::writing(&["Body."]).with(|writer| writer.limits = Ok(window(context_tokens)));
    let rig = Rig::for_a_job();

    let made = rig.written(job, &writer).await;

    assert_eq!(
        made.failure().words(),
        worker_messages_errors_over_window(
            &prompt_tokens.to_string(),
            "300",
            "stand-in",
            &context_tokens.to_string()
        )
    );
    assert_eq!(made.failure().class(), Some(FailureClass::Deterministic));
    assert_eq!(writer.asked(), []);
    assert!(rig.uploads().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_job_that_exactly_fills_a_shared_window_is_asked_for() {
    let job = job(json!({ "maxTokens": 300 }));
    let (_, context_tokens) = over_the_window_by(0, &job);
    let writer =
        Writer::writing(&["Body."]).with(|writer| writer.limits = Ok(window(context_tokens)));
    Rig::for_a_job().written(job, &writer).await.result();
    assert_eq!(writer.asked().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_job_over_the_window_of_a_model_with_a_ceiling_of_its_own_is_left_to_the_provider_to_refuse()
 {
    // Y9.
    let job = job(json!({ "maxTokens": 300 }));
    let (_, context_tokens) = over_the_window_by(200, &job);
    let of_its_own = Limits {
        wire: InferenceLimits::new(context_tokens, context_tokens - 1),
        output_tokens_per_hour: None,
    };
    let writer = Writer::writing(&["Body."]).with(|writer| writer.limits = Ok(of_its_own));
    Rig::for_a_job().written(job, &writer).await.result();
    assert_eq!(writer.asked().len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_model_whose_limits_cannot_be_learned_is_not_asked_and_the_failure_is_the_provider_s_own()
{
    let refused = worker_messages_errors_limits_refused(
        "stand-in",
        &worker_messages_said_limits_from_anthropic(),
        "401",
        "invalid x-api-key",
    );
    let failure = InferenceError::ProviderStatus(ProviderStatusError::new(refused.clone(), 401));
    let writer = Writer::writing(&["Body."]).with(|writer| writer.limits = Err(failure));
    let made = Rig::for_a_job().written(job(json!({})), &writer).await;
    assert_eq!(made.failure().words(), refused);
    assert_eq!(writer.asked(), []);
}

// ── the bound on the call, and its span ─────────────────────────────────

#[tokio::test(start_paused = true)]
async fn a_generation_is_ended_at_the_ten_minutes_every_call_to_a_model_has() {
    // F9.
    let writer = Writer::writing(&["Body."]).with(|writer| writer.takes = Duration::from_hours(1));
    let rig = Rig::for_a_job();
    let (_claims, held) = rig.yielding(job(json!({}))).await;
    let began = Instant::now();

    let made = rig.generated(&held, &writer, &Compiler::recording()).await;

    assert!(matches!(
        made.failure(),
        WorkError::Call(CallError::TimedOut(_))
    ));
    let took = began.elapsed();
    let bound = Duration::from_mins(10);
    assert!(
        (bound..bound + Duration::from_secs(1)).contains(&took),
        "{took:?}"
    );
    assert_eq!(writer.unanswered(), 1);
    // It says it began, and that it is alive in no report: there is nothing of it to measure.
    assert_eq!(rig.reports(), [generating()]);
}

#[tokio::test(start_paused = true)]
async fn a_job_that_is_dropped_ends_its_generation() {
    let writer = Writer::writing(&["Body."]).with(|writer| writer.takes = Duration::from_mins(1));
    let rig = Rig::for_a_job();
    let (_claims, held) = rig.yielding(job(json!({}))).await;
    let compiler = Compiler::recording();
    let generating = rig.generated(&held, &writer, &compiler);
    assert!(timeout(Duration::from_secs(30), generating).await.is_err());
    assert_eq!((writer.asked().len(), writer.unanswered()), (1, 1));
    assert!(rig.uploads().is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_generation_is_a_span_that_names_the_knowledge_base_the_job_is_of() {
    let mut rig = Rig::for_a_job();
    rig.kb = recorded_kb("a-generation");
    rig.written(
        job(json!({ "maxTokens": 300 })),
        &Writer::writing(&["Body."]),
    )
    .await
    .result();
    let [(span, attributes)] = &spans_of(&rig.kb)[..] else {
        panic!("a generation is one span")
    };
    assert_eq!(span.name, "inference:text");
    assert_eq!(span.span_kind, SpanKind::Internal);
    assert_eq!(attributes["inference.max_tokens"], "300");
}

#[tokio::test(start_paused = true)]
async fn a_graph_that_names_no_resource_where_it_should_fails_the_job_for_good() {
    // The job's params are the same at each attempt, and the SDK reads no view of such a graph.
    let mut context = context();
    context["graph"]["edges"] =
        json!([{ "source": "res-source", "target": "not an id", "type": "related" }]);
    let writer = Writer::writing(&["Body."]);
    let made = Rig::for_a_job()
        .written(job(json!({ "context": context })), &writer)
        .await;
    assert!(
        made.failure().words().contains("not an id"),
        "{}",
        made.failure().words()
    );
    assert_eq!(made.failure().class(), Some(FailureClass::Deterministic));
    assert_eq!(writer.asked(), []);
}
