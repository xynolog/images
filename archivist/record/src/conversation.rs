//! A conversation: what the events of its stream add up to. What a run's tool
//! calls said and came to is not held here, for it is of any length: a run's
//! steps are read from the stream.

use crate::{Object, RecordError};
use serde_json::Value;
use std::collections::HashMap;
use xynolog::channels::{
    Channel, ConversationRunEnded, ConversationRunStarted, ConversationToolReturned,
    ConversationToolsCalled, MarkConversationNamed, Recorded, YieldTurnAdded,
};
use xynolog::types::{
    CallId, Instrument, RunEndedPayload, RunId, RunStartedPayload, StoredEventResponse,
    ToolReturnedPayload, ToolsCalledPayload, TurnAddedPayload, TurnId, UserId,
};

/// What one event of a conversation records: who sent it, what they say they
/// did it with, when it was recorded, and its own payload.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry<T> {
    pub by: UserId,
    pub instrument: Option<Vec<Instrument>>,
    pub at: String,
    pub what: T,
}

/// How a run ended.
#[derive(Clone, Debug, PartialEq)]
pub enum End {
    /// By the turn that is its answer, which was recorded then.
    Answered(String),
    Unanswered(Entry<RunEndedPayload>),
}

#[derive(Debug, PartialEq)]
pub struct Run {
    pub started: Entry<RunStartedPayload>,
    /// The calls it made, by their ids, and whether each has a result.
    pub calls: HashMap<CallId, bool>,
    pub end: Option<End>,
}

/// The calls a run made at once, and the result of each that has one.
#[derive(Debug, PartialEq)]
pub struct Step {
    pub called: Entry<ToolsCalledPayload>,
    pub results: HashMap<CallId, Entry<ToolReturnedPayload>>,
}

/// A conversation. One with no turn is none.
#[derive(Debug, Default, PartialEq)]
pub struct Conversation {
    turns: Vec<Entry<TurnAddedPayload>>,
    runs: Vec<Run>,
    /// What it was last called.
    pub name: Option<String>,
    /// Where in `turns` each is, and in `runs`.
    turn_at: HashMap<TurnId, usize>,
    run_at: HashMap<RunId, usize>,
}

/// `event`, which is a `C`, as the entry it is.
fn entry<C: Recorded<Payload = StoredEventResponse>>(
    event: &Object,
) -> Result<Entry<C::Event>, RecordError> {
    let read = serde_json::from_value::<StoredEventResponse>(Value::Object(event.clone()))
        .and_then(|stored| Ok((C::event(&stored)?, stored)));
    let (what, stored) = read.map_err(|error| misfit(event, &error.to_string()))?;
    Ok(Entry {
        by: stored.user_id,
        instrument: stored.instrument,
        at: stored.timestamp,
        what,
    })
}

/// The refusal of an event that is not one a conversation can hold where it is.
fn misfit(event: &Object, why: &str) -> RecordError {
    let member = |name: &str| event.get(name).and_then(Value::as_str).unwrap_or("none");
    RecordError(format!(
        "the {} with id {} does not fit its conversation: {why}",
        member("type"),
        member("id")
    ))
}

impl Conversation {
    /// What `events`, a conversation's from its first, add up to.
    pub fn of(events: &[Object]) -> Result<Conversation, RecordError> {
        let mut conversation = Conversation::default();
        for event in events {
            conversation.follow(event)?;
        }
        Ok(conversation)
    }

