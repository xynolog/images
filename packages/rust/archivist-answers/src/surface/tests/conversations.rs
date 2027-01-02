//! Conversations: what each upload and command leaves in the log and in the
//! working tree, what is refused, what is sent again, and what is answered.

use super::super::{Attributed, given, said};
use super::{Kb, PERSON, multipart, object};
use crate::browse::{self, RunRead};
use crate::content::checksum;
use crate::conversations::{GivenText, NoText};
use crate::{archivist, bus};
use axum::body::Bytes;
use axum::http::StatusCode;
use axum::response::Response;
use serde_json::{Value, json};
use std::path::Path;
use std::pin::pin;
use std::time::Duration;
use tokio::time::timeout;
use xynolog::bus::operation;
use xynolog::channels::{
    BrowseConversationsRequested, BrowseResourcesRequested, Channel, ConversationCallTools,
    ConversationEndRun, ConversationReturnTool, ConversationStartRun, MarkNameConversation,
    YieldAddTurn, YieldUpdate,
};
use xynolog::service_texts::{
    archivist_layout_files_given_text_path, archivist_layout_files_message_path,
};
use xynolog::types::{ConversationId, GivenTextKind, RunId};
use xynolog_archivist_record::shard::shard_path;
use xynolog_core::ids::resource_named_by;
use xynolog_core::streams::StreamName;
use xynolog_protocol_data::{
    ArchivistConversationFileCasesGivenTextKind, archivist_conversation_file_cases,
};

const ANOTHER: &str = "did:web:kb.example:users:bea%40kb.example";
const ASKED: [(&str, &str); 2] = [("name", "Asked"), ("format", "text/markdown")];

/// The status and the body of an answer.
async fn answer(response: Response) -> (StatusCode, Value) {
    let status = response.status();
    let body = axum::body::to_bytes(response.into_body(), usize::MAX)
        .await
        .expect("the body is read");
    let body = serde_json::from_slice(&body).expect("the body is JSON");
    (status, body)
}

fn refused(status: StatusCode, why: &str) -> (StatusCode, Value) {
    (status, json!({ "error": why }))
}

impl Kb {
    async fn say(
        &self,
        principal: &str,
        (conversation, turn): (&str, &str),
        fields: &[(&str, &str)],
        bytes: &[u8],
    ) -> (StatusCode, Value) {
        let sent = Attributed {
            principal: principal.to_owned(),
            request: multipart(fields, &[("file", bytes)]),
        };
        answer(said(&self.archivist, conversation, turn, sent).await).await
    }

    /// The resource of a message that is added.
    async fn said(&self, turn: (&str, &str), fields: &[(&str, &str)], bytes: &[u8]) -> String {
        let (status, body) = self.say(PERSON, turn, fields, bytes).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["resourceId"].as_str().expect("an id").to_owned()
    }

    async fn give(&self, made_as: &str, bytes: &[u8]) -> (StatusCode, Value) {
        let sent = Attributed {
            principal: PERSON.to_owned(),
            request: multipart(&[("madeAs", made_as)], &[("file", bytes)]),
        };
        answer(given(&self.archivist, sent).await).await
    }

    /// The resource of a text that is kept.
    async fn given(&self, made_as: &str, bytes: &[u8]) -> String {
        let (status, body) = self.give(made_as, bytes).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        body["resourceId"].as_str().expect("an id").to_owned()
    }

    /// What a command or a read `by` a principal is answered: its result, or the
    /// message and the code it is refused with.
    async fn asked(&self, by: &str, channel: &str, mut command: Value) -> Result<Value, Value> {
        command["_userId"] = json!(by);
        let reply = bus::handle(&self.archivist, channel, &object(command))
            .await
            .expect("it is answered");
        let payload = json!(reply.payload);
        match reply.channel == operation(channel).expect("it is an operation").result {
            true => Ok(payload),
            false => Err(json!([payload["message"], payload["code"]])),
        }
    }

    async fn does(&self, channel: &str, command: Value) {
        let answer = self.asked(PERSON, channel, command).await;
        assert!(answer.is_ok(), "{channel}: {answer:?}");
    }

