//! The Smelter as a process: what it is started with, the order it refuses
//! in, and what it says when it does not start. Each refusal is one line,
//! the boot-refusal table's `line`, on stderr, with nothing on stdout, and
//! status 1. Then the order it starts in, as far as its vector index, against
//! an issuer, a gateway and an index stood in for
//! (`xynolog_service::testing::stand_in`), and its being told to stop at each
//! point of it: it signs in, asks the knowledge base which it is on a stream
//! of its own, and closes that stream before it reaches its index.
//!
//! How a document that is not the schema's is refused is `xynolog-core`'s
//! `config::read`, held by its own tests.

use serde_json::{Value, json};
use std::net::Ipv4Addr;
use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;
use tokio::net::{TcpListener, TcpStream};
use tokio::process::Command;
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_no_service_account,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unset,
};
use xynolog::types::{Fault, FrameRefusalReason};
use xynolog_service::knowledge_base::confirming_channels;
use xynolog_service::testing::process::{self, exited, said, service, tell_to_stop};
use xynolog_service::testing::stand_in::{KnowledgeBase, StoodIn, Store};

const ACCOUNT: [(&str, &str); 2] = [
    ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-smelter"),
    ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
];
const TOKEN: (&str, &str) = ("QDRANT_TOKEN", "a-token");

/// The domain of the knowledge base the document names.
const NAMED: &str = "example.github.io:example-kb";

/// How long a Smelter that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// A port that is listened on, and the port's number.
async fn listening() -> (TcpListener, u16) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .expect("a port is taken");
    let port = listener.local_addr().expect("the port taken").port();
    (listener, port)
}

/// The first connection to `listener`, once there is one. Whoever dialled
/// waits for an answer for as long as it is held.
async fn dialled(listener: &TcpListener) -> TcpStream {
    let (connection, _) = tokio::time::timeout(GETS_THERE_WITHIN, listener.accept())
        .await
        .expect("it is dialled within the time given")
        .expect("a connection");
    connection
}

fn voyage() -> Value {
    json!({"type": "voyage", "model": "voyage-3", "endpoint": "http://127.0.0.1:1/v1/embeddings", "apiKeyEnv": "VOYAGE_API_KEY"})
}

/// A document whose every address is one where nothing listens.
fn document() -> Value {
    json!({
        "kb": {"name": "example-kb", "domain": NAMED},
        "gatewayUrl": "http://127.0.0.1:1",
        "identity": {"issuer": "http://127.0.0.1:1/realms/xynolog"},
        "archivist": {"host": "127.0.0.1", "port": 1},
        "embedding": {"type": "ollama", "model": "nomic-embed-text", "baseUrl": "http://127.0.0.1:1"},
        "vectors": {"type": "qdrant", "host": "127.0.0.1", "port": 1, "tokenEnv": "QDRANT_TOKEN"},
        "chunking": {"chunkSize": 512, "overlap": 64},
        "pdfsAtOnce": 1,
        "cursorsPath": "/tmp/xynolog/smelter-cursors.json",
        "port": 24101,
        "logLevel": "warn",
        "logFormat": "simple",
    })
}

fn with(member: &str, value: Value) -> Value {
    let mut document = document();
    document[member] = value;
    document
}

fn without(member: &str) -> Value {
    let Value::Object(mut document) = document() else {
        panic!("a document is an object");
    };
    document.remove(member).expect("a member of the document");
    Value::Object(document)
}

fn written(name: &str, document: &Value) -> PathBuf {
    process::written("smelter", name, &document.to_string())
}

/// A Smelter to be started with `arguments`, and nothing in its environment
/// but `environment` and the machine's `PATH`.
fn smelter(arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    let mut smelter = service(
        env!("CARGO_BIN_EXE_xynolog-smelter"),
        arguments,
        environment,
    );
    // Where the programs it runs are found: what it starts is the `tesseract` its machine has.
    smelter.env(
        "PATH",
        std::env::var("PATH").expect("the tests run with a PATH"),
    );
    smelter
}

/// What a Smelter started with `arguments` and nothing in its environment
/// but `environment` and the machine's `PATH` said, refusing to start.
async fn refused(arguments: &[&str], environment: &[(&str, &str)]) -> String {
    process::refused(smelter(arguments, environment)).await
}

#[tokio::test]
async fn the_document_is_named_by_a_flag_and_never_guessed() {
    let unnamed = said(&service_environment_boot_refusals_refusals_unnamed(
        "smelter",
    ));
    for arguments in [
        &[][..],
        &["--config"],
        &["--config", "--verbose"],
        &["--config="],
    ] {
        assert_eq!(refused(arguments, &ACCOUNT).await, unnamed, "{arguments:?}");
    }
}