    /// Take in the next event of its stream.
    pub fn follow(&mut self, event: &Object) -> Result<(), RecordError> {
        let kind = event.get("type").and_then(Value::as_str);
        let misfit = |why: &str| Err(misfit(event, why));
        match kind.unwrap_or_default() {
            YieldTurnAdded::NAME => {
                let turn = entry::<YieldTurnAdded>(event)?;
                let TurnAddedPayload {
                    turn_id,
                    prior_turn_id,
                    run_id,
                    ..
                } = &turn.what;
                if self.turn_at.contains_key(turn_id) {
                    return misfit("a turn has its id already");
                }
                if prior_turn_id
                    .as_ref()
                    .is_some_and(|prior| self.turn(prior).is_none())
                {
                    return misfit("the turn it comes after is not there");
                }
                if let Some(run_id) = run_id {
                    let Some(run) = self.open_run(run_id) else {
                        return misfit("the run it answers is not open");
                    };
                    run.end = Some(End::Answered(turn.at.clone()));
                }
                self.turn_at.insert(turn_id.clone(), self.turns.len());
                self.turns.push(turn);
            }
            MarkConversationNamed::NAME => {
                self.name = Some(entry::<MarkConversationNamed>(event)?.what.name);
            }
            ConversationRunStarted::NAME => {
                let started = entry::<ConversationRunStarted>(event)?;
                let run_id = &started.what.run_id;
                if self.run_at.contains_key(run_id) {
                    return misfit("a run has its id already");
                }
                if self.turn(&started.what.answers_turn_id).is_none() {
                    return misfit("the turn it answers is not there");
                }
                self.run_at.insert(run_id.clone(), self.runs.len());
                self.runs.push(Run {
                    started,
                    calls: HashMap::new(),
                    end: None,
                });
            }
            ConversationToolsCalled::NAME => {
                let called = entry::<ConversationToolsCalled>(event)?.what;
                let Some(run) = self.open_run(&called.run_id) else {
                    return misfit("its run is not open");
                };
                for call in called.calls {
                    if run.calls.insert(call.call_id, false).is_some() {
                        return misfit("a call has the id of another");
                    }
                }
            }
            ConversationToolReturned::NAME => {
                let returned = entry::<ConversationToolReturned>(event)?.what;
                let Some(run) = self.open_run(&returned.run_id) else {
                    return misfit("its run is not open");
                };
                match run.calls.get_mut(&returned.call_id) {
                    Some(has_result @ false) => *has_result = true,
                    Some(true) => return misfit("its call has a result already"),
                    None => return misfit("its call is not there"),
                }
            }
            ConversationRunEnded::NAME => {
                let ended = entry::<ConversationRunEnded>(event)?;
                let Some(run) = self.open_run(&ended.what.run_id) else {
                    return misfit("its run is not open");
                };
                run.end = Some(End::Unanswered(ended));
            }
            _ => return misfit("it is no event of a conversation"),
        }
        Ok(())
    }

    fn open_run(&mut self, id: &RunId) -> Option<&mut Run> {
        let run = &mut self.runs[*self.run_at.get(id)?];
        run.end.is_none().then_some(run)
    }

    /// Its turns, in the order they were added.
    pub fn turns(&self) -> &[Entry<TurnAddedPayload>] {
        &self.turns
    }

    /// Its runs, in the order they were started.
    pub fn runs(&self) -> &[Run] {
        &self.runs
    }

    pub fn turn(&self, id: &TurnId) -> Option<&Entry<TurnAddedPayload>> {
        self.turn_at.get(id).map(|&at| &self.turns[at])
    }

    pub fn run(&self, id: &RunId) -> Option<&Run> {
        self.run_at.get(id).map(|&at| &self.runs[at])
    }

    /// Whether `turn` is `from`, or one on the way back from it to where it
    /// began.
    pub fn is_on_the_way_back(&self, turn: &TurnId, from: &TurnId) -> bool {
        std::iter::successors(self.turn(from), |later| {
            self.turn(later.what.prior_turn_id.as_ref()?)
        })
        .any(|passed| passed.what.turn_id == *turn)
    }
}

/// What the run `run_id` did, step by step, as `events`, those of its
/// conversation, say.
pub fn steps(events: &[Object], run_id: &RunId) -> Result<Vec<Step>, RecordError> {
    let mut steps: Vec<Step> = Vec::new();
    for event in events {
        let its_run = event
            .get("payload")
            .and_then(|payload| payload.get("runId"));
        if its_run.and_then(Value::as_str) != Some(run_id.as_str()) {
            continue;
        }
        match event.get("type").and_then(Value::as_str) {
            Some(ConversationToolsCalled::NAME) => steps.push(Step {
                called: entry::<ConversationToolsCalled>(event)?,
                results: HashMap::new(),
            }),
            Some(ConversationToolReturned::NAME) => {
                let returned = entry::<ConversationToolReturned>(event)?;
                let call_id = &returned.what.call_id;
                let step = steps
                    .iter_mut()
                    .rev()
                    .find(|step| step.called.what.calls.iter().any(|c| c.call_id == *call_id))
                    .ok_or_else(|| misfit(event, "its call is not there"))?;
                step.results.insert(call_id.clone(), returned);
            }
            _ => {}
        }
    }
    Ok(steps)
}

