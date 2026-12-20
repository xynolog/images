//! Google's Gemini API, played: enough of it to answer what the driver asks
//! with what a test scripted, and to keep what it was sent
//! (`provider_google.py`).
//!
//! It plays `models.get`, and a generation answered whole by
//! `generateContent`, in the JSON the API writes: camel case, a count left
//! out where it is nothing.

#![allow(dead_code)]

use serde_json::{Value, json};

use crate::stand_in::{Answer, Api, Asked, Asks, Scripted, StandIn, saying};

/// Google's API.
pub struct GoogleApi;

/// A stand-in for it. Its `models.get` states 1,048,576 tokens read and
/// 65,536 written.
pub type Google = StandIn<GoogleApi>;

impl Api for GoogleApi {
    type Reply = Reply;

    fn asks(what: &str) -> Option<Asks> {
        let (method, path) = what.split_once(' ')?;
        let asked = path.strip_prefix("/v1beta/models/")?;
        match method {
            "POST" if asked.ends_with(":generateContent") => Some(Asks::Generation),
            "GET" => Some(Asks::Model),
            _ => None,
        }
    }

    fn model() -> Option<Value> {
        Some(model_info(1_048_576, 65_536))
    }

    fn refusal(status: u16, message: &str) -> Value {
        json!({"error": {"code": status, "message": message, "status": "PLAYED"}})
    }

    fn written(reply: &Reply, _asked: &Asked, nth: usize) -> Answer {
        let mut said = json!({
            "modelVersion": "gemini-played-001",
            "responseId": format!("resp_played_{nth}"),
        });
        for (member, stated) in [
            (
                "candidates",
                reply.candidates.as_ref().map(|all| json!(all)),
            ),
            ("promptFeedback", reply.prompt_feedback.clone()),
            ("usageMetadata", reply.usage.clone()),
        ] {
            if let Some(stated) = stated {
                said[member] = stated;
            }
        }
        saying(200, &said)
    }
}

/// What `models.get` answers of a model.
pub fn model_info(input_token_limit: u64, output_token_limit: u64) -> Value {
    json!({
        "name": "models/gemini-played",
        "version": "001",
        "displayName": "Gemini, played",
        "description": "A model this test plays.",
        "inputTokenLimit": input_token_limit,
        "outputTokenLimit": output_token_limit,
        "supportedGenerationMethods": ["generateContent", "countTokens"],
        "temperature": 1,
        "maxTemperature": 2,
        "topP": 0.95,
        "topK": 64,
        "thinking": true,
    })
}

/// What `generateContent` answers with: its candidates, what the provider
/// counted, and what it says of the prompt. Each is stated only where it is
/// given: a reply to a prompt the provider blocked has no candidates at all.
#[derive(Debug, Clone)]
pub struct Reply {
    pub candidates: Option<Vec<Value>>,
    pub usage: Option<Value>,
    pub prompt_feedback: Option<Value>,
}

impl From<Reply> for Scripted<GoogleApi> {
    fn from(reply: Reply) -> Scripted<GoogleApi> {
        Scripted::Reply(reply)
    }
}

/// A candidate of the text `text`, which ended its turn.
pub fn candidate(text: &str) -> Value {
    json!({
        "index": 0,
        "content": {"role": "model", "parts": [{"text": text}]},
        "finishReason": "STOP",
    })
}

/// A reply of one candidate, of `text`, which ended its turn, having read
/// ten tokens and written five.
pub fn reply(text: &str) -> Reply {
    Reply {
        candidates: Some(vec![candidate(text)]),
        usage: Some(json!({
            "promptTokenCount": 10,
            "candidatesTokenCount": 5,
            "totalTokenCount": 15,
        })),
        prompt_feedback: None,
    }
}

/// A reply to a prompt the provider blocked for `reason` before any
/// candidate, having read ten tokens.
pub fn blocked(reason: &str) -> Reply {
    Reply {
        candidates: None,
        usage: Some(json!({"promptTokenCount": 10, "totalTokenCount": 10})),
        prompt_feedback: Some(json!({"blockReason": reason})),
    }
}

impl Reply {
    /// The reply, whose one candidate says `stated` in its member `member`.
    pub fn with(mut self, member: &str, stated: Value) -> Reply {
        let Some([candidate]) = self.candidates.as_deref_mut() else {
            panic!("the reply has not one candidate");
        };
        candidate[member] = stated;
        self
    }

    /// The reply, whose candidate stopped for `reason`.
    pub fn stopped(self, reason: &str) -> Reply {
        self.with("finishReason", json!(reason))
    }

    /// The reply, whose candidate is in these parts.
    pub fn in_parts(self, parts: Value) -> Reply {
        self.with("content", json!({"role": "model", "parts": parts}))
    }

    pub fn counted(self, usage: Value) -> Reply {
        Reply {
            usage: Some(usage),
            ..self
        }
    }
}