#[tokio::test]
async fn a_document_that_is_not_the_schemas_is_refused_before_its_environment_is_read() {
    let path = written("without-vectors", &without("vectors"));
    let path = path.to_str().expect("a path");
    let lacks_vectors = Fault {
        member: "vectors".to_owned(),
        reason: FrameRefusalReason::Lacks,
    };
    let invalid = service_environment_boot_refusals_refusals_invalid(
        path,
        "smelter",
        "SmelterConfig",
        &lacks_vectors.to_string(),
    );
    assert_eq!(refused(&["--config", path], &[]).await, said(&invalid));
}

#[tokio::test]
async fn an_index_held_in_the_smelters_own_memory_is_refused() {
    let path = written("memory", &with("vectors", json!({"type": "memory"})));
    assert_eq!(
        refused(
            &["--config", path.to_str().expect("a path")],
            &[ACCOUNT[0], ACCOUNT[1], TOKEN]
        )
        .await,
        said(
            "vectors.type is memory: an index held in the smelter's own memory could not be searched by anything else"
        )
    );
}

#[tokio::test]
async fn the_account_is_settled_before_the_providers_key_and_that_before_the_indexs_token() {
    let keyed = written("keyed", &with("embedding", voyage()));
    let arguments = ["--config", keyed.to_str().expect("a path")];
    let [id, secret] = ACCOUNT;
    let no_account = |missing: &str| {
        said(&service_environment_boot_refusals_refusals_no_service_account(missing, "smelter"))
    };
    let unset = |field: &str, name: &str| {
        said(&service_environment_boot_refusals_refusals_unset(
            field, name,
        ))
    };
    let in_order: [(Vec<(&str, &str)>, String); 6] = [
        (
            vec![],
            no_account("XYNOLOG_OIDC_CLIENT_ID and XYNOLOG_OIDC_CLIENT_SECRET"),
        ),
        (
            vec![id, ("XYNOLOG_OIDC_CLIENT_SECRET", "")],
            no_account("XYNOLOG_OIDC_CLIENT_SECRET"),
        ),
        (
            vec![id, secret],
            unset("/embedding/apiKeyEnv", "VOYAGE_API_KEY"),
        ),
        (
            vec![id, secret, ("VOYAGE_API_KEY", "")],
            unset("/embedding/apiKeyEnv", "VOYAGE_API_KEY"),
        ),
        (
            vec![id, secret, ("VOYAGE_API_KEY", "a-key")],
            unset("/vectors/tokenEnv", "QDRANT_TOKEN"),
        ),
        (
            vec![
                id,
                secret,
                ("VOYAGE_API_KEY", "a-key"),
                ("QDRANT_TOKEN", ""),
            ],
            unset("/vectors/tokenEnv", "QDRANT_TOKEN"),
        ),
    ];
    for (environment, refusal) in in_order {
        assert_eq!(
            refused(&arguments, &environment).await,
            refusal,
            "{environment:?}"
        );
    }
}

#[tokio::test]
async fn a_provider_that_takes_no_key_is_asked_for_none() {
    // An Ollama's part of the document names no variable. With its account and its index's token, nothing is
    // refused before it signs in; nothing listens where its issuer is, so it gets that far and no further.
    let path = written("ollama", &document());
    let said = refused(
        &["--config", path.to_str().expect("a path")],
        &[ACCOUNT[0], ACCOUNT[1], TOKEN],
    )
    .await;
    assert!(said.contains("cannot sign in"), "{said}");
}

/// The document of a Smelter whose issuer, gateway and vector index are
/// `stood_in`'s.
fn at(stood_in: &StoodIn) -> Value {
    let mut document = document();
    document["gatewayUrl"] = json!(stood_in.gateway());
    document["identity"] = json!({"issuer": stood_in.issuer()});
    document["vectors"]["port"] = json!(stood_in.store_port());
    document
}

/// A Smelter to be started on `document` with everything else it is started
/// with.
fn started_on(name: &str, document: &Value) -> Command {
    let path = written(name, document);
    smelter(
        &["--config", path.to_str().expect("a path")],
        &[ACCOUNT[0], ACCOUNT[1], TOKEN],
    )
}

/// A Smelter started at `stood_in`, as it ended.
async fn started_at(name: &str, stood_in: &StoodIn) -> Output {
    stood_in.ended(started_on(name, &at(stood_in))).await
}

