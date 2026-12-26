//! The Weaver as a process: what it is started with, the order it refuses
//! in, and what it says when it does not start. Each refusal is the
//! boot-refusal table's `line`, on stderr, with nothing on stdout, status 1,
//! and nothing dialled. Then the order it starts in, against an issuer, a
//! gateway and a graph database stood in for
//! (`xynolog_service::testing::stand_in`), and its being told to stop at each
//! point of it: it signs in, asks the knowledge base which it is on a stream
//! of its own, closes that stream before it reaches its graph database,
//! follows the record, and answers for its health.
//!
//! What it does as it follows is `xynolog-weaver-follow`'s, held by that
//! crate's tests. The graph stood in for holds nothing and answers the Query
//! API's empty answer to whatever it is asked.

use serde_json::{Value, json};
use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::PathBuf;
use std::process::Output;
use std::time::Duration;
use tokio::process::{Child, Command};
use xynolog::identity::kb_did;
use xynolog::read_as;
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_no_service_account,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unreadable,
    service_environment_boot_refusals_refusals_unset, worker_messages_boot_cannot_listen,
};
use xynolog::types::{
    Fault, FollowerFollowing, FollowerFollowingSweep, FrameRefusalReason, WeaverHealth,
    WeaverHealthReconcile, WeaverHealthReconcilePhase, WeaverHealthReconcileSummary,
};
use xynolog_service::knowledge_base::confirming_channels;
use xynolog_service::testing::process::{
    self, exited, held_port, said, service, tell_to_stop, while_it_runs,
};
use xynolog_service::testing::stand_in::{KnowledgeBase, StoodIn, Store};
use xynolog_weaver_follow::weaver::channels;

const ACCOUNT: [(&str, &str); 2] = [
    ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-weaver"),
    ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
];
const PASSWORD: (&str, &str) = ("NEO4J_PASSWORD", "n30");
const EVERYTHING: [(&str, &str); 3] = [ACCOUNT[0], ACCOUNT[1], PASSWORD];

/// The domain of the knowledge base the document names.
const NAMED: &str = "example.github.io:example-kb";

/// How long a Weaver that is getting somewhere is waited for.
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