    /// The type and payload of each event of a stream.
    fn events(&self, stream: &StreamName) -> Vec<(String, Value)> {
        let events = self.archivist.record().log.events(stream);
        events
            .expect("the stream is found")
            .map(|event| {
                let event = event.expect("the stream is read");
                let kind = event["type"].as_str().expect("an event has a type");
                (kind.to_owned(), event["payload"].clone())
            })
            .collect()
    }

    fn of_conversation(&self, id: &str) -> Vec<(String, Value)> {
        let id = ConversationId::new(id).expect("it is an id");
        self.events(&StreamName::Conversation(id))
    }

    /// How many events there are, of everything.
    fn recorded(&self) -> usize {
        let streams = self.archivist.streams().expect("the streams are listed");
        streams.into_iter().map(|(_, events)| events as usize).sum()
    }

    fn message_uri(&self, conversation: &str, resource: &str) -> String {
        let shard = shard_path(conversation);
        let path = archivist_layout_files_message_path(&shard, conversation, resource);
        format!("file://{path}")
    }

    /// The names of what is where the file at `uri` is or would be.
    fn beside(&self, uri: &str) -> Vec<String> {
        let place = self.path(uri);
        let entries = std::fs::read_dir(place.parent().expect("it is in a directory"));
        let mut names: Vec<_> = entries
            .into_iter()
            .flatten()
            .map(|entry| entry.expect("the entry is read").file_name())
            .map(|name| name.to_string_lossy().into_owned())
            .collect();
        names.sort();
        names
    }
}

/// `value`, with `member` said to be `said`.
fn with(value: &Value, member: &str, said: Value) -> Value {
    let mut value = value.clone();
    value[member] = said;
    value
}

#[test]
fn a_file_made_for_a_conversation_is_named_and_kept_as_the_table_says() {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
    let cases = archivist_conversation_file_cases(&protocol).expect("the table is read");
    for case in &cases.messages {
        let id = resource_named_by([&case.conversation_id, &case.turn_id]);
        assert_eq!(id.as_str(), case.resource_id, "{}", case.why);
    }
    let runtime = tokio::runtime::Runtime::new().expect("a runtime is made");
    runtime.block_on(async {
        for case in &cases.given {
            let kb = Kb::new();
            let kept_as = match case.made_as {
                ArchivistConversationFileCasesGivenTextKind::Instructions => {
                    GivenTextKind::Instructions
                }
                ArchivistConversationFileCasesGivenTextKind::ToolDefinitions => {
                    GivenTextKind::ToolDefinitions
                }
            };
            assert_eq!(kept_as.as_str(), case.made_as.as_str());
            let id = kb.given(case.made_as.as_str(), case.sent.as_bytes()).await;
            assert_eq!(id, case.resource_id, "{}", case.why);
            assert_eq!(checksum(case.kept.as_bytes()), case.content_checksum);
            let path = archivist_layout_files_given_text_path(&case.content_checksum);
            let kept = std::fs::read(kb.path(&format!("file://{path}")));
            assert_eq!(
                kept.expect("it is kept"),
                case.kept.as_bytes(),
                "{}",
                case.why
            );
            let view = kb.archivist.held_view(&id).expect("the view is read");
            let resource = &view.as_ref().expect("it has a view")["resource"];
            assert_eq!(resource["name"], json!(case.name));
            assert_eq!(resource["madeAs"], json!(case.made_as));
            let shown = view.as_ref().and_then(archivist::display);
            assert_eq!(
                shown.expect("it has a display")["mediaType"],
                json!(case.format)
            );
        }
    });
}

