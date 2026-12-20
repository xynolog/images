//! The Worker as a process: what it is started with, the order it refuses in,
//! and what it says when it does not start. Each refusal is one line, the
//! boot-refusal table's `line`, on stderr, with nothing on stdout, status 1,
//! and nothing dialled. Then what it does at the knowledge bases its document
//! names, each an issuer and a gateway stood in for
//! (`xynolog_service::testing::stand_in`): the order it starts in at one, its
//! health over several, and how it ends.
//!
//! What its parts do around a job is held by the tests beside them
//! (`src/tests`), and a job's work by `xynolog-worker-jobs`'.

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command as Program, Output};
use std::sync::LazyLock;
use std::time::Duration;

use serde_json::{Map, Value, json};
use tokio::process::{Child, Command};
use xynolog::service_tables::service_telemetry_messages;
use xynolog::service_texts::{
    service_environment_boot_refusals_refusals_invalid,
    service_environment_boot_refusals_refusals_not_json,
    service_environment_boot_refusals_refusals_unnamed,
    service_environment_boot_refusals_refusals_unreadable,
    service_telemetry_log_lines_logger_simple, worker_messages_boot_api_key_unset,
    worker_messages_boot_cannot_listen, worker_messages_boot_catalogue_refused,
    worker_messages_boot_domain_twice, worker_messages_boot_key_not_rsa,
    worker_messages_boot_key_unreadable, worker_messages_boot_key_unset,
    worker_messages_boot_none_admits, worker_messages_factory_catalogue_lacks_model,
};
use xynolog::types::{CommandErrorCode, Fault, FrameRefusalReason};
use xynolog_service::knowledge_base::confirming_channels;
use xynolog_service::testing::process::{self, exited, said, service, tell_to_stop};
use xynolog_service::testing::stand_in::{KnowledgeBase, StoodIn, Store};

const KEY: &str = "XYNOLOG_OIDC_CLIENT_KEY";

/// The key the Worker here signs in with, made for this run of the tests.
static PEM: LazyLock<String> = LazyLock::new(|| made(&["RSA", "-pkeyopt", "rsa_keygen_bits:2048"]));

/// How long a Worker that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// A private key of `algorithm`.
fn made(algorithm: &[&str]) -> String {
    let made = Program::new("openssl")
        .args(["genpkey", "-quiet", "-algorithm"])
        .args(algorithm)
        .output()
        .expect("openssl runs");
    assert!(made.status.success(), "{made:?}");
    String::from_utf8(made.stdout).expect("a PEM is ASCII")
}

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

/// An engine that takes no key, for highlighting.
fn gemma() -> Value {
    json!({
        "engine": { "provider": "ollama", "model": "gemma2:27b" },
        "jobs": [{ "jobType": "mark", "params": { "motivation": "highlighting" } }],
        "baseUrl": "http://127.0.0.1:1",
    })
}

/// An engine whose key `variable` holds.
fn claude(variable: &str) -> Value {
    json!({
        "engine": { "provider": "anthropic", "model": "claude-test" },
        "jobs": [{ "jobType": "yield" }],
        "baseUrl": "http://127.0.0.1:1",
        "apiKeyEnv": variable,
    })
}

/// An entry of the document: the knowledge base of `domain`, whose gateway
/// and issuer are at these addresses.
fn entry(domain: &str, gateway: &str, issuer: &str, engines: &[Value]) -> Value {
    json!({
        "domain": domain,
        "gatewayUrl": gateway,
        "identity": { "issuer": issuer, "clientId": "xynolog-worker" },
        "engines": engines,
    })
}

fn document(knowledge_bases: &[Value], port: u16) -> Value {
    json!({
        "knowledgeBases": knowledge_bases,
        "modelCatalogue": "/there/is/no/catalogue.json",
        "port": port,
        "logLevel": "info",
        "logFormat": "json",
    })
}