/// A document whose every address is at `port` of this machine.
fn document(port: u16) -> Value {
    json!({
        "kb": {"name": "example-kb", "domain": NAMED},
        "gatewayUrl": format!("http://127.0.0.1:{port}"),
        "identity": {"issuer": format!("http://127.0.0.1:{port}/realms/xynolog")},
        "graph": neo4j(&format!("bolt://127.0.0.1:{port}")),
        "archivist": {"host": "127.0.0.1", "port": port},
        "cursorsPath": "/tmp/xynolog/weaver-cursors.json",
        "port": 24102,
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

fn written(name: &str, document: &Value) -> PathBuf {
    process::written("weaver", name, &document.to_string())
}

/// A Weaver to be started with `arguments`, and nothing in its environment
/// but `environment`.
fn weaver(arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    service(env!("CARGO_BIN_EXE_xynolog-weaver"), arguments, environment)
}

/// What a Weaver said, refusing to start on a document whose every address
/// is `nowhere`'s: it dialled none of them.
async fn refused(nowhere: &Silent, arguments: &[&str], environment: &[(&str, &str)]) -> String {
    let said = process::refused(weaver(arguments, environment)).await;
    assert!(nowhere.dialled().is_none(), "{arguments:?} {environment:?}");
    said
}

/// What is said of the document at `path` whose first fault is that it
/// lacks `member`.
fn lacking(path: &str, member: &str) -> String {
    let fault = Fault {
        member: member.to_owned(),
        reason: FrameRefusalReason::Lacks,
    };
    said(&service_environment_boot_refusals_refusals_invalid(
        path,
        "weaver",
        "WeaverConfig",
        &fault.to_string(),
    ))
}

fn no_account(missing: &str) -> String {
    said(&service_environment_boot_refusals_refusals_no_service_account(missing, "weaver"))
}

#[tokio::test]
async fn the_document_is_named_by_a_flag_and_never_guessed() {
    let nowhere = Silent::new();
    let unnamed = said(&service_environment_boot_refusals_refusals_unnamed(
        "weaver",
    ));
    for arguments in [
        &[][..],
        &["--config"],
        &["--config", "--verbose"],
        &["--config="],
    ] {
        assert_eq!(
            refused(&nowhere, arguments, &EVERYTHING).await,
            unnamed,
            "{arguments:?}"
        );
    }

    // Named as one argument it is read: what is refused is what is settled after it.
    let path = written("one-argument", &document(nowhere.port()));
    let named = format!("--config={}", path.display());
    assert_eq!(
        refused(&nowhere, &[&named], &[]).await,
        no_account("XYNOLOG_OIDC_CLIENT_ID and XYNOLOG_OIDC_CLIENT_SECRET")
    );
}

#[tokio::test]
async fn a_document_that_cannot_be_read_or_is_no_json_is_refused_by_its_path() {
    let nowhere = Silent::new();
    let missing = std::env::temp_dir().join("xynolog-weaver-boot-no-such-document.json");
    let reason = std::fs::read_to_string(&missing).expect_err("there is none");
    let missing = missing.to_str().expect("a path");
    assert_eq!(
        refused(&nowhere, &["--config", missing], &EVERYTHING).await,
        said(&service_environment_boot_refusals_refusals_unreadable(
            "weaver",
            missing,
            &reason.to_string(),
            "WeaverConfig",
        ))
    );

    let text = "{ not json";
    let reason = serde_json::from_str::<Value>(text).expect_err("it is none");
    let path = process::written("weaver", "not-json", text);
    let path = path.to_str().expect("a path");
    assert_eq!(
        refused(&nowhere, &["--config", path], &EVERYTHING).await,
        said(&service_environment_boot_refusals_refusals_not_json(
            path,
            &reason.to_string()
        ))
    );
}

#[tokio::test]
async fn a_document_that_is_not_the_schemas_is_refused_naming_its_first_fault_and_no_value() {
    let nowhere = Silent::new();
    // A password written where its variable's name belongs, a port that is text, and a member the schema does not
    // declare: the first fault is the member the schema requires and the document lacks.
    let mut faulty = without(document(nowhere.port()), "cursorsPath");
    faulty["port"] = json!("24102");
    faulty["extra"] = json!(1);
    faulty["graph"] = json!({"type": "neo4j", "uri": "bolt://127.0.0.1:1", "username": "neo4j", "password": "hunter2", "database": "neo4j"});
    let path = written("faulty", &faulty);
    let path = path.to_str().expect("a path");
    assert_eq!(
        refused(&nowhere, &["--config", path], &EVERYTHING).await,
        lacking(path, "cursorsPath")
    );
}

#[tokio::test]
async fn a_kind_of_graph_database_the_schema_does_not_name_is_refused_without_saying_what_was_written()
 {
    let nowhere = Silent::new();
    let unknown = with(
        document(nowhere.port()),
        "graph",
        json!({"type": "hunter2"}),
    );
    let path = written("unknown-graph", &unknown);
    let path = path.to_str().expect("a path");
    // No kind's tag is the one it states, so it is read as the first kind, which has members it lacks.
    assert_eq!(
        refused(&nowhere, &["--config", path], &EVERYTHING).await,
        lacking(path, "graph.uri")
    );
}

#[tokio::test]
async fn an_address_that_holds_its_graphs_password_is_refused_by_its_member_and_not_said() {
    let nowhere = Silent::new();
    let graph = neo4j("bolt://ada:hunter2@graphbox:7687");
    let path = written(
        "password-in-the-address",
        &with(document(nowhere.port()), "graph", graph),
    );
    let arguments = ["--config", path.to_str().expect("a path")];
    let refusal = refused(&nowhere, &arguments, &EVERYTHING).await;
    assert!(
        refusal.starts_with("[fatal] graph.uri holds a user or a password"),
        "{refusal}"
    );
    for written in ["ada", "hunter2", "graphbox"] {
        assert!(!refusal.contains(written), "{written}: {refusal}");
    }
}

#[tokio::test]
async fn a_graph_held_in_the_weavers_own_memory_is_refused_before_its_environment_is_read() {
    let nowhere = Silent::new();
    let path = written(
        "memory",
        &with(document(nowhere.port()), "graph", json!({"type": "memory"})),
    );
    let arguments = ["--config", path.to_str().expect("a path")];
    let in_memory = said(
        "graph.type is memory: a graph held in the weaver's own memory could not be shared with a reader of the graph",
    );
    assert_eq!(refused(&nowhere, &arguments, &EVERYTHING).await, in_memory);
    assert_eq!(refused(&nowhere, &arguments, &[]).await, in_memory);
}

#[tokio::test]
async fn the_document_is_settled_before_the_account_and_the_account_before_the_password() {
    let nowhere = Silent::new();
    let lacks = written("without-graph", &without(document(nowhere.port()), "graph"));
    let lacks = lacks.to_str().expect("a path");
    assert_eq!(
        refused(&nowhere, &["--config", lacks], &[]).await,
        lacking(lacks, "graph")
    );

    let [id, secret] = ACCOUNT;
    let unset = |name: &str| {
        said(&service_environment_boot_refusals_refusals_unset(
            "/graph/passwordEnv",
            name,
        ))
    };
    let whole = written("whole", &document(nowhere.port()));
    let arguments = ["--config", whole.to_str().expect("a path")];
    let in_order: [(Vec<(&str, &str)>, String); 5] = [
        (
            vec![],
            no_account("XYNOLOG_OIDC_CLIENT_ID and XYNOLOG_OIDC_CLIENT_SECRET"),
        ),
        (
            vec![id, ("XYNOLOG_OIDC_CLIENT_SECRET", ""), PASSWORD],
            no_account("XYNOLOG_OIDC_CLIENT_SECRET"),
        ),
        (vec![secret], no_account("XYNOLOG_OIDC_CLIENT_ID")),
        (vec![id, secret], unset("NEO4J_PASSWORD")),
        (
            vec![id, secret, ("NEO4J_PASSWORD", "")],
            unset("NEO4J_PASSWORD"),
        ),
    ];
    for (environment, refusal) in in_order {
        assert_eq!(
            refused(&nowhere, &arguments, &environment).await,
            refusal,
            "{environment:?}"
        );
    }

    let mut renamed = document(nowhere.port());
    renamed["graph"]["passwordEnv"] = json!("SOMEBODY_ELSES");
    let renamed = written("renamed", &renamed);
    assert_eq!(
        refused(
            &nowhere,
            &["--config", renamed.to_str().expect("a path")],
            &EVERYTHING
        )
        .await,
        unset("SOMEBODY_ELSES")
    );
}

/// The document of a Weaver that signs in at `issuer` and reaches everything
/// else at `elsewhere`.
fn signing_in_at(issuer: &Silent, elsewhere: &Silent) -> Value {
    with(
        document(elsewhere.port()),
        "identity",
        json!({"issuer": format!("http://127.0.0.1:{}/realms/xynolog", issuer.port())}),
    )
}

#[tokio::test]
async fn started_with_everything_it_signs_in_before_it_dials_anything_else_and_is_told_to_stop_meanwhile()
 {
    let (issuer, elsewhere) = (Silent::new(), Silent::new());
    let path = written("signs-in", &signing_in_at(&issuer, &elsewhere));
    let running = weaver(&["--config", path.to_str().expect("a path")], &EVERYTHING)
        .spawn()
        .expect("it is started");

    let _unanswered = issuer.once_dialled().await;
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;

    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    assert!(elsewhere.dialled().is_none());
}

#[tokio::test]
async fn a_graph_database_that_takes_no_password_is_asked_for_none() {
    let (issuer, elsewhere) = (Silent::new(), Silent::new());
    let path = written(
        "janusgraph",
        &with(
            signing_in_at(&issuer, &elsewhere),
            "graph",
            json!({"type": "janusgraph", "host": "127.0.0.1", "port": elsewhere.port()}),
        ),
    );
    let _running = weaver(&["--config", path.to_str().expect("a path")], &ACCOUNT)
        .spawn()
        .expect("it is started");

    // Nothing is refused before it signs in.
    issuer.once_dialled().await;
    assert!(elsewhere.dialled().is_none());
}

/// The document of a Weaver whose issuer, gateway and Archivist are
/// `stood_in`'s, and whose graph is `graph`.
fn at(stood_in: &StoodIn, graph: Value) -> Value {
    let mut document = with(document(stood_in.archivist_port()), "graph", graph);
    document["gatewayUrl"] = json!(stood_in.gateway());
    document["identity"] = json!({"issuer": stood_in.issuer()});
    document
}

/// The graph database `stood_in` stands in for, at its Query API.
fn its_graph(stood_in: &StoodIn) -> Value {
    neo4j(&format!("http://127.0.0.1:{}", stood_in.store_port()))
}

/// The document of a Weaver that gets as far as following the record at
/// `stood_in`: its health at `port`, and its cursors in a file of its own,
/// named for the test, that is not there yet.
fn following_at(name: &str, stood_in: &StoodIn, port: u16) -> Value {
    let cursors = std::env::temp_dir().join(format!(
        "xynolog-weaver-boot-{}-{name}-cursors.json",
        std::process::id()
    ));
    let mut document = with(at(stood_in, its_graph(stood_in)), "port", json!(port));
    document["cursorsPath"] = json!(cursors);
    document
}

/// A Weaver to be started on `document` with everything else it is started
/// with.
fn started_on(name: &str, document: &Value) -> Command {
    let path = written(name, document);
    weaver(&["--config", path.to_str().expect("a path")], &EVERYTHING)
}

/// A Weaver started at `stood_in`, as it ended.
async fn started_at(name: &str, stood_in: &StoodIn) -> Output {
    stood_in
        .ended(started_on(name, &at(stood_in, its_graph(stood_in))))
        .await
}

/// What a Weaver is started against, whose graph database refuses whoever
/// reaches it.
async fn stood_in(knowledge_base: KnowledgeBase) -> StoodIn {
    StoodIn::new("weaver", knowledge_base, Store::refusing("graph database")).await
}

/// What a Weaver is started against, whose graph database holds nothing and
/// answers so.
async fn stood_in_with_an_empty_graph() -> StoodIn {
    StoodIn::new(
        "weaver",
        KnowledgeBase::as_domain(NAMED),
        Store {
            named: "graph database",
            status: 202,
            media: "application/json",
            body: r#"{"data":{"fields":[],"values":[]}}"#,
        },
    )
    .await
}

/// The stream the Weaver asks its knowledge base on, opened: the channels
/// `confirming_channels` names, which
/// `packages/rust/service/tests/knowledge_base.rs` holds to be the answer's
/// replies and not `weave:rebuild`, which it cannot answer yet.
fn asked_on() -> String {
    format!("opened {}", confirming_channels().join(" "))
}

#[tokio::test]
async fn it_asks_the_knowledge_base_which_it_is_on_a_stream_of_its_own_and_closes_it_before_it_reaches_its_graph()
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
            "reached the graph database"
        ]
    );
    // A graph that refuses ends the start, and is what it says ended it.
    let stderr = String::from_utf8(ended.stderr).expect("UTF-8");
    let refusal = stderr
        .strip_prefix(said("cannot connect to the graph database: ").trim_end_matches('\n'))
        .unwrap_or_else(|| panic!("{stderr}"));
    assert!(refusal.contains("503"), "{stderr}");
    assert_eq!(stderr.lines().count(), 1, "{stderr}");
}

