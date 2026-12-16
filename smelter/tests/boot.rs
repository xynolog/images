//! The Smelter as a process: what it is started with, the order it refuses
//! in, and what it says when it does not start. Each refusal is one line,
//! the boot-refusal table's `line`, on stderr, with nothing on stdout, and
//! status 1. Then the order it starts in, as far as its vector index, against
//! an issuer, a gateway and an index stood in for (`stand_in`): it signs in,
//! asks the knowledge base which it is on a stream of its own, and closes
//! that stream before it reaches its index.
//!
//! How a document that is not the schema's is refused is `xynolog-core`'s
//! `read_held`, held by its own tests.

mod stand_in;

use serde_json::{Value, json};
use stand_in::{KnowledgeBase, StoodIn};
use std::path::PathBuf;
use std::process::{Output, Stdio};
use std::time::Duration;
use tokio::process::Command;
use xynolog::service_texts::{
    service_environment_boot_refusals_line, service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_no_service_account,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unset, worker_messages_reasons_missing,
};
use xynolog_service::knowledge_base::confirming_channels;

const ACCOUNT: [(&str, &str); 2] = [
    ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-smelter"),
    ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
];
const TOKEN: (&str, &str) = ("QDRANT_TOKEN", "a-token");

/// How long a Smelter is given to get as far as it gets, and exit.
const ENDS_WITHIN: Duration = Duration::from_secs(20);

/// The domain of the knowledge base the document names.
const NAMED: &str = "example.github.io:example-kb";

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

/// A file of its own for each document a test writes, named for the test.
fn written(name: &str, document: &Value) -> PathBuf {
    let path = std::env::temp_dir().join(format!(
        "xynolog-smelter-boot-{}-{name}.json",
        std::process::id()
    ));
    std::fs::write(&path, document.to_string()).expect("the document is written");
    path
}

/// A Smelter started with `arguments`, and nothing in its environment but
/// `environment` and the machine's `PATH`.
fn smelter(arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    let mut smelter = Command::new(env!("CARGO_BIN_EXE_xynolog-smelter"));
    smelter
        .args(arguments)
        .env_clear()
        // Where the programs it runs are found: what it starts is the `tesseract` its machine has.
        .env(
            "PATH",
            std::env::var("PATH").expect("the tests run with a PATH"),
        )
        .envs(environment.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    smelter
}

/// What a Smelter wrote and how it exited, once it has.
async fn exited(ending: impl Future<Output = std::io::Result<Output>>) -> Output {
    tokio::time::timeout(ENDS_WITHIN, ending)
        .await
        .expect("it ends within the time given")
        .expect("it is started")
}

/// What a Smelter started with `arguments` and nothing in its environment
/// but `environment` and the machine's `PATH` wrote on stderr, having
/// written nothing on stdout and exited with status 1.
async fn refused(arguments: &[&str], environment: &[(&str, &str)]) -> String {
    let ended = exited(smelter(arguments, environment).output()).await;
    assert_eq!(ended.status.code(), Some(1), "{arguments:?}");
    assert_eq!(String::from_utf8_lossy(&ended.stdout), "", "{arguments:?}");
    String::from_utf8(ended.stderr).expect("UTF-8")
}

/// What is written for a refusal: its line, once.
fn said(refusal: &str) -> String {
    format!("{}\n", service_environment_boot_refusals_line(refusal))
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
    let invalid = service_environment_boot_refusals_refusals_invalid(
        path,
        "smelter",
        "SmelterConfig",
        &worker_messages_reasons_missing("vectors"),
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
    document["vectors"]["port"] = json!(stood_in.index_port());
    document
}

/// A Smelter started at `stood_in` with everything it is started with, as
/// it ended.
async fn started_at(name: &str, stood_in: &StoodIn) -> Output {
    let path = written(name, &at(stood_in));
    let running = smelter(
        &["--config", path.to_str().expect("a path")],
        &[ACCOUNT[0], ACCOUNT[1], TOKEN],
    )
    .spawn()
    .expect("it is started");
    stood_in.started(running.id().expect("a Smelter running has a process"));
    exited(running.wait_with_output()).await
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
    let stood_in = StoodIn::new(KnowledgeBase::as_domain(NAMED)).await;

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
    let stood_in = StoodIn::new(KnowledgeBase::as_domain("example.github.io:other-kb")).await;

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
async fn told_to_stop_while_it_asks_it_exits_0_having_reached_no_index() {
    let stood_in = StoodIn::new(KnowledgeBase::away(NAMED)).await;

    let ended = started_at("stopped", &stood_in).await;

    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(
        stood_in.done().await,
        [
            "signed in",
            asked_on().as_str(),
            "asked browse:kb-requested",
            "closed"
        ]
    );
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
}
