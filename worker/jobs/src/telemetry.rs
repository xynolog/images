//! What a job tells OpenTelemetry of the calls it makes and of the spans it
//! anchors: the `inference:*` and `detection:prepare` spans and the `xynolog.detection.*` metrics of
//! Protocol's `specs/src/service-telemetry/telemetry.json`.
//!
//! A worker serves several knowledge bases, so its resource names none: each
//! span and each data point names the one its job is of, as `xynolog.kb`. The
//! tracer and the meter are taken from `opentelemetry::global` under the
//! SDK's scope at each use; with no provider installed nothing is recorded.

use opentelemetry::trace::{SpanKind, Status, TraceContextExt};
use opentelemetry::{Context, KeyValue, global};
use tokio::time::Instant;
use xynolog::types::{AnchorMethod, KbDid, ResourceId};
use xynolog_inference::client::{InferenceClient, TokenUsage};
use xynolog_logging::chain;
use xynolog_telemetry::in_span;

const CALLS: &str = "xynolog.detection.calls";
const CALL_DURATION: &str = "xynolog.detection.call.duration";
const CALL_ITEMS: &str = "xynolog.detection.call.items";
const CALL_TOKENS: &str = "xynolog.detection.call.tokens";
const ANCHORS: &str = "xynolog.detection.anchors";

/// What a generation is asked for: text, or an array of objects.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Generation {
    Text,
    Structured,
}

impl Generation {
    /// The span of one, as the table names it.
    fn span(self) -> &'static str {
        match self {
            Generation::Text => "inference:text",
            Generation::Structured => "inference:structured",
        }
    }
}

/// One generation asked of `model`, in a span for as long as `work` runs: a
/// failure it ends with is recorded on the span, which is then an error's.
pub(crate) async fn generating<Answer, Failure: std::error::Error + 'static>(
    generation: Generation,
    kb: &KbDid,
    model: &impl InferenceClient,
    max_tokens: u64,
    work: impl Future<Output = Result<Answer, Failure>>,
) -> Result<Answer, Failure> {
    let attributes = vec![
        of_kb(kb),
        KeyValue::new("inference.provider", model.provider().as_str()),
        KeyValue::new("inference.model", model.model_id().to_owned()),
        KeyValue::new(
            "inference.max_tokens",
            i64::try_from(max_tokens).expect("a length a job states is a count a span can carry"),
        ),
    ];
    spanning(generation.span(), SpanKind::Internal, attributes, work).await
}

/// The reading of what a detection works from, in a span for as long as
/// `work` runs: which resource of `kb`'s, and of what media type.
pub(crate) fn reading<Answer, Failure: std::error::Error + 'static>(
    kb: &KbDid,
    resource_id: &ResourceId,
    media_type: &str,
    work: impl Future<Output = Result<Answer, Failure>>,
) -> impl Future<Output = Result<Answer, Failure>> {
    let attributes = vec![
        of_kb(kb),
        KeyValue::new("resource.id", resource_id.as_str().to_owned()),
        KeyValue::new("media.type", media_type.to_owned()),
    ];
    spanning("detection:prepare", SpanKind::Internal, attributes, work)
}

/// `work` in a span of `kind` named `name`, a child of whatever span is
/// current, with the failure it ends with recorded on it.
pub async fn spanning<Answer, Failure: std::error::Error + 'static>(
    name: &str,
    kind: SpanKind,
    attributes: Vec<KeyValue>,
    work: impl Future<Output = Result<Answer, Failure>>,
) -> Result<Answer, Failure> {
    let recorded = async {
        let ended = work.await;
        if let Err(failure) = &ended {
            let current = Context::current();
            let span = current.span();
            span.record_error(failure);
            span.set_status(Status::error(chain(failure)));
        }
        ended
    };
    in_span(
        name.to_owned(),
        kind,
        attributes,
        Context::current(),
        recorded,
    )
    .await
}

/// Which kind of `mark` job a call was made for, or a span anchored for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectionLabel {
    Highlight,
    Comment,
    Assessment,
    Tag,
    Reference,
}

impl DetectionLabel {
    pub(crate) fn as_str(self) -> &'static str {
        match self {
            DetectionLabel::Highlight => "highlight",
            DetectionLabel::Comment => "comment",
            DetectionLabel::Assessment => "assessment",
            DetectionLabel::Tag => "tag",
            DetectionLabel::Reference => "reference",
        }
    }
}

