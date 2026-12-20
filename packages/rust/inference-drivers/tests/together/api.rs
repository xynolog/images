//! Together's API, played: enough of it to answer what the driver asks with
//! what a test scripted, and to keep what it was sent
//! (`provider_openai_compatible.py`).
//!
//! It plays the list of models, and a generation answered whole by the Chat
//! Completions API, in the JSON the API writes.

#![allow(dead_code)]

use serde_json::{Value, json};

use crate::stand_in::{Answer, Api, Asked, Asks, Scripted, StandIn, saying};

/// Together's API.
pub struct TogetherApi;

/// A stand-in for it. Its list states a window of 131,072 tokens of
/// `LISTED`, and has one model beside it.
pub type Together = StandIn<TogetherApi>;

/// The model its list has, until a test says otherwise.
pub const LISTED: &str = "standin/by-toggle";

impl Api for TogetherApi {
    type Reply = Reply;

    fn asks(what: &str) -> Option<Asks> {
        match what {
            "GET /models" => Some(Asks::Model),
            "POST /chat/completions" => Some(Asks::Generation),
            _ => None,
        }
    }

    fn model() -> Option<Value> {
        Some(json!([
            listed("standin/another", json!(4096)),
            listed(LISTED, json!(131_072)),
        ]))
    }

    fn refusal(_status: u16, message: &str) -> Value {
        json!({"error": {"message": message, "type": "played", "param": null, "code": null}})
    }

    fn written(reply: &Reply, asked: &Asked, nth: usize) -> Answer {
        saying(
            200,
            &json!({
                "id": format!("played-{nth}"),
                "object": "chat.completion",
                "created": 1_760_000_000,
                "model": asked.json()["model"],
                "prompt": [],
                "choices": reply.choices,
                "usage": reply.usage,
            }),
        )
    }
}

/// The entry of the model `id` in the list, of this `context_length`.
pub fn listed(id: &str, context_length: Value) -> Value {
    json!({
        "id": id,
        "object": "model",
        "created": 1_750_000_000,
        "type": "chat",
        "display_name": "A model this test plays",
        "organization": "Played",
        "context_length": context_length,
    })
}

/// What a generation answers with: its choices, and what the provider
/// counted.
#[derive(Debug, Clone)]
pub struct Reply {
    pub choices: Value,
    pub usage: Value,
}

impl From<Reply> for Scripted<TogetherApi> {
    fn from(reply: Reply) -> Scripted<TogetherApi> {
        Scripted::Reply(reply)
    }
}

/// A choice of the text `text`, whose model finished.
pub fn choice(text: &str) -> Value {
    json!({
        "index": 0,
        "finish_reason": "stop",
        "logprobs": null,
        "message": {"role": "assistant", "content": text, "tool_calls": []},
    })
}

/// What the provider counted: the tokens read and the tokens written.
pub fn counted(prompt_tokens: u64, completion_tokens: u64) -> Value {
    json!({
        "prompt_tokens": prompt_tokens,
        "completion_tokens": completion_tokens,
        "total_tokens": prompt_tokens + completion_tokens,
        "cached_tokens": 0,
    })
}

/// A reply of these choices, having read ten tokens and written five.
pub fn replied(choices: Value) -> Reply {
    Reply {
        choices,
        usage: counted(10, 5),
    }
}

/// A reply of one choice, of `text`, whose model finished.
pub fn reply(text: &str) -> Reply {
    replied(json!([choice(text)]))
}

impl Reply {
    /// The reply, whose first choice stopped for `reason`.
    pub fn stopped(mut self, reason: Value) -> Reply {
        self.choices[0]["finish_reason"] = reason;
        self
    }

    /// The reply, whose first choice's message says `stated` in its member
    /// `member`.
    pub fn with(mut self, member: &str, stated: Value) -> Reply {
        self.choices[0]["message"][member] = stated;
        self
    }

    pub fn counted(self, usage: Value) -> Reply {
        Reply { usage, ..self }
    }
}