/// A Worker to be started with `arguments`, and nothing in its environment
/// but `environment`.
fn worker(arguments: &[&str], environment: &[(&str, &str)]) -> Command {
    service(env!("CARGO_BIN_EXE_xynolog-worker"), arguments, environment)
}

// What it refuses to start on.

/// Where a document is written that a Worker is started on, whose every
/// address is `nowhere`'s: a Worker that refuses to start dials none.
struct Refusing {
    nowhere: Silent,
    path: PathBuf,
}

impl Refusing {
    /// `name` is the test's, which no other uses.
    fn new(name: &str) -> Refusing {
        Refusing {
            nowhere: Silent::new(),
            path: process::written("worker", name, ""),
        }
    }

    /// A document of two knowledge bases: the first with an engine that
    /// takes no key and one whose key `FIRST_KEY` holds, the second with one
    /// whose key `SECOND_KEY` holds.
    fn document(&self) -> Value {
        let nowhere = format!("http://127.0.0.1:{}", self.nowhere.port());
        document(
            &[
                entry(
                    "first.example",
                    &nowhere,
                    &nowhere,
                    &[gemma(), claude("FIRST_KEY")],
                ),
                entry(
                    "second.example",
                    &nowhere,
                    &nowhere,
                    &[claude("SECOND_KEY")],
                ),
            ],
            24100,
        )
    }

    fn path(&self) -> &str {
        self.path.to_str().expect("a path")
    }

    /// What a Worker started with `arguments` said, refusing to start.
    async fn refused_with(&self, arguments: &[&str], environment: &[(&str, &str)]) -> String {
        let said = process::refused(worker(arguments, environment)).await;
        assert!(self.nowhere.dialled().is_none(), "{arguments:?}");
        said
    }

    /// What a Worker started on `document` said, refusing to start.
    async fn refused(&self, document: &Value, environment: &[(&str, &str)]) -> String {
        std::fs::write(&self.path, document.to_string()).expect("the document is written");
        self.refused_with(&["--config", self.path()], environment)
            .await
    }

    /// What is said of a document that lacks `member`.
    fn lacking(&self, member: &str) -> String {
        let fault = Fault {
            member: member.to_owned(),
            reason: FrameRefusalReason::Lacks,
        };
        said(&service_environment_boot_refusals_refusals_invalid(
            self.path(),
            "worker",
            "WorkerConfig",
            &fault.to_string(),
        ))
    }
}

#[tokio::test]
async fn the_document_is_named_by_a_flag_and_never_guessed() {
    let refusing = Refusing::new("flag");
    let unnamed = said(&service_environment_boot_refusals_refusals_unnamed(
        "worker",
    ));
    for arguments in [
        &[][..],
        &["--config"],
        &["--config", "--verbose"],
        &["--config="],
    ] {
        let refusal = refusing.refused_with(arguments, &[(KEY, &PEM)]).await;
        assert_eq!(refusal, unnamed, "{arguments:?}");
    }

    // Named as one argument it is read: what is refused is what is settled after it.
    std::fs::write(&refusing.path, refusing.document().to_string()).expect("it is written");
    let named = format!("--config={}", refusing.path());
    assert_eq!(
        refusing.refused_with(&[&named], &[]).await,
        said(&worker_messages_boot_key_unset())
    );
}

