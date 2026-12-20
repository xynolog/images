//! One life of the agent at a knowledge base, over real HTTP: its issuer and
//! its gateway are stood in for. What a whole Worker does at one is
//! `tests/boot.rs`'s. Here is what a Worker there would be minutes in coming
//! to.

use std::sync::Arc;
use std::time::Duration;

use serde_json::json;
use tokio::sync::watch;
use tokio_util::sync::CancellationToken;
use xynolog::identity::kb_did;
use xynolog::timing::{ClientTiming, TransportTiming};
use xynolog::types::WorkerKnowledgeBaseConfig;
use xynolog_service::knowledge_base::confirming_channels;
use xynolog_service::testing::stand_in::{self, StoodIn, Store};

use crate::config::SigningKey;
use crate::knowledge_base::KnowledgeBase;
use crate::tests::{able_to_ask, made, no_compiler};
use crate::unserved::Unserved;
use crate::{Entry, Means, life};

const DOMAIN: &str = "a.example";

/// The entry of the knowledge base at `there`, which no engine works at.
fn entry(there: &StoodIn) -> Entry {
    let stated: WorkerKnowledgeBaseConfig = serde_json::from_value(json!({
        "domain": DOMAIN,
        "gatewayUrl": there.gateway(),
        "identity": { "issuer": there.issuer(), "clientId": "xynolog-worker" },
        "engines": [],
    }))
    .expect("an entry");
    Entry {
        stated,
        kb: kb_did(DOMAIN).expect("a knowledge base's DID"),
        models: vec![],
    }
}

/// It is started again, where one that was refused would stay so until the
/// service is.
#[tokio::test]
async fn a_knowledge_base_that_never_says_which_it_is_is_trouble_and_no_refusal() {
    able_to_ask();
    let answers = stand_in::KnowledgeBase::as_domain(DOMAIN);
    let there = StoodIn::new("worker", answers, Store::refusing("store")).await;
    // The stream its answer would come on never opens: however long it is waited for, it says nothing.
    there.hold_the_stream_naming(confirming_channels()[0]);
    let pem = made(&["RSA", "-pkeyopt", "rsa_keygen_bits:2048"]);
    let means = Means {
        key: SigningKey::of(Some(pem)).unwrap_or_else(|refusal| panic!("{refusal}")),
        http: reqwest::Client::new(),
        timing: TransportTiming::default(),
        client_timing: ClientTiming {
            bus_request_timeout: Duration::from_millis(50),
            ..ClientTiming::default()
        },
        compiler: Arc::new(no_compiler()),
    };
    let knowledge_base = KnowledgeBase::new(DOMAIN.to_owned(), watch::Sender::new(false));

    let ended = life(
        &entry(&there),
        &knowledge_base,
        &means,
        &CancellationToken::new(),
    )
    .await;

    let Err(Unserved::Trouble(said)) = ended else {
        panic!("it is trouble: {ended:?}")
    };
    assert!(
        said.starts_with("The knowledge base did not answer which it is (browse:kb-requested): "),
        "{said}"
    );
}