#[cfg(test)]
mod tests {
    use super::{Conversation, End, steps};
    use crate::Object;
    use serde_json::{Value, json};
    use xynolog::channels::{
        Channel, ConversationRunEnded, ConversationRunStarted, ConversationToolReturned,
        ConversationToolsCalled, MarkArchived, MarkConversationNamed, YieldTurnAdded,
    };
    use xynolog::types::{RunId, TurnId};

    const ALICE: &str = "did:web:kb.example:users:alice%40kb.example";

    /// The `sequence`th event of a conversation, of the type `kind`.
    fn event(sequence: u64, kind: &str, payload: Value) -> Object {
        let mut payload = payload;
        payload["conversationId"] = json!("c-1");
        let event = json!({
            "id": format!("e-{sequence}"),
            "type": kind,
            "timestamp": format!("2026-12-25T00:00:{sequence:02}.000Z"),
            "userId": ALICE,
            "version": 1,
            "payload": payload,
            "metadata": { "sequenceNumber": sequence },
        });
        event.as_object().expect("an event is an object").clone()
    }

    fn message(id: &str) -> Value {
        json!({ "resourceId": id, "contentChecksum": "ab12" })
    }

    fn turn(sequence: u64, id: &str, prior: Option<&str>, run: Option<&str>) -> Object {
        let mut payload = json!({ "turnId": id, "message": message(id) });
        if let Some(prior) = prior {
            payload["priorTurnId"] = json!(prior);
        }
        if let Some(run) = run {
            payload["runId"] = json!(run);
        }
        event(sequence, YieldTurnAdded::NAME, payload)
    }

    fn run(sequence: u64, id: &str, answers: &str) -> Object {
        event(
            sequence,
            ConversationRunStarted::NAME,
            json!({ "runId": id, "answersTurnId": answers, "given": [], "shownFromTurnId": answers }),
        )
    }

    fn called(sequence: u64, run: &str, calls: &[&str]) -> Object {
        let calls: Vec<Value> = calls
            .iter()
            .map(|id| json!({ "callId": id, "tool": "browse_resource", "arguments": {} }))
            .collect();
        event(
            sequence,
            ConversationToolsCalled::NAME,
            json!({ "runId": run, "calls": calls }),
        )
    }

    fn returned(sequence: u64, run: &str, call: &str) -> Object {
        event(
            sequence,
            ConversationToolReturned::NAME,
            json!({ "runId": run, "callId": call, "outcome": "returned", "told": call }),
        )
    }

    fn ended(sequence: u64, run: &str) -> Object {
        event(
            sequence,
            ConversationRunEnded::NAME,
            json!({ "runId": run, "outcome": "stopped" }),
        )
    }

    fn turn_id(id: &str) -> TurnId {
        TurnId::new(id).expect("an id")
    }

    fn run_id(id: &str) -> RunId {
        RunId::new(id).expect("an id")
    }

    #[test]
    fn a_conversation_is_what_its_events_add_up_to() {
        let events = [
            turn(1, "t1", None, None),
            run(2, "r1", "t1"),
            called(3, "r1", &["a", "b"]),
            returned(4, "r1", "b"),
            turn(5, "t2", Some("t1"), Some("r1")),
            run(6, "r2", "t1"),
            ended(7, "r2"),
            run(8, "r3", "t2"),
            event(
                9,
                MarkConversationNamed::NAME,
                json!({ "name": "Sketches" }),
            ),
        ];
        let conversation = Conversation::of(&events).expect("they fit");

        let turns: Vec<_> = conversation
            .turns()
            .iter()
            .map(|turn| (turn.what.turn_id.as_str(), turn.at.as_str()))
            .collect();
        assert_eq!(
            turns,
            [
                ("t1", "2026-12-25T00:00:01.000Z"),
                ("t2", "2026-12-25T00:00:05.000Z")
            ]
        );
        assert_eq!(conversation.name.as_deref(), Some("Sketches"));
        let [first, second, third] = conversation.runs() else {
            panic!("it has three runs");
        };
        let mut calls: Vec<_> = first.calls.iter().map(|(id, has)| (&**id, *has)).collect();
        calls.sort_unstable();
        assert_eq!(calls, [("a", false), ("b", true)]);
        assert_eq!(
            first.end,
            Some(End::Answered("2026-12-25T00:00:05.000Z".to_owned()))
        );
        assert!(matches!(&second.end, Some(End::Unanswered(end)) if end.at.ends_with("07.000Z")));
        assert_eq!(third.end, None);
    }