#[tokio::test]
async fn where_the_knowledge_base_says_it_is_another_it_refuses_naming_both_and_reaches_no_graph() {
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

/// What a Weaver told to stop while `knowledge_base` had not said which it
/// is did, having exited with status 0 and refused nothing.
async fn stopped_asking(name: &str, knowledge_base: KnowledgeBase) -> Vec<String> {
    let stood_in = stood_in(knowledge_base).await;
    let ended = started_at(name, &stood_in).await;
    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    stood_in.done().await
}

#[tokio::test]
async fn told_to_stop_while_it_asks_it_exits_0_having_reached_no_graph() {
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

#[tokio::test]
async fn told_to_stop_while_it_connects_to_its_graph_it_exits_0() {
    let stood_in = stood_in(KnowledgeBase::as_domain(NAMED)).await;
    let graph = Silent::new();
    let uri = format!("bolt://127.0.0.1:{}", graph.port());
    let running = stood_in.start(started_on("connects", &at(&stood_in, neo4j(&uri))));

    let _unanswered = graph.once_dialled().await;
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;

    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
}

/// What the Weaver `running` answers at `port` for its health, once its
/// reconcile has ended.
async fn health_once_reconciled(running: &mut Child, port: u16) -> WeaverHealth {
    // The client takes the process's provider, though nothing here is asked over TLS.
    let _ = rustls::crypto::ring::default_provider().install_default();
    while_it_runs(running, GETS_THERE_WITHIN, async {
        loop {
            // Nothing answers there until it follows the record.
            if let Ok(answer) = reqwest::get(format!("http://127.0.0.1:{port}/health")).await {
                assert_eq!(answer.status(), 200);
                let answered = answer.bytes().await.expect("a body");
                let health: WeaverHealth =
                    read_as(serde_json::from_slice(&answered).expect("a body of JSON"))
                        .unwrap_or_else(|fault| panic!("no health reply: {fault}"));
                if matches!(
                    health.reconcile.phase,
                    WeaverHealthReconcilePhase::Done | WeaverHealthReconcilePhase::Failed
                ) {
                    return health;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
}

#[tokio::test]
async fn it_follows_the_record_answers_for_its_health_and_told_to_stop_closes_its_stream_and_exits_0()
 {
    let stood_in = stood_in_with_an_empty_graph().await;
    let port = held_port();
    // At `info` its log says how far it got, where it does not answer.
    let followed = following_at("serves", &stood_in, port);
    let document = with(followed, "logLevel", json!("info"));
    let mut running = stood_in.start(started_on("serves", &document));

    let health = health_once_reconciled(&mut running, port).await;
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;

    assert_eq!(
        health,
        WeaverHealth::new(
            kb_did(NAMED).expect("the domain of a knowledge base"),
            FollowerFollowing {
                sweep: FollowerFollowingSweep::Done,
                stopped: 0,
                refused: 0,
                stream_drops: 0,
            },
            WeaverHealthReconcile {
                phase: WeaverHealthReconcilePhase::Done,
                summary: Some(WeaverHealthReconcileSummary {
                    resources_checked: 0,
                    conversations_checked: 0,
                    divergent: 0,
                    healed: 0,
                    heal_failures: 0,
                    orphaned: 0,
                }),
                error: None,
            },
        )
    );
    assert_eq!(ended.status.code(), Some(0));
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
    assert_eq!(
        stood_in.done().await,
        [
            "signed in",
            asked_on().as_str(),
            "asked browse:kb-requested",
            "closed",
            "reached the graph database",
            format!("opened {}", channels().join(" ")).as_str(),
            "asked browse:resources-requested",
            "asked browse:conversations-requested",
            "closed"
        ]
    );
}

#[tokio::test]
async fn a_health_port_that_cannot_be_taken_ends_it() {
    let stood_in = stood_in_with_an_empty_graph().await;
    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port is taken");
    let port = held.local_addr().expect("the port taken").port();
    let why = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).expect_err("it is held");
    let document = following_at("no-port", &stood_in, port);

    let ended = stood_in.ended(started_on("no-port", &document)).await;

    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(ended.stderr).expect("UTF-8"),
        said(&worker_messages_boot_cannot_listen(
            &port.to_string(),
            &why.to_string()
        ))
    );
}
