//! The Librarian as a process: what it is started with, the order it refuses
//! in, and what it says when it does not start. Each refusal is one line, the
//! boot-refusal table's `line`, on stderr, with nothing on stdout, status 1,
//! and nothing dialled. Then the order it starts in, against an issuer, a
//! gateway, a graph database and a vector index stood in for
//! (`xynolog_service::testing::stand_in`), and its being told to stop at each
//! point of it: it signs in, asks the knowledge base which it is on a stream
//! of its own, closes that stream before it reaches its graph database and
//! then its vector index, takes requests, and answers for its health.
//!
//! What it answers is `xynolog-librarian-answers`', held by that crate's
//! tests.

use serde_json::{Value, json};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Output;
use std::time::Duration;
use tokio::process::{Child, Command};
use xynolog::channels::{Channel, GatherRequested};
use xynolog::identity::kb_did;
use xynolog::read_as;
use xynolog::service_texts::{
    librarian_messages_boot_api_key_unnamed, librarian_messages_boot_catalogue_refused,
    librarian_messages_boot_graph_in_memory, librarian_messages_boot_provider_unmade,
    librarian_messages_boot_schema_unheld, librarian_messages_boot_secret_unset,
    librarian_messages_boot_service_account_unset, librarian_messages_boot_settle_too_long,
    librarian_messages_boot_vectors_in_memory, service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unreadable, worker_messages_boot_cannot_listen,
    worker_messages_errors_catalogue_no_structured_outputs,
    worker_messages_factory_catalogue_lacks_model, worker_messages_factory_key_required,
    worker_messages_factory_not_made,
};
use xynolog::types::{
    ConnectionState, Fault, FrameRefusalReason, LibrarianHealth, LibrarianHealthActorsItem,
};
use xynolog_librarian_answers::asked::LastAsked;
use xynolog_librarian_answers::librarian::channels;
use xynolog_service::knowledge_base::confirming_channels;
use xynolog_service::testing::process::{self, exited, said, service, tell_to_stop};
use xynolog_service::testing::stand_in::{KnowledgeBase, StoodIn, Store};

const ID: (&str, &str) = ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-librarian");
const SECRET: (&str, &str) = ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret");
const PASSWORD: (&str, &str) = ("NEO4J_PASSWORD", "n30");
const TOKEN: (&str, &str) = ("QDRANT_TOKEN", "a-token");
/// Everything in the environment of a Librarian whose document names no key.
const EVERYTHING: [(&str, &str); 4] = [ID, SECRET, PASSWORD, TOKEN];

/// The domain of the knowledge base the document names.
const NAMED: &str = "example.github.io:example-kb";

/// How long a Librarian that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// A port that is listened on and never answers: whatever dials it is seen
/// to have, and waits.
struct Silent(TcpListener);

impl Silent {
    fn new() -> Silent {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port is taken");
        listener
            .set_nonblocking(true)
            .expect("it is asked without waiting");
        Silent(listener)
    }

    fn port(&self) -> u16 {
        self.0.local_addr().expect("the port taken").port()
    }

    /// Whoever dialled it and is not taken yet.
    fn dialled(&self) -> Option<TcpStream> {
        match self.0.accept() {
            Ok((connection, _)) => Some(connection),
            Err(nobody) if nobody.kind() == std::io::ErrorKind::WouldBlock => None,
            Err(failure) => panic!("whether it was dialled is not known: {failure}"),
        }
    }

