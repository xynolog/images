//! What a model answers a generation with: one message, read whole, or put
//! together from the events of a stream (WORKER-SERVICE.md Y9).

use std::fmt;

use reqwest::Response;
use serde_json::Value;
use xynolog_inference::tokens::Counts;

/// Why the model stopped, and why a generation failed, where the provider
/// does not say.
pub(super) const UNKNOWN: &str = "unknown";

/// What the provider answers a generation with.
pub(super) enum Answer {
    Reply(Reply),
    /// A whole answer whose body is no JSON object.
    NoObject(serde_json::Error),
    /// The provider reported in its stream that the generation failed, with
    /// `code`, and in the words `message` where it states any.
    Failed {
        code: String,
        message: Option<String>,
    },
}

/// The message a generation is answered with.
#[derive(Default)]
pub(super) struct Reply {
    /// The provider's own name for the request, in its logs.
    pub(super) request_id: Option<String>,
    pub(super) counts: Counts,
    content: Vec<Value>,
    stop_reason: Option<String>,
    stop_details: Value,
}

impl Reply {
    /// The reply `message` is. One that states no content has nothing in it.
    fn of(message: &Value) -> Reply {
        let mut reply = Reply::default();
        if let Some(content) = message["content"].as_array() {
            reply.content.clone_from(content);
        }
        reply.ends(message);
        reply.costs(&message["usage"]);
        reply
    }

    /// Takes what `said` says of how the message ended.
    fn ends(&mut self, said: &Value) {
        if let Some(stop_reason) = said["stop_reason"].as_str() {
            self.stop_reason = Some(stop_reason.to_owned());
        }
        if said["stop_details"].is_object() {
            self.stop_details = said["stop_details"].clone();
        }
    }

    /// Takes what `usage` counts: each count is of the whole message so far.
    fn costs(&mut self, usage: &Value) {
        let counted = Counts::read(Some(usage), "input_tokens", "output_tokens");
        self.counts = Counts {
            input: counted.input.or(self.counts.input),
            output: counted.output.or(self.counts.output),
        };
    }

    /// Takes one event of the stream that tells the message. An event this
    /// reads nothing of is passed over: the provider may add to them.
    fn told(&mut self, event: &Value) -> Told {
        match event["type"].as_str() {
            Some("message_start") => {
                let begun = Reply::of(&event["message"]);
                *self = Reply {
                    request_id: self.request_id.take(),
                    ..begun
                };
            }
            Some("content_block_start") => self.content.push(event["content_block"].clone()),
            Some("content_block_delta") if event["delta"]["type"] == "text_delta" => {
                let block = event["index"]
                    .as_u64()
                    .and_then(|index| usize::try_from(index).ok())
                    .and_then(|index| self.content.get_mut(index));
                if let Some(Value::String(text)) = block.and_then(|block| block.get_mut("text"))
                    && let Some(more) = event["delta"]["text"].as_str()
                {
                    text.push_str(more);
                }
            }
            Some("message_delta") => {
                self.ends(&event["delta"]);
                self.costs(&event["usage"]);
            }
            Some("message_stop") => return Told::Whole,
            Some("error") => {
                let stated = |member: &str| {
                    let stated = event["error"][member].as_str();
                    stated.filter(|said| !said.is_empty()).map(str::to_owned)
                };
                return Told::Failed {
                    code: stated("type").unwrap_or_else(|| UNKNOWN.to_owned()),
                    message: stated("message"),
                };
            }
            _ => {}
        }
        Told::Partway
    }

    /// Why the model stopped, in the provider's word for it.
    pub(super) fn stop_reason(&self) -> &str {
        self.stop_reason.as_deref().unwrap_or(UNKNOWN)
    }

    /// What the provider says of why the model stopped, as `member` of its
    /// `stop_details`, where that is a text with something in it.
    pub(super) fn stop_detail(&self, member: &str) -> Option<&str> {
        self.stop_details[member]
            .as_str()
            .filter(|said| !said.is_empty())
    }