/// What a Smelter is started against: its index refuses to be reached, so
/// what is reached after it is not these tests'.
async fn stood_in(knowledge_base: KnowledgeBase) -> StoodIn {
    StoodIn::new("smelter", knowledge_base, Store::refusing("vector index")).await
}

/// The stream the Smelter asks its knowledge base on, opened: the channels
/// `confirming_channels` names, which
/// `packages/rust/service/tests/knowledge_base.rs` holds to be the answer's
/// replies and not `smelt:rebuild-anchors`, which it cannot answer yet.
fn asked_on() -> String {
    format!("opened {}", confirming_channels().join(" "))
}

#[tokio::test]
async fn it_asks_the_knowledge_base_which_it_is_on_a_stream_of_its_own_and_closes_it_before_it_reaches_its_index()
 {
    let stood_in = stood_in(KnowledgeBase::as_domain(NAMED)).await;

    let ended = started_at("asks", &stood_in).await;

    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        stood_in.done().await,
        [
            "signed in",
            asked_on().as_str(),
            "asked browse:kb-requested",
            "closed",
            "reached the vector index"
        ]
    );
}

#[tokio::test]
async fn where_the_knowledge_base_says_it_is_another_it_refuses_naming_both_and_reaches_no_index() {
    let stood_in = stood_in(KnowledgeBase::as_domain("example.github.io:other-kb")).await;

    let ended = started_at("another", &stood_in).await;

    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        stood_in.done().await,
        [
            "signed in",
            asked_on().as_str(),
            "asked browse:kb-requested",
            "closed"
        ]
    );
    assert_eq!(
        String::from_utf8(ended.stderr).expect("UTF-8"),
        said(
            "The knowledge base at the gateway is did:web:example.github.io:other-kb, and the document names did:web:example.github.io:example-kb"
        )
    );
}

#[tokio::test]
async fn told_to_stop_while_it_signs_in_it_exits_0() {
    let (issuer, port) = listening().await;
    let realm = format!("http://127.0.0.1:{port}/realms/xynolog");
    let running = started_on("signs-in", &with("identity", json!({"issuer": realm})))
        .spawn()
        .expect("it is started");

    let _unanswered = dialled(&issuer).await;
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;

    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
}

/// What a Smelter told to stop while `knowledge_base` had not said which it
/// is did, having exited with status 0 and refused nothing.
async fn stopped_asking(name: &str, knowledge_base: KnowledgeBase) -> Vec<String> {
    let stood_in = stood_in(knowledge_base).await;
    let ended = started_at(name, &stood_in).await;
    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    stood_in.done().await
}

#[tokio::test]
async fn told_to_stop_while_it_asks_it_exits_0_having_reached_no_index() {
    let asked_once = [
        "signed in",
        &asked_on(),
        "asked browse:kb-requested",
        "closed",
    ];
    // Where nothing is there to answer, and where what is there does not.
    assert_eq!(
        stopped_asking("away", KnowledgeBase::away(NAMED)).await,
        asked_once
    );
    assert_eq!(
        stopped_asking("silent", KnowledgeBase::silent(NAMED)).await,
        asked_once
    );
}

/// A vector index that is there and states no stamp, said in one answer to
/// whatever it is asked.
const UNSTAMPED: Store = Store {
    named: "vector index",
    status: 200,
    media: "application/json",
    body: r#"{"result": {"status": "completed", "config": {"metadata": null}, "count": 0}}"#,
};

#[tokio::test]
async fn told_to_stop_while_it_makes_its_index_anew_it_exits_0_having_forgotten_its_cursors() {
    let stood_in = StoodIn::new("smelter", KnowledgeBase::as_domain(NAMED), UNSTAMPED).await;
    let (provider, port) = listening().await;
    let cursors = written("makes-anew-cursors", &json!({"res-1": 2}));
    let mut document = at(&stood_in);
    document["embedding"]["baseUrl"] = json!(format!("http://127.0.0.1:{port}"));
    document["cursorsPath"] = json!(cursors);
    let running = stood_in.start(started_on("makes-anew", &document));

    // Where every collection is there, how wide a vector is is asked only to make the index anew.
    let _unanswered = dialled(&provider).await;
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;

    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    let kept = std::fs::read_to_string(cursors).expect("the cursors' file");
    assert_eq!(kept, "{}");
}

#[tokio::test]
async fn told_to_stop_while_its_index_connects_it_exits_0() {
    let stood_in = stood_in(KnowledgeBase::as_domain(NAMED)).await;
    let (index, port) = listening().await;
    let mut document = at(&stood_in);
    document["vectors"]["port"] = json!(port);
    let running = stood_in.start(started_on("connects", &document));

    let _unanswered = dialled(&index).await;
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;

    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
}