    /// An event the Archivist would not have recorded there is not read as
    /// something else.
    #[test]
    fn an_event_that_does_not_fit_what_came_before_is_refused() {
        let begun = [
            turn(1, "t1", None, None),
            run(2, "r1", "t1"),
            called(3, "r1", &["a"]),
        ];
        for (next, what) in [
            (turn(4, "t1", None, None), "a turn has its id already"),
            (
                turn(4, "t2", Some("t0"), None),
                "the turn it comes after is not there",
            ),
            (
                turn(4, "t2", Some("t1"), Some("r0")),
                "the run it answers is not open",
            ),
            (run(4, "r1", "t1"), "a run has its id already"),
            (run(4, "r2", "t0"), "the turn it answers is not there"),
            (called(4, "r0", &["b"]), "its run is not open"),
            (called(4, "r1", &["a"]), "a call has the id of another"),
            (returned(4, "r1", "b"), "its call is not there"),
            (returned(4, "r0", "a"), "its run is not open"),
            (ended(4, "r0"), "its run is not open"),
            (
                event(4, MarkArchived::NAME, json!({})),
                "it is no event of a conversation",
            ),
            (
                event(4, MarkConversationNamed::NAME, json!({})),
                "it has no `name`",
            ),
        ] {
            let mut conversation = Conversation::of(&begun).expect("they fit");
            let refused = conversation.follow(&next).expect_err(what).to_string();
            assert!(refused.contains(what), "{refused}");
            assert!(refused.contains("e-4"), "{refused}");
        }
        let over = [&begun[..], &[ended(4, "r1")]].concat();
        for next in [
            turn(5, "t2", Some("t1"), Some("r1")),
            called(5, "r1", &["b"]),
            returned(5, "r1", "a"),
            ended(5, "r1"),
        ] {
            let mut conversation = Conversation::of(&over).expect("they fit");
            let refused = conversation.follow(&next).expect_err("the run is over");
            assert!(refused.to_string().contains("not open"), "{refused}");
        }
        let has_result = [&begun[..], &[returned(4, "r1", "a")]].concat();
        let refused = Conversation::of(&[&has_result[..], &[returned(5, "r1", "a")]].concat())
            .expect_err("the call has a result");
        assert!(
            refused.to_string().contains("a result already"),
            "{refused}"
        );
    }

    #[test]
    fn the_way_back_from_a_turn_is_the_turns_it_comes_after_and_itself() {
        let conversation = Conversation::of(&[
            turn(1, "t1", None, None),
            turn(2, "t2", Some("t1"), None),
            turn(3, "t3", Some("t2"), None),
            turn(4, "beside", Some("t1"), None),
            turn(5, "apart", None, None),
        ])
        .expect("they fit");
        for (turn, is_on_it) in [
            ("t1", true),
            ("t2", true),
            ("t3", true),
            ("beside", false),
            ("apart", false),
            ("t0", false),
        ] {
            let found = conversation.is_on_the_way_back(&turn_id(turn), &turn_id("t3"));
            assert_eq!(found, is_on_it, "{turn}");
        }
        assert!(!conversation.is_on_the_way_back(&turn_id("t1"), &turn_id("t0")));
    }

    #[test]
    fn a_runs_steps_are_its_own_in_order_each_with_the_results_it_has() {
        let events = [
            turn(1, "t1", None, None),
            run(2, "r1", "t1"),
            run(3, "r2", "t1"),
            called(4, "r1", &["a", "b"]),
            called(5, "r2", &["a"]),
            returned(6, "r2", "a"),
            called(7, "r1", &["c"]),
            returned(8, "r1", "b"),
        ];
        Conversation::of(&events).expect("they fit");
        let steps = steps(&events, &run_id("r1")).expect("they are read");
        let told: Vec<_> = steps
            .iter()
            .map(|step| {
                let calls = &step.called.what.calls;
                let results = calls.iter().map(|call| {
                    let result = step.results.get(&call.call_id);
                    (call.call_id.as_str(), result.map(|r| r.at.as_str()))
                });
                results.collect::<Vec<_>>()
            })
            .collect();
        assert_eq!(
            told,
            [
                vec![("a", None), ("b", Some("2026-12-25T00:00:08.000Z"))],
                vec![("c", None)]
            ]
        );
    }
}