#[tokio::test]
async fn a_document_that_cannot_be_read_or_is_no_json_is_refused_by_its_path() {
    let refusing = Refusing::new("not-json");
    let missing = std::env::temp_dir().join("xynolog-worker-boot-no-such-document.json");
    let reason = std::fs::read_to_string(&missing).expect_err("there is none");
    let missing = missing.to_str().expect("a path");
    assert_eq!(
        refusing
            .refused_with(&["--config", missing], &[(KEY, &PEM)])
            .await,
        said(&service_environment_boot_refusals_refusals_unreadable(
            "worker",
            missing,
            &reason.to_string(),
            "WorkerConfig",
        ))
    );

    let text = "{ not json";
    let reason = serde_json::from_str::<Value>(text).expect_err("it is none");
    std::fs::write(&refusing.path, text).expect("it is written");
    assert_eq!(
        refusing
            .refused_with(&["--config", refusing.path()], &[(KEY, &PEM)])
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
    let members: Vec<&String> = whole.as_object().expect("a document").keys().collect();
    assert_eq!(members.len(), 5);
    for member in members {
        let mut lacks = whole.clone();
        lacks.as_object_mut().expect("a document").remove(member);
        assert_eq!(
            refusing.refused(&lacks, &[(KEY, &PEM)]).await,
            refusing.lacking(member)
        );
    }
}

/// Each is the first thing wrong where everything after it is wrong too.
#[tokio::test]
async fn the_document_is_settled_before_the_key_and_the_key_before_each_engine_s_in_order() {
    let refusing = Refusing::new("in-order");
    let document = refusing.document();

    let mut twice = document.clone();
    let entries = twice["knowledgeBases"].as_array_mut().expect("entries");
    entries.push(entries[0].clone());
    let mut lacks = twice.clone();
    lacks.as_object_mut().expect("a document").remove("port");
    assert_eq!(
        refusing.refused(&lacks, &[]).await,
        refusing.lacking("port")
    );
    assert_eq!(
        refusing.refused(&twice, &[]).await,
        said(&worker_messages_boot_domain_twice("2", "0"))
    );

    // A secret, or a client id, is no key, and neither is a variable that holds nothing.
    let unset = said(&worker_messages_boot_key_unset());
    for environment in [
        &[][..],
        &[(KEY, "")],
        &[
            ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-worker"),
            ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
        ],
    ] {
        assert_eq!(refusing.refused(&document, environment).await, unset);
    }
    assert_eq!(
        refusing
            .refused(&document, &[(KEY, "not a key at all")])
            .await,
        said(&worker_messages_boot_key_unreadable())
    );
    let elliptic = made(&["EC", "-pkeyopt", "ec_paramgen_curve:P-256"]);
    assert_eq!(
        refusing.refused(&document, &[(KEY, &elliptic)]).await,
        said(&worker_messages_boot_key_not_rsa())
    );

    let first = said(&worker_messages_boot_api_key_unset("0", "1"));
    let second = said(&worker_messages_boot_api_key_unset("1", "0"));
    let key = (KEY, PEM.as_str());
    for (environment, refusal) in [
        (&[key][..], &first),
        (&[key, ("FIRST_KEY", "")], &first),
        (&[key, ("SECOND_KEY", "sk-second")], &first),
        (&[key, ("FIRST_KEY", "sk-first")], &second),
    ] {
        assert_eq!(&refusing.refused(&document, environment).await, refusal);
    }
}

/// Its port is taken before anything is dialled.
#[tokio::test]
async fn an_engine_whose_model_the_catalogue_does_not_list_is_refused_by_the_catalogue_and_its_place()
 {
    const GOOGLE_KEY: (&str, &str) = ("GOOGLE_KEY", "played");
    let carried = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../packages/rust/inference/catalogue/model-catalogue.json");
    let read = std::fs::read(&carried).expect("the catalogue an image carries");
    let read: Value = serde_json::from_slice(&read).expect("the catalogue is JSON");
    let generated_at = read["generatedAt"].as_str().expect("when it was made");
    let carried = carried.to_str().expect("a path");

    let refusing = Refusing::new("unlisted");
    let mut document = refusing.document();
    document["modelCatalogue"] = json!(carried);
    let mut unlisted = claude(GOOGLE_KEY.0);
    unlisted["engine"] = json!({ "provider": "google", "model": "a-model" });
    document["knowledgeBases"][1]["engines"] = json!([gemma(), unlisted]);
    assert_eq!(
        refusing
            .refused(
                &document,
                &[(KEY, &PEM), ("FIRST_KEY", "played"), GOOGLE_KEY]
            )
            .await,
        said(&worker_messages_boot_catalogue_refused(
            carried,
            "1",
            "1",
            &worker_messages_factory_catalogue_lacks_model(generated_at, "a-model", "google")
        ))
    );
}

#[tokio::test]
async fn a_health_port_that_cannot_be_taken_is_a_refusal_to_start() {
    let refusing = Refusing::new("no-port");
    let held = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port is taken");
    let port = held.local_addr().expect("the port taken").port();
    let why = TcpListener::bind((Ipv4Addr::UNSPECIFIED, port)).expect_err("it is held");
    let mut document = refusing.document();
    document["port"] = json!(port);
    let everything = [
        (KEY, PEM.as_str()),
        ("FIRST_KEY", "sk-first"),
        ("SECOND_KEY", "sk-second"),
    ];
    assert_eq!(
        refusing.refused(&document, &everything).await,
        said(&worker_messages_boot_cannot_listen(
            &port.to_string(),
            &why.to_string()
        ))
    );
}

// What it does where it is started.

/// A knowledge base of the document, stood in for: what a Worker reaches
/// there is its issuer and its gateway, and no store.
async fn stood_in(knowledge_base: KnowledgeBase) -> StoodIn {
    StoodIn::new("worker", knowledge_base, Store::refusing("store")).await
}

/// The entry of the knowledge base of `domain` at `there`, offered Gemma.
fn served_at(domain: &str, there: &StoodIn) -> Value {
    entry(domain, &there.gateway(), &there.issuer(), &[gemma()])
}

/// A Worker to be started on `document` with everything else it is started
/// with. `name` is the test's.
fn started_on(name: &str, document: &Value) -> Command {
    let path = process::written("worker", name, &document.to_string());
    worker(
        &["--config", path.to_str().expect("a path")],
        &[(KEY, &PEM)],
    )
}

/// A port nothing holds.
fn free_port() -> u16 {
    let free = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0)).expect("a port is taken");
    free.local_addr().expect("the port taken").port()
}

