//! The Archivist as a process: the order it starts in, against an issuer and
//! a gateway stood in for (`xynolog_service::testing::stand_in`), and that it
//! answers and stops. It signs in, asks the gateway which knowledge base it
//! serves, and touches nothing of its tree before that is the tree's.
//!
//! What it refuses to start with, how it reads its tree, and everything it
//! answers are Protocol's suite's.

use serde_json::{Value, json};
use std::path::{Path, PathBuf};
use std::time::Duration;
use tokio::process::Command;
use xynolog::identity::{kb_did, kb_resource};
use xynolog::read_as;
use xynolog::service_texts::archivist_messages_boot_gateway_elsewhere;
use xynolog::types::{ArchivistHealth, ArchivistHealthActorsItem};
use xynolog_archivist_record::LAYOUT;
use xynolog_service::testing::process::{
    NO_THREADS, exited, healthy, held_port, said, service, tell_to_stop, while_it_runs, written,
};
use xynolog_service::testing::silent::Silent;
use xynolog_service::testing::stand_in::{KnowledgeBase, StoodIn, Store};

const EVERYTHING: [(&str, &str); 2] = [
    ("XYNOLOG_OIDC_CLIENT_ID", "xynolog-archivist"),
    ("XYNOLOG_OIDC_CLIENT_SECRET", "s3cret"),
];

/// The domain of the knowledge base the tree is.
const NAMED: &str = "example.github.io:example-kb";

/// How long an Archivist that is getting somewhere is waited for.
const GETS_THERE_WITHIN: Duration = Duration::from_secs(20);

/// A knowledge base's tree, which uses no git, and where its Archivist keeps
/// what it makes of it.
struct Kept {
    root: PathBuf,
    state: PathBuf,
}

impl Kept {
    /// Those of the test `name`, holding the project file alone.
    fn new(name: &str) -> Kept {
        let own = std::env::temp_dir().join(format!(
            "xynolog-archivist-boot-{}-{name}",
            std::process::id()
        ));
        let (root, state) = (own.join("kb"), own.join("state"));
        std::fs::create_dir_all(root.join(&LAYOUT.folder)).expect("the tree is made");
        std::fs::create_dir_all(&state).expect("the state's folder is made");
        let project = format!(
            "project:\n  name: example-kb\ngit:\n  sync: false\nsite:\n  domain: {NAMED}\n  siteName: Example\n"
        );
        std::fs::write(root.join(&LAYOUT.files.project_file.path), project)
            .expect("the project file is written");
        Kept { root, state }
    }

    /// The document of an Archivist of this tree whose issuer and gateway are
    /// at these addresses.
    fn document(&self, issuer: &str, gateway: &str, port: u16) -> Value {
        json!({
            "gatewayUrl": gateway,
            "identity": {"issuer": issuer},
            "root": self.root,
            "stateHome": self.state,
            "engines": {"jobs": {}, "actors": {}},
            "port": port,
            "skipRebuild": false,
            "staging": {"flushMs": 250, "maxWaitMs": 2_000},
            "logLevel": "warn",
            "logFormat": "simple",
        })
    }

    /// Whether nothing was written since it was made.
    fn untouched(&self) -> bool {
        let held = |folder: &Path| {
            let entries = std::fs::read_dir(folder).expect("the folder is read");
            entries.map(|entry| entry.expect("an entry").file_name())
        };
        let project_file = Path::new(&LAYOUT.files.project_file.path);
        held(&self.root).eq([LAYOUT.folder.as_str()])
            && held(&self.root.join(&LAYOUT.folder)).eq(project_file.file_name())
            && held(&self.state).next().is_none()
    }
}

/// An Archivist to be started on `document`. `name` is the test's.
fn started_on(name: &str, document: &Value) -> Command {
    let path = written("archivist", name, &document.to_string());
    service(
        env!("CARGO_BIN_EXE_xynolog-archivist"),
        &["--config", path.to_str().expect("a path")],
        &EVERYTHING,
    )
}

/// What an Archivist is started against, whose gateway serves the knowledge
/// base of `domain`. It has no store.
async fn stood_in(domain: &'static str) -> StoodIn {
    let there = KnowledgeBase::as_domain(domain);
    StoodIn::new("archivist", there, Store::refusing("store")).await
}

#[tokio::test]
async fn how_many_threads_it_runs_is_no_variable_s_to_say() {
    let issuer = Silent::new();
    let address = format!("http://127.0.0.1:{}", issuer.port());
    let document = Kept::new("threads").document(&address, &address, 24103);
    let mut running = started_on("threads", &document)
        .env(NO_THREADS.0, NO_THREADS.1)
        .spawn()
        .expect("it is started");

    while_it_runs(&mut running, GETS_THERE_WITHIN, issuer.once_dialled()).await;
}

#[tokio::test]
async fn where_the_gateway_serves_another_knowledge_base_it_refuses_having_touched_nothing() {
    let another = "example.github.io:other-kb";
    let there = stood_in(another).await;
    let kept = Kept::new("another");
    let document = kept.document(&there.issuer(), &there.gateway(), 24103);

    let ended = there.ended(started_on("another", &document)).await;

    assert_eq!(ended.status.code(), Some(1));
    assert_eq!(
        String::from_utf8(ended.stderr).expect("UTF-8"),
        said(&archivist_messages_boot_gateway_elsewhere(
            &there.gateway(),
            &kb_resource(another),
            &kept.root.display().to_string(),
            &kb_resource(NAMED),
            kb_did(NAMED).expect("a knowledge base's domain").as_str(),
        ))
    );
    assert_eq!(there.done().await, ["signed in", "asked which it serves"]);
    assert!(kept.untouched());
}

#[tokio::test]
async fn it_answers_for_its_health_and_told_to_stop_it_exits_0() {
    let there = stood_in(NAMED).await;
    let kept = Kept::new("serves");
    let port = held_port();
    let document = kept.document(&there.issuer(), &there.gateway(), port);
    let mut running = there.start(started_on("serves", &document));

    let asking = healthy(port, "/health", |_| true);
    let answered = while_it_runs(&mut running, GETS_THERE_WITHIN, asking).await;
    let health: ArchivistHealth =
        read_as(answered).unwrap_or_else(|fault| panic!("no health reply: {fault}"));
    assert_eq!(
        health,
        ArchivistHealth::new(vec![
            ArchivistHealthActorsItem::Stower,
            ArchivistHealthActorsItem::Browser,
            ArchivistHealthActorsItem::CloneTokenManager,
        ])
    );
    assert!(!kept.untouched());

    tell_to_stop(running.id().expect("it is running")).await;
    let ended = exited(running.wait_with_output()).await;
    assert_eq!(ended.status.code(), Some(0), "{}", ended.status);
    assert_eq!(String::from_utf8(ended.stderr).expect("UTF-8"), "");
}
