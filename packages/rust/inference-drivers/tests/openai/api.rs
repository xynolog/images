//! OpenAI's Responses API, played: enough of it to answer what the driver
//! asks with what a test scripted, and to keep what it was sent
//! (`provider.py`).
//!
//! It plays a generation answered whole, in the JSON the API writes, whose
//! headers name the request. It has nothing to ask of a model: what the API
//! says of one is no limit, so a driver that asks fails its test.

#![allow(dead_code)]

use serde_json::{Value, json};

use crate::stand_in::{Answer, Api, Asked, Asks, Scripted, StandIn, saying};

/// OpenAI's API.
pub struct OpenAiApi;

/// A stand-in for it.
pub type OpenAi = StandIn<OpenAiApi>;

impl Api for OpenAiApi {
    type Reply = Reply;

    fn asks(what: &str) -> Option<Asks> {
        (what == "POST /responses").then_some(Asks::Generation)
    }

    fn model() -> Option<Value> {
        None
    }

    fn refusal(_status: u16, message: &str) -> Value {
        json!({"error": {"message": message, "type": "played", "param": null, "code": null}})
    }

    fn written(reply: &Reply, asked: &Asked, nth: usize) -> Answer {
        let said = json!({
            "id": format!("resp_played_{nth}"),
            "object": "response",
            "created_at": 1_760_000_000,
            "model": asked.json()["model"],
            "status": reply.status,
            "error": reply.error,
            "incomplete_details": reply.incomplete.as_ref().map(|reason| json!({"reason": reason})),
            "output": reply.output,
            "usage": reply.usage,
        });
        named(saying(200, &said), &format!("req_played_{nth}"))
    }
}

/// `answer`, whose header names its request `id`.
fn named(mut answer: Answer, id: &str) -> Answer {
    let Answer::Said { headers, .. } = &mut answer else {
        unreachable!("an answer said whole");
    };
    headers.push(("x-request-id".to_owned(), id.to_owned()));
    answer
}

/// What a generation answers with: the items of its output, how it ended,
/// and what the provider counted.
#[derive(Debug, Clone)]
pub struct Reply {
    pub output: Vec<Value>,
    pub status: Option<String>,
    /// Why it is incomplete, where it is.
    pub incomplete: Option<String>,
    pub error: Value,
    pub usage: Value,
}

impl From<Reply> for Scripted<OpenAiApi> {
    fn from(reply: Reply) -> Scripted<OpenAiApi> {
        Scripted::Reply(reply)
    }
}

/// A part of a message that holds `text`.
pub fn output_text(text: &str) -> Value {
    json!({"type": "output_text", "text": text, "annotations": [], "logprobs": []})
}

/// A part of a message that holds the model's refusal, in these words.
pub fn refusal(words: &str) -> Value {
    json!({"type": "refusal", "refusal": words})
}

/// A message of these parts, which states no phase.
pub fn message(parts: &[Value]) -> Value {
    json!({
        "type": "message",
        "id": "msg_played",
        "role": "assistant",
        "status": "completed",
        "content": parts,
    })
}

/// A message of one text, which says it is of `phase`.
pub fn message_of(phase: &str, text: &str) -> Value {
    let mut message = message(&[output_text(text)]);
    message["phase"] = json!(phase);
    message
}

/// What the model reasoned, of which the API says nothing.
pub fn reasoning() -> Value {
    json!({"type": "reasoning", "id": "rs_played", "summary": []})
}

/// What the provider counted: the tokens read and the tokens written.
pub fn counted(input_tokens: u64, output_tokens: u64) -> Value {
    json!({
        "input_tokens": input_tokens,
        "input_tokens_details": {"cached_tokens": 0},
        "output_tokens": output_tokens,
        "output_tokens_details": {"reasoning_tokens": 0},
        "total_tokens": input_tokens + output_tokens,
    })
}

/// A completed reply of these items, having read ten tokens and written
/// five.
pub fn replied(output: Vec<Value>) -> Reply {
    Reply {
        output,
        status: Some("completed".to_owned()),
        incomplete: None,
        error: Value::Null,
        usage: counted(10, 5),
    }
}

/// A completed reply of one message that holds `text`.
pub fn reply(text: &str) -> Reply {
    replied(vec![message(&[output_text(text)])])
}

/// A generation the provider answered as failed, with this `error`.
pub fn failed(error: Value) -> Reply {
    Reply {
        error,
        ..replied(Vec::new()).ended(Some("failed"), None)
    }
}

impl Reply {
    /// The reply, of this `status`, and `incomplete` for that reason.
    pub fn ended(self, status: Option<&str>, incomplete: Option<&str>) -> Reply {
        Reply {
            status: status.map(str::to_owned),
            incomplete: incomplete.map(str::to_owned),
            ..self
        }
    }

    /// The reply, cut off at the length asked for.
    pub fn cut_off(self) -> Reply {
        self.ended(Some("incomplete"), Some("max_output_tokens"))
    }

    pub fn counted(self, usage: Value) -> Reply {
        Reply { usage, ..self }
    }
}