    /// The first connection to it, once there is one.
    async fn once_dialled(&self) -> TcpStream {
        tokio::time::timeout(GETS_THERE_WITHIN, async {
            loop {
                if let Some(connection) = self.dialled() {
                    return connection;
                }
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .expect("it is dialled within the time given")
    }
}

fn neo4j(uri: &str) -> Value {
    json!({"type": "neo4j", "uri": uri, "username": "neo4j", "passwordEnv": "NEO4J_PASSWORD", "database": "neo4j"})
}

fn qdrant(port: u16) -> Value {
    json!({"type": "qdrant", "host": "127.0.0.1", "port": port, "tokenEnv": "QDRANT_TOKEN"})
}

/// An actor's part of the document, whose engine is `provider`'s.
fn engine(provider: &str) -> Value {
    json!({"engine": {"provider": provider, "model": "a-model"}, "baseUrl": "http://127.0.0.1:1"})
}

/// A document whose every address is at `port` of this machine.
fn document(port: u16) -> Value {
    json!({
        "kb": {"name": "example-kb", "domain": NAMED},
        "gatewayUrl": format!("http://127.0.0.1:{port}"),
        "identity": {"issuer": format!("http://127.0.0.1:{port}/realms/xynolog")},
        "archivist": {"host": "127.0.0.1", "port": port},
        "graph": neo4j(&format!("bolt://127.0.0.1:{port}")),
        "vectors": qdrant(port),
        "embedding": {"type": "ollama", "model": "nomic-embed-text", "baseUrl": format!("http://127.0.0.1:{port}")},
        "matcher": engine("ollama"),
        "gatherer": engine("ollama"),
        "modelCatalogue": "/usr/share/xynolog/model-catalogue.json",
        "gather": {"settleTimeoutMs": 15000},
        "search": {"semanticFloor": 0.6},
        "port": 24104,
        "logLevel": "warn",
        "logFormat": "simple",
    })
}

fn without(mut document: Value, member: &str) -> Value {
    document
        .as_object_mut()
        .expect("a document is an object")
        .remove(member)
        .expect("a member of the document");
    document
}

fn with(mut document: Value, member: &str, value: Value) -> Value {
    document[member] = value;
    document
}

/// A Librarian to be started with `arguments`, and nothing in its
/// environment but `environment`.
fn librarian(arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    service(
        env!("CARGO_BIN_EXE_xynolog-librarian"),
        arguments,
        environment,
    )
}

/// Where a document is written that a Librarian is started on, whose every
/// address is `nowhere`'s: a Librarian that refuses to start dials none.
struct Refusing {
    nowhere: Silent,
    path: PathBuf,
}

impl Refusing {
    /// `name` is the test's, which no other uses.
    fn new(name: &str) -> Refusing {
        Refusing {
            nowhere: Silent::new(),
            path: process::written("librarian", name, ""),
        }
    }

    fn document(&self) -> Value {
        document(self.nowhere.port())
    }

    fn path(&self) -> &str {
        self.path.to_str().expect("a path")
    }

    /// What a Librarian started with `arguments` said, refusing to start.
    async fn refused_with(&self, arguments: &[&str], environment: &[(&str, &str)]) -> String {
        let said = process::refused(librarian(arguments, environment)).await;
        assert!(
            self.nowhere.dialled().is_none(),
            "{arguments:?} {environment:?}"
        );
        said
    }

    /// What a Librarian started on `document` said, refusing to start.
    async fn refused(&self, document: &Value, environment: &[(&str, &str)]) -> String {
        std::fs::write(&self.path, document.to_string()).expect("the document is written");
        self.refused_with(&["--config", self.path()], environment)
            .await
    }

    /// What is said of a document whose first fault is `reason` at `member`.
    fn faulty(&self, member: &str, reason: FrameRefusalReason) -> String {
        let fault = Fault {
            member: member.to_owned(),
            reason,
        };
        said(&service_environment_boot_refusals_refusals_invalid(
            self.path(),
            "librarian",
            "LibrarianConfig",
            &fault.to_string(),
        ))
    }

    fn lacking(&self, member: &str) -> String {
        self.faulty(member, FrameRefusalReason::Lacks)
    }
}

fn no_account() -> String {
    said(&librarian_messages_boot_service_account_unset(ID.0))
}

fn unset(member: &str) -> String {
    said(&librarian_messages_boot_secret_unset(member))
}

// What it refuses to start on.

#[tokio::test]
async fn the_document_is_named_by_a_flag_and_never_guessed() {
    let refusing = Refusing::new("flag");
    let unnamed = said(&service_environment_boot_refusals_refusals_unnamed(
        "librarian",
    ));
    for arguments in [
        &[][..],
        &["--config"],
        &["--config", "--verbose"],
        &["--config="],
    ] {
        assert_eq!(
            refusing.refused_with(arguments, &EVERYTHING).await,
            unnamed,
            "{arguments:?}"
        );
    }

    // Named as one argument it is read: what is refused is what is settled after it.
    std::fs::write(&refusing.path, refusing.document().to_string()).expect("it is written");
    let named = format!("--config={}", refusing.path());
    assert_eq!(refusing.refused_with(&[&named], &[]).await, no_account());
}

#[tokio::test]
async fn a_document_that_cannot_be_read_or_is_no_json_is_refused_by_its_path() {
    let refusing = Refusing::new("not-json");
    let missing = std::env::temp_dir().join("xynolog-librarian-boot-no-such-document.json");
    let reason = std::fs::read_to_string(&missing).expect_err("there is none");
    let missing = missing.to_str().expect("a path");
    assert_eq!(
        refusing
            .refused_with(&["--config", missing], &EVERYTHING)
            .await,
        said(&service_environment_boot_refusals_refusals_unreadable(
            "librarian",
            missing,
            &reason.to_string(),
            "LibrarianConfig",
        ))
    );

    let text = "{ not json";
    let reason = serde_json::from_str::<Value>(text).expect_err("it is none");
    std::fs::write(&refusing.path, text).expect("it is written");
    assert_eq!(
        refusing
            .refused_with(&["--config", refusing.path()], &EVERYTHING)
            .await,
        said(&service_environment_boot_refusals_refusals_not_json(
            refusing.path(),
            &reason.to_string()
        ))
    );
}

#[tokio::test]
async fn nothing_the_document_leaves_out_is_supplied_and_each_is_refused_by_name() {
    let refusing = Refusing::new("leaves-out");
    let whole = refusing.document();
    let members: Vec<&String> = whole
        .as_object()
        .expect("a document is an object")
        .keys()
        .collect();
    assert_eq!(members.len(), 15);
    for member in members {
        assert_eq!(
            refusing
                .refused(&without(whole.clone(), member), &EVERYTHING)
                .await,
            refusing.lacking(member)
        );
    }
}

/// A secret written where its variable's name belongs, and a port that is
/// text.
#[tokio::test]
async fn a_document_that_is_not_the_schemas_is_refused_for_its_first_fault_and_says_no_value() {
    let refusing = Refusing::new("faulty");
    let mut faulty = with(refusing.document(), "port", json!("24104"));
    faulty["graph"] = json!({"type": "neo4j", "uri": "bolt://127.0.0.1:1", "username": "neo4j", "password": "hunter2", "database": "neo4j"});
    assert_eq!(
        refusing.refused(&faulty, &EVERYTHING).await,
        refusing.lacking("graph.passwordEnv")
    );
}

#[tokio::test]
async fn a_store_held_in_the_librarians_own_memory_is_refused_before_its_environment_is_read() {
    let refusing = Refusing::new("memory");
    let memory = json!({"type": "memory"});
    let graph = with(refusing.document(), "graph", memory.clone());
    let vectors = with(refusing.document(), "vectors", memory.clone());
    let both = with(graph.clone(), "vectors", memory);
    let graph_in_memory = said(&librarian_messages_boot_graph_in_memory());
    assert_eq!(refusing.refused(&graph, &[]).await, graph_in_memory);
    assert_eq!(refusing.refused(&both, &[]).await, graph_in_memory);
    assert_eq!(
        refusing.refused(&vectors, &[]).await,
        said(&librarian_messages_boot_vectors_in_memory())
    );
}

/// A held job is called stalled after 900,000 milliseconds, and a gather can
/// wait 875 of them for the graph.
#[tokio::test]
async fn a_settle_bound_that_with_the_wait_for_the_graph_is_not_under_the_stall_is_refused() {
    let refusing = Refusing::new("settle");
    let bounded_by = |settle: u64| {
        with(
            refusing.document(),
            "gather",
            json!({"settleTimeoutMs": settle}),
        )
    };
    let too_long = said(&librarian_messages_boot_settle_too_long(
        "899125", "875", "900000",
    ));
    for settle in [899_125, 1_800_000, u64::from(u32::MAX)] {
        assert_eq!(
            refusing.refused(&bounded_by(settle), &[]).await,
            too_long,
            "{settle}"
        );
    }
    // One millisecond less is started on: what is refused is what is settled after it.
    assert_eq!(
        refusing.refused(&bounded_by(899_124), &[]).await,
        no_account()
    );

    let no_bound = refusing.faulty("gather.settleTimeoutMs", FrameRefusalReason::Malformed);
    assert_eq!(refusing.refused(&bounded_by(0), &[]).await, no_bound);
}

#[tokio::test]
async fn the_document_is_settled_before_the_account_and_the_account_before_each_secret_in_order() {
    let refusing = Refusing::new("in-order");
    let mut keyed = refusing.document();
    keyed["embedding"] = json!({"type": "voyage", "model": "voyage-3", "endpoint": "http://127.0.0.1:1/v1/embeddings", "apiKeyEnv": "VOYAGE_API_KEY"});
    keyed["matcher"]["apiKeyEnv"] = json!("MATCHER_KEY");
    keyed["gatherer"]["apiKeyEnv"] = json!("GATHERER_KEY");

    let lacks = without(keyed.clone(), "vectors");
    assert_eq!(
        refusing.refused(&lacks, &[]).await,
        refusing.lacking("vectors")
    );

    // Each variable in the order it is read, and what is said where it is the first that is not set.
    let in_order = [
        (ID, no_account()),
        (
            SECRET,
            said(&librarian_messages_boot_service_account_unset(SECRET.0)),
        ),
        (PASSWORD, unset("graph.passwordEnv")),
        (("VOYAGE_API_KEY", "v-key"), unset("embedding.apiKeyEnv")),
        (TOKEN, unset("vectors.tokenEnv")),
        (("MATCHER_KEY", "m-key"), unset("matcher.apiKeyEnv")),
        (("GATHERER_KEY", "g-key"), unset("gatherer.apiKeyEnv")),
    ];
    for at in 0..in_order.len() {
        let ((name, _), refusal) = &in_order[at];
        let mut environment: Vec<(&str, &str)> = in_order[..at]
            .iter()
            .map(|(variable, _)| *variable)
            .collect();
        assert_eq!(&refusing.refused(&keyed, &environment).await, refusal);
        // A variable that holds nothing is one that is not set.
        environment.push((name, ""));
        assert_eq!(&refusing.refused(&keyed, &environment).await, refusal);
    }
}

#[tokio::test]
async fn an_address_that_holds_its_graphs_password_is_refused_by_its_member_and_not_said() {
    let refusing = Refusing::new("password-in-the-address");
    let graph = neo4j("bolt://ada:hunter2@graphbox:7687");
    let refusal = refusing
        .refused(&with(refusing.document(), "graph", graph), &EVERYTHING)
        .await;
    assert!(
        refusal.starts_with("[fatal] graph.uri holds a user or a password"),
        "{refusal}"
    );
    for written in ["ada", "hunter2", "graphbox"] {
        assert!(!refusal.contains(written), "{written}: {refusal}");
    }
}

#[tokio::test]
async fn an_actor_whose_provider_takes_a_key_and_names_no_variable_for_one_is_refused_by_the_member()
 {
    let refusing = Refusing::new("keyless");
    for actor in ["matcher", "gatherer"] {
        let keyless = with(refusing.document(), actor, engine("anthropic"));
        assert_eq!(
            refusing.refused(&keyless, &EVERYTHING).await,
            said(&librarian_messages_boot_api_key_unnamed(
                actor,
                "anthropic",
                &worker_messages_factory_key_required("Anthropic")
            ))
        );
    }
}

#[tokio::test]
async fn an_actor_whose_model_the_catalogue_does_not_list_is_refused_by_the_catalogue_and_the_actor()
 {
    const KEY: (&str, &str) = ("GOOGLE_KEY", "played");
    let carried = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../packages/rust/inference/catalogue/model-catalogue.json");
    let read = std::fs::read(&carried).expect("the catalogue an image carries");
    let read: Value = serde_json::from_slice(&read).expect("the catalogue is JSON");
    let generated_at = read["generatedAt"].as_str().expect("when it was made");
    let carried = carried.to_str().expect("a path");
    let refusing = Refusing::new("unlisted");
    for actor in ["matcher", "gatherer"] {
        let unlisted = with(engine("google"), "apiKeyEnv", json!(KEY.0));
        let document = with(refusing.document(), actor, unlisted);
        let document = with(document, "modelCatalogue", json!(carried));
        assert_eq!(
            refusing
                .refused(&document, &[ID, SECRET, PASSWORD, TOKEN, KEY])
                .await,
            said(&librarian_messages_boot_catalogue_refused(
                carried,
                actor,
                &worker_messages_factory_catalogue_lacks_model(generated_at, "a-model", "google")
            ))
        );
    }
}

#[tokio::test]
async fn an_actor_whose_model_holds_no_reply_to_a_schema_is_refused_before_it_signs_in() {
    const KEY: (&str, &str) = ("GOOGLE_KEY", "played");
    let carried = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../packages/rust/inference/catalogue/model-catalogue.json");
    let read = std::fs::read(&carried).expect("the catalogue an image carries");
    let mut catalogue: Value = serde_json::from_slice(&read).expect("the catalogue is JSON");
    let models = &mut catalogue["providers"]["google"]["models"];
    models["a-model"] = with(
        models["gemini-2.5-flash"].clone(),
        "structured_output",
        json!(false),
    );
    let catalogue = process::written("librarian", "schemaless", &catalogue.to_string());
    let refusing = Refusing::new("unheld");
    for actor in ["matcher", "gatherer"] {
        let schemaless = with(engine("google"), "apiKeyEnv", json!(KEY.0));
        let document = with(refusing.document(), actor, schemaless);
        let document = with(document, "modelCatalogue", json!(catalogue));
        assert_eq!(
            refusing
                .refused(&document, &[ID, SECRET, PASSWORD, TOKEN, KEY])
                .await,
            said(&librarian_messages_boot_schema_unheld(
                actor,
                "a-model",
                &worker_messages_errors_catalogue_no_structured_outputs("a-model")
            ))
        );
    }
}

#[tokio::test]
async fn a_server_a_deployment_runs_that_no_client_is_made_of_is_refused_by_the_actor_and_its_name()
{
    let refusing = Refusing::new("unmade");
    for actor in ["matcher", "gatherer"] {
        for provider in ["vllm", "llamacpp"] {
            let unmade = with(refusing.document(), actor, engine(provider));
            assert_eq!(
                refusing.refused(&unmade, &EVERYTHING).await,
                said(&librarian_messages_boot_provider_unmade(
                    actor,
                    provider,
                    &worker_messages_factory_not_made(provider)
                ))
            );
        }
    }
}

// The order it starts in.

/// A Librarian started on `document` with everything else it is started
/// with. `name` is the test's.
fn started_on(name: &str, document: &Value) -> Command {
    let path = process::written("librarian", name, &document.to_string());
    librarian(&["--config", path.to_str().expect("a path")], &EVERYTHING)
}

/// `document`, signing in at `issuer`.
fn signing_in_at(issuer: &Silent, document: Value) -> Value {
    let realm = format!("http://127.0.0.1:{}/realms/xynolog", issuer.port());
    with(document, "identity", json!({"issuer": realm}))
}

/// Tell a Librarian to stop, and have it exit with status 0, having refused
/// nothing. What it logged is given.
async fn stops(running: Child) -> String {
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;
    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    String::from_utf8(ended.stdout).expect("UTF-8")
}

/// The message of each line of a log written as JSON, in order.
fn messages(log: &str) -> Vec<String> {
    let message = |line: &str| {
        let line: Value = serde_json::from_str(line).expect("a line of JSON");
        line["message"].as_str().expect("a message").to_owned()
    };
    log.lines().map(message).collect()
}

#[tokio::test]
async fn it_signs_in_before_it_dials_anything_else_and_is_told_to_stop_meanwhile() {
    let (issuer, elsewhere) = (Silent::new(), Silent::new());
    let document = signing_in_at(&issuer, document(elsewhere.port()));
    let running = started_on("signs-in", &document)
        .spawn()
        .expect("it is started");

    let _unanswered = issuer.once_dialled().await;
    stops(running).await;
    assert!(elsewhere.dialled().is_none());
}

#[tokio::test]
async fn a_graph_database_that_takes_no_password_is_asked_for_none() {
    let (issuer, elsewhere) = (Silent::new(), Silent::new());
    let janusgraph = json!({"type": "janusgraph", "host": "127.0.0.1", "port": elsewhere.port()});
    let document = with(document(elsewhere.port()), "graph", janusgraph);
    let path = process::written(
        "librarian",
        "janusgraph",
        &signing_in_at(&issuer, document).to_string(),
    );
    let _running = librarian(
        &["--config", path.to_str().expect("a path")],
        &[ID, SECRET, TOKEN],
    )
    .spawn()
    .expect("it is started");

    // Nothing is refused before it signs in.
    issuer.once_dialled().await;
}

const REFUSING_GRAPH: Store = Store::refusing("graph database");
const REFUSING_INDEX: Store = Store::refusing("vector index");

/// A graph database that holds nothing, and answers the Query API's empty
/// answer to whatever it is asked.
const EMPTY_GRAPH: Store = Store {
    named: "graph database",
    status: 202,
    media: "application/json",
    body: r#"{"data":{"fields":[],"values":[]}}"#,
};

/// A vector index that holds no collection.
const EMPTY_INDEX: Store = Store {
    named: "vector index",
    status: 200,
    media: "application/json",
    body: r#"{"result":{"collections":[]}}"#,
};

/// What a Librarian is started against.
struct World {
    stood_in: StoodIn,
    index: u16,
}

impl World {
    async fn new(knowledge_base: KnowledgeBase, graph: Store, index: Store) -> World {
        let mut stood_in = StoodIn::new("librarian", knowledge_base, graph).await;
        let index = stood_in.beside(index).await;
        World { stood_in, index }
    }

    /// The document of a Librarian that reaches everything here, its health
    /// at `port`.
    fn document(&self, port: u16) -> Value {
        let mut document = document(self.stood_in.archivist_port());
        document["gatewayUrl"] = json!(self.stood_in.gateway());
        document["identity"] = json!({"issuer": self.stood_in.issuer()});
        let graph = format!("http://127.0.0.1:{}", self.stood_in.store_port());
        document["graph"] = neo4j(&graph);
        document["vectors"] = qdrant(self.index);
        document["port"] = json!(port);
        document
    }

    /// A Librarian started here that does not get as far as its health, as
    /// it ended.
    async fn ended(&self, name: &str) -> Output {
        self.stood_in
            .ended(started_on(name, &self.document(24104)))
            .await
    }
}

/// What a Librarian did that signed in, and asked the knowledge base which
/// it is on a stream of its own, and then did `after`. The stream names the
/// channels `confirming_channels` does, which
/// `packages/rust/service/tests/knowledge_base.rs` holds to be the answer's
/// replies.
fn having_asked(after: &[&str]) -> Vec<String> {
    let asked_on = format!("opened {}", confirming_channels().join(" "));
    [
        "signed in",
        &asked_on,
        "asked browse:kb-requested",
        "closed",
    ]
    .iter()
    .chain(after)
    .map(|did| (*did).to_owned())
    .collect()
}

/// What a Librarian that ended refusing said after `begins`: one line.
fn said_after(begins: &str, ended: Output) -> String {
    assert_eq!(ended.status.code(), Some(1));
    let stderr = String::from_utf8(ended.stderr).expect("UTF-8");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
    stderr
        .strip_prefix(said(begins).trim_end_matches('\n'))
        .unwrap_or_else(|| panic!("{stderr}"))
        .to_owned()
}

#[tokio::test]
async fn it_asks_the_knowledge_base_which_it_is_and_closes_that_stream_before_it_reaches_its_graph()
{
    let itself = KnowledgeBase::as_domain(NAMED);
    let world = World::new(itself, REFUSING_GRAPH, EMPTY_INDEX).await;

    let ended = world.ended("graph-refuses").await;

    // A graph that refuses ends the start, with the index not reached.
    let why = said_after("cannot connect to the graph database: ", ended);
    assert!(why.contains("503"), "{why}");
    assert_eq!(
        world.stood_in.done().await,
        having_asked(&["reached the graph database"])
    );
}

#[tokio::test]
async fn it_reaches_its_index_after_its_graph_and_one_that_refuses_ends_the_start() {
    let itself = KnowledgeBase::as_domain(NAMED);
    let world = World::new(itself, EMPTY_GRAPH, REFUSING_INDEX).await;

    let ended = world.ended("index-refuses").await;

    let why = said_after("cannot connect to the vector index: ", ended);
    assert!(why.contains("503"), "{why}");
    assert_eq!(
        world.stood_in.done().await,
        having_asked(&["reached the graph database", "reached the vector index"])
    );
}

#[tokio::test]
async fn where_the_knowledge_base_says_it_is_another_it_refuses_naming_both_and_reaches_no_store() {
    let other = KnowledgeBase::as_domain("example.github.io:other-kb");
    let world = World::new(other, REFUSING_GRAPH, REFUSING_INDEX).await;

    let ended = world.ended("another").await;

    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(ended.stderr).expect("UTF-8"),
        said(
            "The knowledge base at the gateway is did:web:example.github.io:other-kb, and the document names did:web:example.github.io:example-kb"
        )
    );
    assert_eq!(world.stood_in.done().await, having_asked(&[]));
}

#[tokio::test]
async fn told_to_stop_while_it_asks_it_exits_0_having_reached_no_store() {
    // Where nothing is there to answer, and where what is there does not.
    for (name, knowledge_base) in [
        ("away", KnowledgeBase::away(NAMED)),
        ("silent", KnowledgeBase::silent(NAMED)),
    ] {
        let world = World::new(knowledge_base, REFUSING_GRAPH, REFUSING_INDEX).await;
        let ended = world.ended(name).await;
        assert_eq!(ended.status.code(), Some(0), "{name}");
        assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
        assert_eq!(world.stood_in.done().await, having_asked(&[]), "{name}");
    }
}

#[tokio::test]
async fn told_to_stop_while_it_connects_to_either_store_it_exits_0() {
    for member in ["graph", "vectors"] {
        let itself = KnowledgeBase::as_domain(NAMED);
        let world = World::new(itself, EMPTY_GRAPH, EMPTY_INDEX).await;
        let silent = Silent::new();
        let store = match member {
            "graph" => neo4j(&format!("bolt://127.0.0.1:{}", silent.port())),
            _ => qdrant(silent.port()),
        };
        let document = with(world.document(24104), member, store);
        let name = format!("connects-{member}");
        let running = world.stood_in.start(started_on(&name, &document));

        let _unanswered = silent.once_dialled().await;
        stops(running).await;
    }
}

/// A port nothing holds.
fn free_port() -> u16 {
    let free = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port is taken");
    free.local_addr().expect("the port taken").port()
}

/// What a Librarian answers at `port` for its health, once it answers.
async fn health_once_it_answers(port: u16) -> LibrarianHealth {
    // The client takes the process's provider, though nothing here is asked over TLS.
    let _ = rustls::crypto::ring::default_provider().install_default();
    tokio::time::timeout(GETS_THERE_WITHIN, async {
        loop {
            if let Ok(answer) = reqwest::get(format!("http://127.0.0.1:{port}/health")).await {
                assert_eq!(answer.status(), 200);
                let answered = answer.bytes().await.expect("a body");
                return read_as(serde_json::from_slice(&answered).expect("a body of JSON"))
                    .unwrap_or_else(|fault| panic!("no health reply: {fault}"));
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("it answers within the time given")
}

#[tokio::test]
async fn it_takes_requests_then_answers_for_its_health_and_told_to_stop_closes_its_stream_and_exits_0()
 {
    let itself = KnowledgeBase::as_domain(NAMED);
    let world = World::new(itself, EMPTY_GRAPH, EMPTY_INDEX).await;
    let port = free_port();
    let informed = with(world.document(port), "logLevel", json!("info"));
    let logged = with(informed, "logFormat", json!("json"));
    let running = world.stood_in.start(started_on("serves", &logged));

    assert_eq!(
        health_once_it_answers(port).await,
        LibrarianHealth::new(
            kb_did(NAMED).expect("the domain of a knowledge base"),
            vec![
                LibrarianHealthActorsItem::Matcher,
                LibrarianHealthActorsItem::Gatherer
            ],
            ConnectionState::Open,
            LastAsked::default().stores(),
            LastAsked::default().models(),
        )
    );

    // Until its stream is open no request reaches it, so its health answers after.
    let log = stops(running).await;
    let said = messages(&log);
    let at = |message: &str| said.iter().position(|said| said == message);
    let (taking, healthy) = (at("Taking requests"), at("Health endpoint ready"));
    assert!(taking.is_some() && taking < healthy, "{log}");
    assert_eq!(
        world.stood_in.done().await,
        having_asked(&[
            "reached the graph database",
            "reached the vector index",
            &format!("opened {}", channels().join(" ")),
            "closed"
        ])
    );
}

#[tokio::test]
async fn told_to_stop_before_its_stream_is_open_it_exits_0() {
    let itself = KnowledgeBase::as_domain(NAMED);
    let world = World::new(itself, EMPTY_GRAPH, EMPTY_INDEX).await;
    world.stood_in.hold_the_stream_naming(GatherRequested::NAME);
    let running = world
        .stood_in
        .start(started_on("not-open", &world.document(free_port())));

    world.stood_in.held_stream_asked_for().await;
    stops(running).await;
}

#[tokio::test]
async fn a_health_port_that_cannot_be_taken_ends_it() {
    let itself = KnowledgeBase::as_domain(NAMED);
    let world = World::new(itself, EMPTY_GRAPH, EMPTY_INDEX).await;
    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port is taken");
    let port = held.local_addr().expect("the port taken").port();
    let why = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).expect_err("it is held");

    let ended = world
        .stood_in
        .ended(started_on("no-port", &world.document(port)))
        .await;

    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(ended.stderr).expect("UTF-8"),
        said(&worker_messages_boot_cannot_listen(
            &port.to_string(),
            &why.to_string()
        ))
    );
}