/// How a call of a `mark` job ended.
///
/// `Truncated` is a reply that was cut off, and `Collapsed` one that read
/// cleanly and found a fraction of what a count says is there. The two are
/// told apart, though a piece that suffers either is asked again in smaller
/// pieces: one is a reply that overflowed, and the other a silent
/// under-report.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DetectionOutcome {
    Success,
    Truncated,
    Timeout,
    Collapsed,
    Error,
}

impl DetectionOutcome {
    fn as_str(self) -> &'static str {
        match self {
            DetectionOutcome::Success => "success",
            DetectionOutcome::Truncated => "truncated",
            DetectionOutcome::Timeout => "timeout",
            DetectionOutcome::Collapsed => "collapsed",
            DetectionOutcome::Error => "error",
        }
    }
}

/// One call a `mark` job makes, counted once when it ends: as `answered` or
/// `failed` says, or, dropped before that, as an error. A call its caller
/// cancelled is an error too.
///
/// The client records each generation by provider and model. What it cannot
/// know is the job around it: what asked, how many proposals came back, how
/// many times the piece had been halved (`depth`), and whether this was the
/// second asking of a piece too small to halve (`reroll`). A call that
/// failed is counted too: the calls paid for and thrown away in a descent
/// are the cost that sizing a piece well avoids.
pub(crate) struct DetectionCall<'a> {
    kb: &'a KbDid,
    label: DetectionLabel,
    depth: u32,
    reroll: bool,
    begun: Instant,
    outcome: DetectionOutcome,
    items: u64,
    usage: Option<TokenUsage>,
}

impl<'a> DetectionCall<'a> {
    /// A call, from now.
    pub(crate) fn begun(
        kb: &'a KbDid,
        label: DetectionLabel,
        depth: u32,
        reroll: bool,
    ) -> DetectionCall<'a> {
        DetectionCall {
            kb,
            label,
            depth,
            reroll,
            begun: Instant::now(),
            outcome: DetectionOutcome::Error,
            items: 0,
            usage: None,
        }
    }

    /// Count the call as answered with `items` proposals. `usage` is the
    /// provider's count, and is never estimated: a call its provider did not
    /// count adds no tokens.
    pub(crate) fn answered(mut self, items: usize, usage: Option<TokenUsage>) {
        self.outcome = DetectionOutcome::Success;
        self.items = items as u64;
        self.usage = usage;
    }

    /// Count the call as failed, so.
    pub(crate) fn failed(mut self, outcome: DetectionOutcome) {
        self.outcome = outcome;
    }
}

impl Drop for DetectionCall<'_> {
    fn drop(&mut self) {
        let meter = global::meter(xynolog::telemetry::SCOPE);
        let filed = vec![
            of_kb(self.kb),
            KeyValue::new("detection.label", self.label.as_str()),
            KeyValue::new("detection.outcome", self.outcome.as_str()),
            KeyValue::new("detection.depth", i64::from(self.depth)),
            KeyValue::new("detection.reroll", self.reroll),
        ];
        meter.u64_counter(CALLS).build().add(1, &filed);
        meter
            .f64_histogram(CALL_DURATION)
            .with_unit("ms")
            .build()
            .record(self.begun.elapsed().as_secs_f64() * 1000.0, &filed);
        meter
            .u64_histogram(CALL_ITEMS)
            .build()
            .record(self.items, &filed);
        if let Some(usage) = self.usage {
            let tokens = meter.u64_histogram(CALL_TOKENS).build();
            for (direction, count) in [
                ("input", usage.input_tokens),
                ("output", usage.output_tokens),
            ] {
                let mut filed = filed.clone();
                filed.push(KeyValue::new("detection.direction", direction));
                tokens.record(count, &filed);
            }
        }
    }
}

/// Count one span a `mark` job anchored in its text, by how it was found.
///
/// Every anchor is counted, the sure ones too: the doubtful ones are a share
/// of them all, and a count of the doubtful alone is a share of nothing.
pub(crate) fn record_anchor(kb: &KbDid, label: DetectionLabel, method: AnchorMethod) {
    global::meter(xynolog::telemetry::SCOPE)
        .u64_counter(ANCHORS)
        .build()
        .add(
            1,
            &[
                of_kb(kb),
                KeyValue::new("detection.label", label.as_str()),
                KeyValue::new("anchor.method", method.as_str()),
            ],
        );
}

/// What names the knowledge base a span or a data point is of.
pub fn of_kb(kb: &KbDid) -> KeyValue {
    KeyValue::new("xynolog.kb", kb.as_str().to_owned())
}
