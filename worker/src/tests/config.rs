//! What of the document and the environment is the Worker's own to settle. The
//! whole of each refusal, and their order, is `tests/boot.rs`'s.

use std::process::Command;
use std::sync::{Arc, Once};

use serde_json::{Value, json};
use xynolog::service_tables::inference_provider_keys;
use xynolog::service_texts::{
    worker_messages_boot_api_key_unnamed, worker_messages_boot_api_key_unset,
    worker_messages_boot_domain_twice, worker_messages_boot_key_not_rsa,
    worker_messages_boot_key_unreadable, worker_messages_boot_key_unset,
    worker_messages_boot_provider_unmade, worker_messages_factory_key_required,
    worker_messages_factory_not_made,
};
use xynolog::types::{InferenceProvider, WorkerConfig};
use xynolog_http_transport::service_account::Credential;
use xynolog_inference::client::InferenceClient;

use crate::config::{SigningKey, each_served_once, models};

const SECRET: &str = "sk-a-secret";

fn engine(provider: &str, model: &str) -> Value {
    json!({
        "engine": { "provider": provider, "model": model },
        "jobs": [{ "jobType": "yield" }],
        "baseUrl": "http://127.0.0.1:1",
    })
}

fn keyed(mut engine: Value, variable: &str) -> Value {
    engine["apiKeyEnv"] = json!(variable);
    engine
}

fn at(domain: &str, engines: &[Value]) -> Value {
    json!({
        "domain": domain,
        "gatewayUrl": "http://gateway:4000",
        "identity": { "issuer": "http://issuer:8080/realms/xynolog", "clientId": "xynolog-worker" },
        "engines": engines,
    })
}

fn document(knowledge_bases: &[Value]) -> WorkerConfig {
    serde_json::from_value(json!({
        "knowledgeBases": knowledge_bases,
        "modelCatalogue": "/there/is/no/catalogue.json",
        "port": 24100,
        "logLevel": "info",
        "logFormat": "json",
    }))
    .expect("a document")
}

/// An environment in which each of `set` is set to the secret.
fn holding(set: &'static [&'static str]) -> impl Fn(&str) -> Option<String> {
    move |name| set.contains(&name).then(|| SECRET.to_owned())
}

#[test]
fn two_knowledge_bases_that_name_one_domain_are_refused_by_their_places() {
    let of = |domains: &[&str]| {
        let each: Vec<Value> = domains
            .iter()
            .map(|domain| at(domain, &[engine("ollama", "m")]))
            .collect();
        each_served_once(&document(&each))
    };
    assert_eq!(of(&["first.example", "second.example"]), Ok(()));
    for (domains, later, earlier) in [
        (["a.example", "a.example", "b.example"], "1", "0"),
        (["a.example", "b.example", "a.example"], "2", "0"),
        (["a.example", "b.example", "b.example"], "2", "1"),
    ] {
        assert_eq!(
            of(&domains),
            Err(worker_messages_boot_domain_twice(later, earlier))
        );
    }
}

/// The crypto provider a client's requests are made with, which the binary
/// installs as it starts.
fn able_to_ask() {
    static INSTALLED: Once = Once::new();
    INSTALLED.call_once(|| {
        rustls::crypto::ring::default_provider()
            .install_default()
            .expect("none is installed");
    });
}

#[test]
fn each_engine_has_a_client_in_its_entry_s_order_and_entries_that_state_one_engine_share_it() {
    able_to_ask();
    let mut reached_elsewhere = engine("ollama", "gemma2:27b");
    reached_elsewhere["baseUrl"] = json!("http://127.0.0.1:3");
    let mut for_other_jobs = engine("ollama", "gemma2:27b");
    for_other_jobs["jobs"] =
        json!([{ "jobType": "mark", "params": { "motivation": "commenting" } }]);
    let document = document(&[
        at(
            "a.example",
            &[
                keyed(engine("anthropic", "claude-test"), "FIRST_KEY"),
                engine("ollama", "gemma2:27b"),
            ],
        ),
        at(
            "b.example",
            &[
                // The same model, asked with another key: another engine.
                keyed(engine("anthropic", "claude-test"), "SECOND_KEY"),
                for_other_jobs,
                reached_elsewhere,
            ],
        ),
    ]);
    let made = models(&document, holding(&["FIRST_KEY", "SECOND_KEY"]))
        .unwrap_or_else(|refusal| panic!("{refusal}"));
    let named: Vec<Vec<(InferenceProvider, &str)>> = made
        .iter()
        .map(|each| {
            each.iter()
                .map(|model| (model.provider(), model.model_id()))
                .collect()
        })
        .collect();
    let (claude, gemma) = (
        (InferenceProvider::Anthropic, "claude-test"),
        (InferenceProvider::Ollama, "gemma2:27b"),
    );
    assert_eq!(named, [vec![claude, gemma], vec![claude, gemma, gemma]]);
    assert!(Arc::ptr_eq(&made[0][1], &made[1][1]));
    assert!(!Arc::ptr_eq(&made[0][0], &made[1][0]));
    assert!(!Arc::ptr_eq(&made[0][1], &made[1][2]));
}