/// What a Worker that ended wrote: its log, each line without when it was
/// written, and its stderr.
fn wrote(ended: Output) -> (Vec<Map<String, Value>>, String) {
    let stdout = String::from_utf8(ended.stdout).expect("UTF-8");
    assert!(!stdout.contains(PEM.lines().nth(1).expect("a key's first line")));
    let log = stdout
        .lines()
        .map(|line| {
            let mut line: Map<String, Value> =
                serde_json::from_str(line).unwrap_or_else(|_| panic!("a line of JSON: {line}"));
            line.remove("timestamp");
            line
        })
        .collect();
    (log, String::from_utf8(ended.stderr).expect("UTF-8"))
}

/// The lines of `log` whose message is `message`, without it.
fn of(log: &[Map<String, Value>], message: &str) -> Vec<Value> {
    log.iter()
        .filter(|line| line["message"] == message)
        .map(|line| {
            let mut line = line.clone();
            line.remove("message");
            Value::Object(line)
        })
        .collect()
}

/// Tell a Worker to stop, and have it exit with status 0, having refused
/// nothing. Answers its log.
async fn stops(running: Child) -> Vec<Map<String, Value>> {
    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;
    assert_eq!(ended.status.code(), Some(0));
    let (log, stderr) = wrote(ended);
    assert_eq!(stderr, "");
    log
}

