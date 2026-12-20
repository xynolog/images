//! Anthropic's API, played: enough of it, as its version 2026-10-21 has it,
//! to answer what the driver asks with what a test scripted, and to keep
//! what it was sent (`provider.py`'s `Anthropic`).
//!
//! It plays the Models API, and a generation answered whole or as a stream
//! of events, whichever was asked for. A generation that sends
//! `temperature`, `top_p` or `top_k` is refused, on every model, as that
//! version refuses it.

#![allow(dead_code)]

use std::time::Duration;

use axum::body::Bytes;
use serde_json::{Value, json};

use crate::stand_in::{Answer, Api, Asked, Asks, Ended, Scripted, StandIn};

/// Anthropic's API.
pub struct AnthropicApi;

/// A stand-in for it. Its Models API states 200,000 tokens read and 64,000
/// written.
pub type Anthropic = StandIn<AnthropicApi>;

impl Api for AnthropicApi {
    type Reply = Reply;

    fn asks(what: &str) -> Option<Asks> {
        if what == "POST /v1/messages" {
            Some(Asks::Generation)
        } else {
            what.starts_with("GET /v1/models/").then_some(Asks::Model)
        }
    }

    fn model() -> Option<Value> {
        Some(model_info(200_000, 64_000))
    }

    fn refusal(_status: u16, message: &str) -> Value {
        json!({"type": "error", "error": {"type": "played_error", "message": message}})
    }

    fn written(reply: &Reply, asked: &Asked, nth: usize) -> Answer {
        let body = asked.json();
        for parameter in ["temperature", "top_p", "top_k"] {
            if body.get(parameter).is_some() {
                let refusal = format!("`{parameter}` is not accepted in API version 2026-10-21");
                return Anthropic::told(400, &refusal, &[]);
            }
        }
        let model = &body["model"];
        let (kind, said) = if body.get("stream") == Some(&Value::Bool(true)) {
            let events: Vec<Bytes> = reply.events(model).iter().map(event).collect();
            ("text/event-stream", Bytes::from(events.concat()))
        } else {
            let message = reply.message(model, true);
            ("application/json", Bytes::from(message.to_string()))
        };
        Answer::Said {
            status: 200,
            headers: vec![
                ("content-type".to_owned(), kind.to_owned()),
                ("request-id".to_owned(), format!("req_played_{nth}")),
            ],
            body: said,
        }
    }
}

impl From<Reply> for Scripted<AnthropicApi> {
    fn from(reply: Reply) -> Scripted<AnthropicApi> {
        Scripted::Reply(reply)
    }
}

/// What the Models API answers of a model that holds a reply to a schema.
pub fn model_info(max_input_tokens: u64, max_tokens: u64) -> Value {
    json!({
        "type": "model",
        "id": "claude-played",
        "display_name": "Claude, played",
        "created_at": "2026-01-01T00:00:00Z",
        "lifecycle": "active",
        "max_input_tokens": max_input_tokens,
        "max_tokens": max_tokens,
        "capabilities": {
            "batch": {"supported": true},
            "citations": {"supported": true},
            "structured_outputs": {"supported": true},
        },
    })
}

/// What a model answers a generation with: sent whole, or as a stream of
/// events, as the request asked.
#[derive(Debug, Clone)]
pub struct Reply {
    pub content: Vec<Value>,
    pub stop_reason: Option<&'static str>,
    pub stop_details: Value,
    pub usage: Value,
}

/// A reply of one text block, which ended its turn, having read ten tokens
/// and written five.
pub fn reply(text: &str) -> Reply {
    Reply {
        content: vec![json!({"type": "text", "text": text})],
        stop_reason: Some("end_turn"),
        stop_details: Value::Null,
        usage: json!({"input_tokens": 10, "output_tokens": 5}),
    }
}

impl Reply {
    pub fn stopped(self, stop_reason: Option<&'static str>) -> Reply {
        Reply {
            stop_reason,
            ..self
        }
    }

    pub fn counted(self, usage: Value) -> Reply {
        Reply { usage, ..self }
    }

    /// The reply as one message: `content` and how it ended are `None` in
    /// the message a stream begins with, which has come to neither yet.
    fn message(&self, model: &Value, ended: bool) -> Value {
        json!({
            "id": "msg_played",
            "type": "message",
            "role": "assistant",
            "model": model,
            "content": if ended { self.content.clone() } else { Vec::new() },
            "stop_reason": if ended { json!(self.stop_reason) } else { Value::Null },
            "stop_details": if ended { self.stop_details.clone() } else { Value::Null },
            "stop_sequence": null,
            "usage": self.usage,
        })
    }

    /// The reply as the events of a stream: each block's text in two
    /// pieces, with a ping between them.
    pub fn events(&self, model: &Value) -> Vec<Value> {
        let mut events = vec![json!({
            "type": "message_start",
            "message": self.message(model, false),
        })];
        for (index, block) in self.content.iter().enumerate() {
            // The member a block of this kind is written in, and the delta that writes it.
            let (member, kind) = match block["type"].as_str().expect("a block's type") {
                "text" => ("text", "text_delta"),
                "thinking" => ("thinking", "thinking_delta"),
                other => panic!("the stand-in streams no block of type {other}"),
            };
            let written: Vec<char> = block[member].as_str().expect("text").chars().collect();
            let (begun, rest) = written.split_at(written.len() / 2);
            let delta = |piece: &[char]| {
                json!({
                    "type": "content_block_delta",
                    "index": index,
                    "delta": {"type": kind, member: piece.iter().collect::<String>()},
                })
            };
            events.extend([
                json!({
                    "type": "content_block_start",
                    "index": index,
                    "content_block": {"type": block["type"], member: ""},
                }),
                delta(begun),
                json!({"type": "ping"}),
                delta(rest),
                json!({"type": "content_block_stop", "index": index}),
            ]);
        }
        events.extend([
            json!({
                "type": "message_delta",
                "delta": {
                    "stop_reason": self.stop_reason,
                    "stop_details": self.stop_details,
                    "stop_sequence": null,
                },
                "usage": {"output_tokens": self.usage["output_tokens"]},
            }),
            json!({"type": "message_stop"}),
        ]);
        events
    }
}

/// An event of a stream, as it is sent: named by its own type.
pub fn event(data: &Value) -> Bytes {
    let name = data["type"].as_str().expect("an event's type");
    Bytes::from(format!("event: {name}\ndata: {data}\n\n"))
}

/// A stream of `events`, each a piece of its own, which ends as an answer
/// ends.
pub fn streaming(events: &[Value]) -> Answer {
    Answer::Streamed {
        status: 200,
        pieces: events.iter().map(event).collect(),
        ended: Ended::Whole,
    }
}

/// A stream of `events`, with `silence` before each.
pub fn slowly(events: &[Value], silence: Duration) -> Answer {
    Answer::Slow {
        pieces: events.iter().map(event).collect(),
        silence,
    }
}