#[test]
fn an_engine_s_key_that_is_not_set_is_refused_by_the_member_that_named_it_and_its_name_is_not_said()
{
    able_to_ask();
    let document = document(&[
        at(
            "a.example",
            &[
                engine("ollama", "m"),
                keyed(engine("anthropic", "c"), "FIRST_KEY"),
            ],
        ),
        at(
            "b.example",
            &[keyed(engine("anthropic", "d"), "SECOND_KEY")],
        ),
    ]);
    let refused = |set| models(&document, holding(set)).map(|_| ());
    assert_eq!(
        refused(&[]),
        Err(worker_messages_boot_api_key_unset("0", "1"))
    );
    let second = refused(&["FIRST_KEY"]).expect_err("its key is not set");
    assert_eq!(second, worker_messages_boot_api_key_unset("1", "0"));
    assert!(!second.contains("SECOND_KEY"), "{second}");
}

#[test]
fn a_provider_that_takes_a_key_is_refused_where_its_engine_names_no_variable_for_one() {
    able_to_ask();
    let document = document(&[at("a.example", &[engine("anthropic", "claude-test")])]);
    let keys = inference_provider_keys().expect("Protocol's table of them");
    let mut providers = keys.providers.iter();
    let anthropic = providers.find(|(named, _)| named.as_str() == "anthropic");
    let called = &anthropic.expect("its row").1.called;
    assert_eq!(
        models(&document, holding(&[])).map(|_| ()),
        Err(worker_messages_boot_api_key_unnamed(
            "0",
            "0",
            "anthropic",
            &worker_messages_factory_key_required(called)
        ))
    );
}

/// Every provider of Protocol's but those whose drivers the Worker is built
/// with, each with a key: what is refused is the provider.
#[test]
fn a_provider_no_client_is_made_of_is_refused_by_its_name() {
    able_to_ask();
    let keys = inference_provider_keys().expect("Protocol's table of them");
    let mut unmade: Vec<&str> = keys.providers.keys().map(|named| named.as_str()).collect();
    unmade.retain(|provider| {
        !["anthropic", "google", "ollama", "openai", "together"].contains(provider)
    });
    assert!(!unmade.is_empty());
    for provider in unmade {
        let refused = keyed(engine(provider, "a-model"), "FIRST_KEY");
        let document = document(&[at("a.example", &[engine("ollama", "m"), refused])]);
        assert_eq!(
            models(&document, holding(&["FIRST_KEY"])).map(|_| ()),
            Err(worker_messages_boot_provider_unmade(
                "0",
                "1",
                provider,
                &worker_messages_factory_not_made(provider)
            ))
        );
    }
}

/// A key of `algorithm`, made for one test.
fn made(algorithm: &[&str]) -> String {
    let made = Command::new("openssl")
        .args(["genpkey", "-quiet", "-algorithm"])
        .args(algorithm)
        .output()
        .expect("openssl runs");
    assert!(made.status.success(), "{made:?}");
    String::from_utf8(made.stdout).expect("a PEM is ASCII")
}

#[test]
fn the_key_is_an_rsa_key_and_anything_else_is_refused_for_what_it_is() {
    let refused = |pem: Option<&str>| SigningKey::of(pem.map(str::to_owned)).map(|_| ());
    assert_eq!(refused(None), Err(worker_messages_boot_key_unset()));
    assert_eq!(
        refused(Some("not a key at all")),
        Err(worker_messages_boot_key_unreadable())
    );
    let elliptic = made(&["EC", "-pkeyopt", "ec_paramgen_curve:P-256"]);
    assert_eq!(
        refused(Some(&elliptic)),
        Err(worker_messages_boot_key_not_rsa())
    );
    let rsa = made(&["RSA", "-pkeyopt", "rsa_keygen_bits:2048"]);
    assert_eq!(refused(Some(&rsa)), Ok(()));
}

#[test]
fn the_account_at_each_knowledge_base_is_the_client_its_entry_names_at_the_issuer_it_names() {
    let pem = made(&["RSA", "-pkeyopt", "rsa_keygen_bits:2048"]);
    let key = SigningKey::of(Some(pem)).unwrap_or_else(|refusal| panic!("{refusal}"));
    let stated = document(&[at("a.example", &[engine("ollama", "m")])]);
    let identity = &stated.knowledge_bases[0].identity;
    // Each life of the agent signs in with an account of its own.
    for _ in 0..2 {
        let Credential::Key(account) = key.account(identity) else {
            panic!("an account a key proves")
        };
        assert_eq!(
            (account.issuer.as_str(), account.client_id.as_str()),
            ("http://issuer:8080/realms/xynolog", "xynolog-worker")
        );
    }
}