/// What a Worker answers at `port` for its health, once it answers what
/// `until` holds of.
async fn health_once(port: u16, until: impl Fn(&Value) -> bool) -> Value {
    // The client takes the process's provider, though nothing here is asked over TLS.
    let _ = rustls::crypto::ring::default_provider().install_default();
    tokio::time::timeout(GETS_THERE_WITHIN, async {
        loop {
            if let Ok(answer) = reqwest::get(format!("http://127.0.0.1:{port}/health")).await {
                assert_eq!(answer.status(), 200);
                let answered = answer.bytes().await.expect("a body");
                let health = serde_json::from_slice(&answered).expect("a body of JSON");
                if until(&health) {
                    return health;
                }
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("it answers so within the time given")
}

/// The state of each knowledge base `health` says.
fn states(health: &Value) -> Vec<&str> {
    health["knowledgeBases"]
        .as_array()
        .expect("each knowledge base")
        .iter()
        .map(|each| each["state"].as_str().expect("a state"))
        .collect()
}

/// What a knowledge base that is working says of itself where Gemma is at
/// work and has been handed nothing.
fn working(domain: &str) -> Value {
    json!({
        "domain": domain,
        "state": "working",
        "did": format!("did:web:{domain}:agents:xynolog-worker"),
        "engines": [{
            "engine": { "provider": "ollama", "model": "gemma2:27b" },
            "jobs": [{ "jobType": "mark", "params": { "motivation": "highlighting" } }],
            "lastQueuedEventAt": null,
            "lastClaimAt": null,
            "lastFinishedAt": null,
            "lastActivityAt": null,
            "activeJob": null,
            "jobsCompleted": 0,
        }],
    })
}

/// What a Worker did at a knowledge base it signed in at and asked which it
/// is, on a stream of its own, before anything else.
fn having_asked() -> Vec<String> {
    vec![
        "signed in".to_owned(),
        format!("opened {}", confirming_channels().join(" ")),
        "asked browse:kb-requested".to_owned(),
        "closed".to_owned(),
    ]
}

/// What a Worker did there, the agent's own stream named so: what it names is
/// held by the tests beside it.
fn done_at(done: Vec<String>) -> Vec<String> {
    done.into_iter()
        .map(|did| {
            if did.starts_with("opened ") && did.contains(" job:claimed ") {
                "opened the agent's stream".to_owned()
            } else {
                did
            }
        })
        .collect()
}

/// Hold a Worker to what it does at a knowledge base it works at: it asks
/// which that is, opens the agent's stream and says what the agent is called,
/// and then claims. The stream and the saying are side by side, and when a
/// stream is seen closed is its connection's, so neither is held in turn.
fn assert_worked(done: Vec<String>) {
    let (closed, mut done): (Vec<_>, Vec<_>) =
        done_at(done).into_iter().partition(|did| did == "closed");
    assert_eq!(closed.len(), 2, "{done:?}");
    let mut asked = having_asked();
    asked.retain(|did| did != "closed");
    let working = done.split_off(asked.len().min(done.len()));
    assert_eq!(done, asked);
    let called = "called itself xynolog-worker";
    let opened = "opened the agent's stream";
    let claimed = "asked job:claim";
    assert!(
        working == [called, opened, claimed] || working == [opened, called, claimed],
        "{working:?}"
    );
}

#[tokio::test]
async fn it_confirms_the_knowledge_base_then_answers_for_its_health_says_what_it_is_called_and_claims()
 {
    let there = stood_in(KnowledgeBase::as_domain("a.example")).await;
    let port = free_port();
    let document = document(&[served_at("a.example", &there)], port);
    let running = there.start(started_on("works", &document));

    let health = health_once(port, |_| true).await;
    assert_eq!(
        health,
        json!({ "status": "ok", "knowledgeBases": [working("a.example")] })
    );
    there.asked_for("job:claim").await;

    let log = stops(running).await;
    assert_worked(there.done().await);
    let messages: Vec<&Value> = log.iter().map(|line| &line["message"]).collect();
    assert_eq!(messages[0], "Starting the agent");
    // Until a knowledge base is confirmed its health is not answered for.
    let logged = service_telemetry_messages().expect("the table of what a service logs");
    let confirmed = logged.logged.iter().find(|row| row.name == "confirmed");
    let confirmed = &confirmed.expect("a row").message;
    let at = |message: &str| messages.iter().position(|said| *said == message);
    let (confirmed, healthy) = (at(confirmed), at("Health endpoint ready"));
    assert!(confirmed.is_some() && confirmed < healthy, "{messages:?}");
    assert_eq!(
        of(&log, "Starting the agent"),
        [json!({
            "level": "info",
            "domain": "a.example",
            "baseUrl": there.gateway(),
            "engines": [{
                "provider": "ollama",
                "model": "gemma2:27b",
                "jobs": [{ "jobType": "mark", "params": { "motivation": "highlighting" } }],
            }],
        })]
    );
    assert_eq!(
        of(&log, "Health endpoint ready"),
        [json!({ "level": "info", "port": port })]
    );
    assert_eq!(
        of(&log, "Shutting down"),
        [json!({ "level": "info" })],
        "{messages:?}"
    );
}

#[tokio::test]
async fn told_to_stop_before_a_knowledge_base_is_confirmed_it_exits_0() {
    // While it signs in.
    let issuer = Silent::new();
    let nowhere = Silent::new();
    let address = |silent: &Silent| format!("http://127.0.0.1:{}", silent.port());
    let signing_in = entry(
        "a.example",
        &address(&nowhere),
        &address(&issuer),
        &[gemma()],
    );
    let running = started_on("signs-in", &document(&[signing_in], free_port()))
        .spawn()
        .expect("it is started");
    let _unanswered = issuer.once_dialled().await;
    stops(running).await;
    assert!(nowhere.dialled().is_none());

    // While it asks, where nothing is there to answer, and where what is there does not.
    for (name, knowledge_base) in [
        ("away", KnowledgeBase::away("a.example")),
        ("silent", KnowledgeBase::silent("a.example")),
    ] {
        let there = stood_in(knowledge_base).await;
        let document = document(&[served_at("a.example", &there)], free_port());
        let ended = there.ended(started_on(name, &document)).await;
        assert_eq!(ended.status.code(), Some(0), "{name}");
        assert_eq!(wrote(ended).1, "", "{name}");
        assert_eq!(there.done().await, having_asked(), "{name}");
    }
}

#[tokio::test]
async fn each_knowledge_base_stands_apart_and_the_health_says_how_each_does_in_the_document_s_order()
 {
    // The first is another than its entry names, and the third's issuer is not there.
    let refusing = stood_in(KnowledgeBase::as_domain("elsewhere.example")).await;
    let works = stood_in(KnowledgeBase::as_domain("b.example")).await;
    let nobody = format!("http://127.0.0.1:{}", free_port());
    let port = free_port();
    let document = document(
        &[
            served_at("a.example", &refusing),
            served_at("b.example", &works),
            entry("c.example", &nobody, &nobody, &[gemma()]),
        ],
        port,
    );
    let running = started_on("apart", &document)
        .spawn()
        .expect("it is started");

    let each = ["refused", "working", "starting"];
    let health = health_once(port, |health| states(health) == each).await;
    assert_eq!(
        health["knowledgeBases"],
        json!([
            { "domain": "a.example", "state": "refused" },
            working("b.example"),
            { "domain": "c.example", "state": "starting" },
        ])
    );
    works.asked_for("job:claim").await;

    let log = stops(running).await;
    assert_eq!(refusing.done().await, having_asked());
    assert_worked(works.done().await);
    assert_eq!(
        of(&log, "Knowledge base refused the worker"),
        [json!({
            "level": "error",
            "domain": "a.example",
            "reason": "The knowledge base at the gateway is did:web:elsewhere.example, and the document names did:web:a.example",
        })]
    );
    let trouble = of(&log, "Knowledge base in trouble \u{2014} starting it again");
    assert_eq!(
        (&trouble[0]["domain"], &trouble[0]["waitMs"]),
        (&json!("c.example"), &json!(5000))
    );
}

/// The first wait is the SDK's, of five seconds: this test waits it out.
#[tokio::test]
async fn a_knowledge_base_whose_issuer_was_down_is_signed_in_at_again_and_works() {
    let there = stood_in(KnowledgeBase::as_domain("a.example")).await;
    there.have_the_issuer_down(1);
    let port = free_port();
    let document = document(&[served_at("a.example", &there)], port);
    let running = there.start(started_on("again", &document));

    let health = health_once(port, |health| states(health) == ["working"]).await;
    assert_eq!(health["knowledgeBases"], json!([working("a.example")]));
    there.asked_for("job:claim").await;
    let log = stops(running).await;
    assert_worked(there.done().await);
    let trouble = of(&log, "Knowledge base in trouble \u{2014} starting it again");
    assert_eq!(trouble.len(), 1, "{trouble:?}");
    assert_eq!(of(&log, "Starting the agent").len(), 2);
}

#[tokio::test]
async fn refused_everywhere_with_none_confirmed_it_refuses_to_start_after_each_refusal_in_its_log()
{
    let one = stood_in(KnowledgeBase::as_domain("elsewhere.example")).await;
    let other = stood_in(KnowledgeBase::as_domain("nowhere.example")).await;
    let entries = [served_at("a.example", &one), served_at("b.example", &other)];
    let document = document(&entries, free_port());

    let ended = one.ended(started_on("none-admits", &document)).await;

    assert_eq!(ended.status.code(), Some(1));
    let (log, stderr) = wrote(ended);
    assert_eq!(stderr, said(&worker_messages_boot_none_admits()));
    let mut refusals: Vec<String> = of(&log, "Knowledge base refused the worker")
        .iter()
        .map(|line| line["domain"].as_str().expect("a domain").to_owned())
        .collect();
    refusals.sort();
    assert_eq!(refusals, ["a.example", "b.example"]);
    assert_eq!(of(&log, "Health endpoint ready"), [] as [Value; 0]);
}

#[tokio::test]
async fn its_log_is_written_from_the_level_and_in_the_format_its_document_names() {
    let there = stood_in(KnowledgeBase::as_domain("elsewhere.example")).await;
    let mut document = document(&[served_at("a.example", &there)], free_port());
    document["logLevel"] = json!("warn");
    document["logFormat"] = json!("simple");

    let ended = there.ended(started_on("plain", &document)).await;

    // It signed in there and was refused: that it started the agent is said at `info`, and is not written.
    assert_eq!(there.done().await, having_asked());
    let log = String::from_utf8(ended.stdout).expect("UTF-8");
    let [line] = &log.lines().collect::<Vec<_>>()[..] else {
        panic!("its one line is the refusal: {log}")
    };
    let when = &line[.."2026-01-01 00:00:00".len()];
    let fields = json!({
        "domain": "a.example",
        "reason": "The knowledge base at the gateway is did:web:elsewhere.example, and the document names did:web:a.example",
    });
    assert_eq!(
        *line,
        format!(
            "{} {fields}",
            service_telemetry_log_lines_logger_simple(
                when,
                "ERROR",
                "Knowledge base refused the worker"
            )
        )
    );
}

/// Its grant is gone where it was confirmed: it has started, so what it says
/// is in its log.
#[tokio::test]
async fn refused_everywhere_with_one_confirmed_it_exits_1_and_says_nothing_on_stderr() {
    let confirmed = stood_in(KnowledgeBase::as_domain("a.example")).await;
    confirmed.refuse_claims_with(CommandErrorCode::Unauthorized);
    let other = stood_in(KnowledgeBase::as_domain("elsewhere.example")).await;
    let entries = [
        served_at("a.example", &confirmed),
        served_at("b.example", &other),
    ];
    let document = document(&entries, free_port());

    let ended = confirmed.ended(started_on("grant-gone", &document)).await;

    assert_eq!(ended.status.code(), Some(1));
    let (log, stderr) = wrote(ended);
    assert_eq!(stderr, "");
    assert_worked(confirmed.done().await);
    assert_eq!(other.done().await, having_asked());
    let of_the_confirmed: Vec<Value> = of(&log, "Knowledge base refused the worker")
        .into_iter()
        .filter(|line| line["domain"] == "a.example")
        .collect();
    assert_eq!(
        of_the_confirmed,
        [json!({
            "level": "error",
            "domain": "a.example",
            "reason": "a claim there was refused as unauthorized: this worker's grant there is gone",
        })]
    );
}