    /// The text of the first block that is one, where it has something in
    /// it.
    pub(super) fn text(&self) -> Option<&str> {
        self.content
            .iter()
            .find(|block| block["type"] == "text")
            .and_then(|block| block["text"].as_str())
            .filter(|text| !text.is_empty())
    }

    /// The type of each block, in order.
    pub(super) fn content_types(&self) -> Vec<Value> {
        self.content
            .iter()
            .map(|block| block["type"].clone())
            .collect()
    }
}

/// How much of its message a stream has told, or that there is to be none.
enum Told {
    Partway,
    Whole,
    Failed {
        code: String,
        message: Option<String>,
    },
}

/// What ended a request that no status refused.
#[derive(Debug)]
pub(super) enum Ended {
    /// No connection was made, or the one made ended or went quiet.
    Connection(reqwest::Error),
    /// Its stream ended before the message it told did.
    Partway,
    /// Its stream held an event that is not JSON.
    Unreadable(serde_json::Error),
}

impl fmt::Display for Ended {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Ended::Connection(failure) => failure.fmt(f),
            Ended::Partway => f.write_str("the stream ended before its message did"),
            Ended::Unreadable(_) => f.write_str("the stream held an event that is not JSON"),
        }
    }
}

impl std::error::Error for Ended {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Ended::Connection(failure) => failure.source(),
            Ended::Partway => None,
            Ended::Unreadable(failure) => Some(failure),
        }
    }
}

/// The provider's name for the request `response` answers.
fn request_id(response: &Response) -> Option<String> {
    let id = response.headers().get("request-id")?;
    Some(id.to_str().ok()?.to_owned())
}

/// What `response` answers, whole.
pub(super) async fn whole(response: Response) -> Result<Answer, reqwest::Error> {
    let request_id = request_id(&response);
    let body = response.bytes().await?;
    Ok(match serde_json::from_slice(&body).map(Value::Object) {
        Ok(message) => Answer::Reply(Reply {
            request_id,
            ..Reply::of(&message)
        }),
        Err(unread) => Answer::NoObject(unread),
    })
}

/// What the events of `response` tell.
pub(super) async fn streamed(mut response: Response) -> Result<Answer, Ended> {
    let mut reply = Reply {
        request_id: request_id(&response),
        ..Reply::default()
    };
    let mut events = Events::default();
    while let Some(sent) = response.chunk().await.map_err(Ended::Connection)? {
        for data in events.more(&sent) {
            let event = serde_json::from_slice(&data).map_err(Ended::Unreadable)?;
            match reply.told(&event) {
                Told::Partway => {}
                Told::Whole => return Ok(Answer::Reply(reply)),
                Told::Failed { code, message } => return Ok(Answer::Failed { code, message }),
            }
        }
    }
    Err(Ended::Partway)
}

/// Server-sent events, read from bytes that part them anywhere: each is
/// lines, ended by an empty one, whose `data` is what it says. An event's
/// name is not read: the data says its own type.
#[derive(Default)]
struct Events {
    line: Vec<u8>,
    data: Vec<u8>,
}

impl Events {
    /// The data of each event `sent` ends.
    fn more(&mut self, sent: &[u8]) -> Vec<Vec<u8>> {
        let mut ended = Vec::new();
        for byte in sent {
            if *byte != b'\n' {
                self.line.push(*byte);
                continue;
            }
            let line = std::mem::take(&mut self.line);
            let line = line.strip_suffix(b"\r").unwrap_or(&line);
            if line.is_empty() {
                if !self.data.is_empty() {
                    ended.push(std::mem::take(&mut self.data));
                }
            } else if let Some(data) = line.strip_prefix(b"data:") {
                // A line end parts two lines of data, and JSON takes one as a space.
                self.data.extend_from_slice(data);
                self.data.push(b'\n');
            }
        }
        ended
    }
}