#[test]
fn what_is_no_text_a_model_can_be_given_is_refused() {
    let of = |kind, sent: &'static [u8]| GivenText::of(kind, Bytes::from_static(sent)).err();
    for kind in [GivenTextKind::Instructions, GivenTextKind::ToolDefinitions] {
        assert_eq!(of(kind, b""), Some(NoText::Unread));
        assert_eq!(of(kind, b"\xff\xfe"), Some(NoText::Unread));
    }
    assert_eq!(
        of(GivenTextKind::ToolDefinitions, b"[{]"),
        Some(NoText::NotJson)
    );
    assert_eq!(of(GivenTextKind::Instructions, b"[{]"), None);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_is_stored_and_recorded_once_and_only_its_own_upload_puts_its_file_right() {
    let kb = Kb::new();
    let fields = [
        ("name", "Asked"),
        ("format", "text/markdown"),
        ("instrument", r#"[{"name":"A pen"}]"#),
    ];
    let id = kb.said(("c", "q"), &fields, b"asked\n").await;
    assert_eq!(id, resource_named_by(["c", "q"]).as_str());
    let uri = kb.message_uri("c", &id);
    let place = kb.path(&uri);
    let at_place = || std::fs::read(&place).expect("the message is there");
    assert_eq!(at_place(), b"asked\n");
    assert_eq!(kb.lost(), Vec::<String>::new());
    let message = json!({ "resourceId": id, "contentChecksum": checksum(b"asked\n") });
    let turn = json!({ "conversationId": "c", "turnId": "q", "message": message });
    assert_eq!(
        kb.of_conversation("c"),
        [("yield:turn-added".to_owned(), turn)]
    );
    let recorded = kb.recorded();

    // As it was sent, and said to be written with something else.
    for fields in [&fields[..], &ASKED] {
        assert_eq!(kb.said(("c", "q"), fields, b"asked\n").await, id);
    }
    std::fs::write(&place, b"changed by hand\n").expect("it is changed");
    let text = [("name", "Asked"), ("format", "text/plain")];
    let named = [("name", "Said"), ("format", "text/markdown")];
    let after = [&ASKED[..], &[("priorTurnId", "q")]].concat();
    let answers = [&ASKED[..], &[("runId", "r")]].concat();
    let another = refused(
        StatusCode::UNPROCESSABLE_ENTITY,
        "Another turn is recorded under this id: q",
    );
    for (principal, fields, bytes) in [
        (ANOTHER, &ASKED[..], &b"asked\n"[..]),
        (PERSON, &ASKED, b"asked twice\n"),
        (PERSON, &text, b"asked\n"),
        (PERSON, &named, b"asked\n"),
        (PERSON, &after, b"asked\n"),
        (PERSON, &answers, b"asked\n"),
    ] {
        assert_eq!(kb.say(principal, ("c", "q"), fields, bytes).await, another);
    }
    assert_eq!(at_place(), b"changed by hand\n");
    assert_eq!(kb.said(("c", "q"), &fields, b"asked\n").await, id);
    assert_eq!(at_place(), b"asked\n");
    assert_eq!(kb.recorded(), recorded);
    assert_eq!(kb.beside(&uri).len(), 2, "its file and the log's");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_recorded_without_its_turn_is_given_it_by_its_own_upload_alone() {
    let mut kb = Kb::new();
    let id = kb.said(("c", "q"), &ASKED, b"asked\n").await;
    let conversation = StreamName::Conversation(ConversationId::new("c").expect("it is an id"));
    // As a crash between the two leaves it.
    let log = kb.archivist.record().log.stream_dir(&conversation);
    std::fs::remove_file(log.join("events-000001.jsonl")).expect("the log is there");
    kb.restart();
    let (status, _) = kb.say(PERSON, ("c", "q"), &ASKED, b"another\n").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    let (status, _) = kb.say(ANOTHER, ("c", "q"), &ASKED, b"asked\n").await;
    assert_eq!(status, StatusCode::UNPROCESSABLE_ENTITY);
    assert!(kb.of_conversation("c").is_empty());
    assert_eq!(kb.said(("c", "q"), &ASKED, b"asked\n").await, id);
    assert_eq!(kb.of_conversation("c").len(), 1);
    assert_eq!(kb.recorded(), 2);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_sent_twice_at_once_is_one_turn() {
    let kb = Kb::new();
    let send = || kb.said(("c", "q"), &ASKED, b"asked\n");
    let (one, two, three) = tokio::join!(send(), send(), send());
    assert_eq!((&one, &two), (&two, &three));
    assert_eq!(kb.recorded(), 2);
}

/// Whoever holds its conversation, or its resource, may be waiting for the
/// working tree behind an upload that is to have the tree to itself. That
/// upload waits for all who share the tree, so an upload that waits for the
/// conversation or the resource shares it not yet.
#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_waits_for_what_another_holds_keeps_nobody_from_the_working_tree() {
    let at_once = Duration::from_millis(100);
    let kb = Kb::new();
    let text = &checksum(b"Be brief.\n")[..32];
    let conversation = kb.archivist.conversations.hold("c").await;
    let resource = kb.archivist.resources.hold(text).await;
    let mut message = pin!(kb.said(("c", "q"), &ASKED, b"asked\n"));
    let mut given = pin!(kb.given("instructions", b"Be brief.\n"));
    assert!(timeout(at_once, &mut message).await.is_err(), "it waits");
    let alone = timeout(at_once, kb.archivist.files.write()).await;
    drop(alone.expect("a message that waits does not share the tree"));
    assert!(timeout(at_once, &mut given).await.is_err(), "it waits");
    let alone = timeout(at_once, kb.archivist.files.write()).await;
    drop(alone.expect("a text that waits does not share the tree"));
    drop((conversation, resource));
    assert_eq!(message.await, resource_named_by(["c", "q"]).as_str());
    assert_eq!(given.await, text);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_message_that_does_not_follow_or_cannot_be_stored_leaves_nothing() {
    let kb = Kb::new();
    kb.said(("c", "q"), &ASKED, b"asked\n").await;
    let recorded = kb.recorded();
    for (more, why) in [
        (
            ("priorTurnId", "gone"),
            "Turn gone is not in the conversation",
        ),
        (("runId", "gone"), "Run gone is not in the conversation"),
    ] {
        let fields = [&ASKED[..], &[more]].concat();
        let answer = kb.say(PERSON, ("c", "a"), &fields, b"said\n").await;
        assert_eq!(answer, refused(StatusCode::CONFLICT, why));
    }
    for (turn, fields, status) in [
        (("C", "q"), &ASKED[..], StatusCode::BAD_REQUEST),
        (("c", "q.1"), &ASKED, StatusCode::BAD_REQUEST),
        (("c", "a"), &ASKED[..1], StatusCode::BAD_REQUEST),
        (
            ("c", "a"),
            // Of a media type Xynolog knows, with what no header carries.
            &[ASKED[0], ("format", "text/markdown; title=\"a\nb\"")],
            StatusCode::BAD_REQUEST,
        ),
        (
            ("c", "a"),
            &[&ASKED[..], &[("instrument", " ")]].concat(),
            StatusCode::BAD_REQUEST,
        ),
        (
            ("c", "a"),
            &[&ASKED[..], &[("priorTurnId", "a/b")]].concat(),
            StatusCode::BAD_REQUEST,
        ),
    ] {
        assert_eq!(kb.say(PERSON, turn, fields, b"said\n").await.0, status);
    }
    let uri = kb.message_uri("c", resource_named_by(["c", "a"]).as_str());
    let place = kb.path(&uri);
    std::fs::create_dir_all(place.join("in the way")).expect("it is made");
    let there = kb.beside(&uri);
    let (status, body) = kb.say(PERSON, ("c", "a"), &ASKED, b"said\n").await;
    assert_eq!(status, StatusCode::INTERNAL_SERVER_ERROR);
    let why = body["error"].as_str().expect("it says why");
    assert!(why.contains(&uri), "{why}");
    assert_eq!(kb.beside(&uri), there);
    assert_eq!(kb.recorded(), recorded);
    std::fs::remove_dir_all(&place).expect("it is moved out of the way");
    // A field left empty is not sent.
    let fields = [&ASKED[..], &[("priorTurnId", ""), ("runId", "")]].concat();
    kb.said(("c", "a"), &fields, b"said\n").await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_text_is_kept_once_however_it_is_spelled_and_as_one_kind() {
    let kb = Kb::new();
    let id = kb
        .given("tool-definitions", br#"[{"b": 1.0, "a": "x"}]"#)
        .await;
    let uri = format!(
        "file://{}",
        archivist_layout_files_given_text_path(&checksum(br#"[{"a":"x","b":1}]"#))
    );
    std::fs::write(kb.path(&uri), b"changed by hand").expect("it is changed");
    let again = kb
        .given("tool-definitions", br#"[ {"a":"x","b":1e0} ]"#)
        .await;
    assert_eq!(again, id);
    assert_eq!(
        std::fs::read(kb.path(&uri)).expect("it is kept"),
        br#"[{"a":"x","b":1}]"#
    );
    assert_eq!(
        kb.give("instructions", br#"[{"a":"x","b":1}]"#).await,
        refused(
            StatusCode::UNPROCESSABLE_ENTITY,
            "This text is recorded as another kind: tool-definitions"
        )
    );
    assert_eq!(kb.recorded(), 1);
    assert_eq!(kb.beside(&uri).len(), 1);
}

/// A conversation in which a run that answers `q` has called a tool.
async fn a_run(kb: &Kb) -> (String, String) {
    let question = kb.said(("c", "q"), &ASKED, b"asked\n").await;
    let text = kb.given("instructions", b"Be brief.\n").await;
    kb.does(ConversationStartRun::NAME, start(&text)).await;
    kb.does(ConversationCallTools::NAME, calls("k", json!(1)))
        .await;
    (question, text)
}

fn start(text: &str) -> Value {
    json!({ "conversationId": "c", "runId": "r", "answersTurnId": "q",
            "givenResourceIds": [text], "shownFromTurnId": "q" })
}

fn calls(id: &str, limit: Value) -> Value {
    json!({ "conversationId": "c", "runId": "r",
            "calls": [{ "callId": id, "tool": "browse", "arguments": { "limit": limit } }] })
}

fn result(id: &str, told: &str) -> Value {
    json!({ "conversationId": "c", "runId": "r", "callId": id,
            "outcome": "returned", "told": told })
}

fn end(run: &str) -> Value {
    json!({ "conversationId": "c", "runId": run, "outcome": "stopped" })
}

#[tokio::test(flavor = "multi_thread")]
async fn a_command_sent_again_is_answered_and_records_nothing_whatever_came_since() {
    let kb = Kb::new();
    let (question, text) = a_run(&kb).await;
    kb.does(ConversationReturnTool::NAME, result("k", "One."))
        .await;
    kb.does(ConversationEndRun::NAME, end("r")).await;
    let turn = json!({ "conversationId": "c", "turnId": "t", "priorTurnId": "q",
                       "resourceId": question });
    kb.does(YieldAddTurn::NAME, turn.clone()).await;
    let recorded = kb.recorded();
    let commands = [
        (YieldAddTurn::NAME, turn.clone()),
        (ConversationStartRun::NAME, start(&text)),
        (ConversationCallTools::NAME, calls("k", json!(1.0))),
        (ConversationReturnTool::NAME, result("k", "One.")),
        (ConversationEndRun::NAME, end("r")),
    ];
    for (channel, command) in &commands {
        kb.does(channel, command.clone()).await;
        let pen = json!([{ "name": "A pen" }]);
        kb.does(channel, with(command, "instrument", pen)).await;
    }

    let taken = |kind: &str, id: &str| {
        json!([
            format!("Another {kind} is recorded under this id: {id}"),
            null
        ])
    };
    let over = json!(["Run r is over", null]);
    let whys = [
        taken("turn", "t"),
        taken("run", "r"),
        taken("call", "k"),
        taken("call", "k"),
        over.clone(),
    ];
    for ((channel, command), why) in commands.iter().zip(&whys) {
        let answer = kb.asked(ANOTHER, channel, command.clone()).await;
        assert_eq!(answer, Err(why.clone()), "{channel}, another's");
    }
    let otherwise = [
        with(&turn, "priorTurnId", json!("t")),
        with(&start(&text), "givenResourceIds", json!([])),
        calls("k", json!(2)),
        result("k", "Two."),
        with(&end("r"), "outcome", json!("failed")),
    ];
    for (((channel, _), command), why) in commands.iter().zip(otherwise).zip(whys) {
        let answer = kb.asked(PERSON, channel, command).await;
        assert_eq!(answer, Err(why), "{channel}, otherwise");
    }
    // What the run has no more place for.
    for (channel, command) in [
        (ConversationCallTools::NAME, calls("l", json!(1))),
        (ConversationReturnTool::NAME, result("l", "One.")),
    ] {
        assert_eq!(
            kb.asked(PERSON, channel, command).await,
            Err(over.clone()),
            "{channel}"
        );
    }
    assert_eq!(kb.recorded(), recorded);
}

#[tokio::test(flavor = "multi_thread")]
async fn what_does_not_fit_its_conversation_is_refused_and_records_nothing() {
    let kb = Kb::new();
    let not_there = |what: &str| json!([what, "not-found"]);
    for (channel, command) in [
        (
            MarkNameConversation::NAME,
            json!({ "conversationId": "c", "name": "Early" }),
        ),
        (ConversationStartRun::NAME, start("x")),
        (ConversationCallTools::NAME, calls("k", json!(1))),
        (ConversationReturnTool::NAME, result("k", "One.")),
        (ConversationEndRun::NAME, end("r")),
    ] {
        let answer = kb.asked(PERSON, channel, command).await;
        let why = Err(not_there("Conversation not found"));
        assert_eq!(answer, why, "{channel}");
    }
    assert_eq!(kb.recorded(), 0);

    let (question, text) = a_run(&kb).await;
    kb.said(("c", "beside"), &ASKED, b"asked beside\n").await;
    let recorded = kb.recorded();
    let turn = |prior: Option<&str>, run: Option<&str>, resource: &str| {
        let mut turn = json!({ "conversationId": "c", "turnId": "t", "resourceId": resource });
        for (member, said) in [("priorTurnId", prior), ("runId", run)] {
            if let Some(said) = said {
                turn[member] = json!(said);
            }
        }
        turn
    };
    let again = |member, said| with(&with(&start(&text), "runId", json!("r2")), member, said);
    let twice = json!([
        { "callId": "l", "tool": "browse", "arguments": {} },
        { "callId": "l", "tool": "browse", "arguments": {} }
    ]);
    for (channel, command, why) in [
        (
            YieldAddTurn::NAME,
            turn(None, None, "gone"),
            not_there("Resource not found"),
        ),
        (
            YieldAddTurn::NAME,
            turn(Some("gone"), None, &question),
            not_there("Turn gone is not in the conversation"),
        ),
        (
            YieldAddTurn::NAME,
            turn(Some("q"), Some("gone"), &question),
            not_there("Run gone is not in the conversation"),
        ),
        (
            YieldAddTurn::NAME,
            turn(Some("beside"), Some("r"), &question),
            json!([
                "The turn does not come after turn q, which run r answers",
                null
            ]),
        ),
        (
            YieldAddTurn::NAME,
            turn(None, Some("r"), &question),
            json!([
                "The turn does not come after turn q, which run r answers",
                null
            ]),
        ),
        (
            ConversationStartRun::NAME,
            again("answersTurnId", json!("gone")),
            not_there("Turn gone is not in the conversation"),
        ),
        (
            ConversationStartRun::NAME,
            again("shownFromTurnId", json!("beside")),
            json!(["Turn beside is not on the way back from turn q", null]),
        ),
        (
            ConversationStartRun::NAME,
            again("callsShownFromTurnId", json!("beside")),
            json!(["Turn beside is not on the way back from turn q", null]),
        ),
        (
            ConversationStartRun::NAME,
            again("givenResourceIds", json!([text, question])),
            json!([
                format!("Resource {question} holds no text given to a model"),
                null
            ]),
        ),
        (
            ConversationStartRun::NAME,
            again("givenResourceIds", json!(["gone"])),
            json!(["Resource gone holds no text given to a model", null]),
        ),
        (
            ConversationCallTools::NAME,
            with(&calls("l", json!(1)), "calls", twice),
            json!(["Another call is recorded under this id: l", null]),
        ),
        (
            ConversationReturnTool::NAME,
            result("l", "One."),
            not_there("Run r made no call l"),
        ),
        (
            ConversationEndRun::NAME,
            end("gone"),
            not_there("Run gone is not in the conversation"),
        ),
        (
            YieldUpdate::NAME,
            json!({ "resourceId": question, "storageUri": kb.message_uri("c", &question),
                    "contentChecksum": checksum(b"asked\n"), "byteSize": 6 }),
            json!([
                format!(
                    "The content of resource {question} does not change: it was made as message"
                ),
                null
            ]),
        ),
    ] {
        let answer = kb.asked(PERSON, channel, command.clone()).await;
        assert_eq!(answer, Err(why), "{channel} {command}");
    }
    assert_eq!(kb.recorded(), recorded);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_conversation_is_answered_as_its_log_adds_up_after_a_restart_too() {
    let mut kb = Kb::new();
    let (question, text) = a_run(&kb).await;
    kb.does(ConversationReturnTool::NAME, result("k", "One."))
        .await;
    kb.does(ConversationCallTools::NAME, calls("l", json!(2)))
        .await;
    let answers = [&ASKED[..], &[("priorTurnId", "q"), ("runId", "r")]].concat();
    let answered = kb.said(("c", "a"), &answers, b"One.\n").await;
    let named = json!({ "conversationId": "c", "name": "Counting" });
    kb.does(MarkNameConversation::NAME, named.clone()).await;
    let recorded = kb.recorded();
    kb.does(MarkNameConversation::NAME, named).await;
    assert_eq!(kb.recorded(), recorded, "it is called that already");
    kb.said(("d", "q"), &ASKED, b"asked elsewhere\n").await;
    let document = kb.resource("file://sketches/plain.png", b"plain").await;

    for _ in 0..2 {
        let id = ConversationId::new("c").expect("it is an id");
        let read = browse::conversation(&kb.archivist, &id);
        let read = json!(read.expect("it is read").expect("it is there"));
        assert_eq!(
            [&read["title"], &read["name"]],
            [&json!("Counting"), &json!("Counting")]
        );
        assert_eq!(read["turns"][0]["message"]["resourceId"], json!(question));
        assert_eq!(read["turns"][1]["message"]["resourceId"], json!(answered));
        assert_eq!(read["turns"][1]["by"]["@id"], json!(PERSON));
        assert_eq!(read["runs"][0]["state"], json!("answered"));
        assert_eq!(read["runs"][0]["ended"], read["turns"][1]["added"]);
        assert_eq!(read["runs"][0]["given"][0]["resourceId"], json!(text));

        let run_id = RunId::new("r").expect("it is an id");
        let run = browse::conversation_run(&kb.archivist, &id, &run_id);
        let RunRead::Run(run) = run.expect("it is read") else {
            panic!("the run is there");
        };
        let run = json!(run);
        assert_eq!(run["run"], read["runs"][0]);
        assert_eq!(run["steps"][0]["calls"][0]["result"]["told"], json!("One."));
        assert_eq!(run["steps"][1]["calls"][0].get("result"), None);

        let listed = |request| kb.asked(PERSON, BrowseConversationsRequested::NAME, request);
        let ids = |answer: Result<Value, Value>| {
            let response = answer.expect("it is listed")["response"].clone();
            let ids = response["conversations"].as_array().expect("a list").iter();
            let ids: Vec<_> = ids.map(|c| c["conversationId"].clone()).collect();
            (json!(ids), response["total"].clone())
        };
        assert_eq!(ids(listed(json!({})).await), (json!(["d", "c"]), json!(2)));
        let second = json!({ "offset": 1, "limit": 1 });
        assert_eq!(ids(listed(second).await), (json!(["c"]), json!(2)));
        let some = json!({ "conversationIds": ["c", "gone"] });
        assert_eq!(ids(listed(some).await), (json!(["c"]), json!(1)));

        for (made_for_conversation, count) in [(true, 4), (false, 1)] {
            let request = json!({ "madeForConversation": made_for_conversation });
            let answer = kb.asked(PERSON, BrowseResourcesRequested::NAME, request);
            let response = answer.await.expect("they are listed")["response"].clone();
            assert_eq!(response["total"], json!(count));
            if !made_for_conversation {
                assert_eq!(response["resources"][0]["@id"], json!(document));
            }
        }
        kb.restart();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn what_no_conversation_has_is_not_found() {
    let kb = Kb::new();
    a_run(&kb).await;
    let id = |id| ConversationId::new(id).expect("it is an id");
    let read = browse::conversation(&kb.archivist, &id("d"));
    assert!(read.expect("it is read").is_none());
    let run = RunId::new("s").expect("it is an id");
    let read = |conversation| browse::conversation_run(&kb.archivist, &conversation, &run);
    assert!(matches!(read(id("c")), Ok(RunRead::NoRun)));
    assert!(matches!(read(id("d")), Ok(RunRead::NoConversation)));
}
