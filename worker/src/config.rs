//! What of the worker's configuration is the Worker's own: that it serves a
//! knowledge base once, its key, and each engine's client
//! (WORKER-SERVICE.md § Configuration).
//!
//! A secret is never in the document, which names the variable that holds
//! one. `main` alone reads the environment: what asks for a variable here is
//! handed the reading of one. A refusal names a member by its place in the
//! document, and never what a variable is named or holds.

use std::path::Path;
use std::sync::Arc;

use xynolog::service_texts::{
    worker_messages_boot_api_key_unnamed, worker_messages_boot_api_key_unset,
    worker_messages_boot_catalogue_refused, worker_messages_boot_domain_twice,
    worker_messages_boot_key_not_rsa, worker_messages_boot_key_unreadable,
    worker_messages_boot_key_unset, worker_messages_boot_provider_unmade,
};
use xynolog::types::{WorkerConfig, WorkerEngineConfig, WorkerKnowledgeBaseConfigIdentity};
use xynolog_http_transport::service_account::{
    Credential, KeyCredential, KeyError, private_key_from_pem,
};
use xynolog_inference_drivers::factory::{FactoryError, InferenceDriver, create_inference_client};

/// Refuse a document in which two knowledge bases name one domain.
pub(crate) fn each_served_once(document: &WorkerConfig) -> Result<(), String> {
    let domains = || document.knowledge_bases.iter().map(|named| &named.domain);
    for (later, domain) in domains().enumerate() {
        let earlier = domains().position(|named| named == domain);
        if let Some(earlier) = earlier.filter(|earlier| *earlier < later) {
            return Err(worker_messages_boot_domain_twice(
                &later.to_string(),
                &earlier.to_string(),
            ));
        }
    }
    Ok(())
}

/// The key the service signs in with at every knowledge base: an RSA key, as
/// the PEM it was read from.
pub(crate) struct SigningKey(String);

impl SigningKey {
    /// The key `pem` holds, where it was set.
    pub(crate) fn of(pem: Option<String>) -> Result<SigningKey, String> {
        let pem = pem.ok_or_else(worker_messages_boot_key_unset)?;
        match private_key_from_pem(&pem) {
            Ok(_) => Ok(SigningKey(pem)),
            Err(KeyError::NotPkcs8Pem) => Err(worker_messages_boot_key_unreadable()),
            Err(KeyError::NotRsa(_)) => Err(worker_messages_boot_key_not_rsa()),
        }
    }

    /// The account `identity` names, which the key proves the service to be.
    /// A key cannot be copied, so each account's is read again.
    pub(crate) fn account(&self, identity: &WorkerKnowledgeBaseConfigIdentity) -> Credential {
        let Ok(private_key) = private_key_from_pem(&self.0) else {
            unreachable!("it was read as a key before");
        };
        Credential::Key(Box::new(KeyCredential {
            issuer: identity.issuer.clone(),
            client_id: identity.client_id.clone(),
            private_key,
        }))
    }
}

/// For each knowledge base, in the document's order, the client of each of
/// its engines, in its own. Entries that state one engine share its client,
/// and an engine is refused by the first member that names it.
pub(crate) fn models(
    document: &WorkerConfig,
    set_to: impl Fn(&str) -> Option<String>,
) -> Result<Vec<Vec<Arc<InferenceDriver>>>, String> {
    let catalogue = Path::new(&document.model_catalogue);
    let mut made: Vec<(&WorkerEngineConfig, Arc<InferenceDriver>)> = Vec::new();
    let mut of_each = Vec::new();
    for (knowledge_base, served) in document.knowledge_bases.iter().enumerate() {
        let mut models = Vec::new();
        for (engine, stated) in served.engines.iter().enumerate() {
            let known = made.iter().find(|(known, _)| one_engine(known, stated));
            let model = match known {
                Some((_, model)) => model.clone(),
                None => {
                    let member = [knowledge_base.to_string(), engine.to_string()];
                    let model = Arc::new(model_of(stated, &member, catalogue, &set_to)?);
                    made.push((stated, model.clone()));
                    model
                }
            };
            models.push(model);
        }
        of_each.push(models);
    }
    Ok(of_each)
}

/// Whether two entries state one engine: everything but the jobs each is used
/// for is the same.
fn one_engine(one: &WorkerEngineConfig, other: &WorkerEngineConfig) -> bool {
    let WorkerEngineConfig {
        engine,
        jobs: _,
        base_url,
        api_key_env,
    } = one;
    (engine, base_url, api_key_env) == (&other.engine, &other.base_url, &other.api_key_env)
}

/// The client of the engine `stated`, which `[knowledge_base, engine]` places
/// in the document.
fn model_of(
    stated: &WorkerEngineConfig,
    [knowledge_base, engine]: &[String; 2],
    catalogue: &Path,
    set_to: impl Fn(&str) -> Option<String>,
) -> Result<InferenceDriver, String> {
    let api_key = stated
        .api_key_env
        .as_ref()
        .map(|name| {
            set_to(name).ok_or_else(|| worker_messages_boot_api_key_unset(knowledge_base, engine))
        })
        .transpose()?;
    create_inference_client(
        &stated.engine,
        &stated.base_url,
        api_key.as_deref(),
        catalogue,
    )
    .map_err(|refused| {
        let provider = stated.engine.provider.as_str();
        let why = xynolog_logging::chain(&refused);
        match refused {
            FactoryError::KeyRequired(_) => {
                worker_messages_boot_api_key_unnamed(knowledge_base, engine, provider, &why)
            }
            FactoryError::CatalogueRequired { .. } => worker_messages_boot_catalogue_refused(
                &catalogue.display().to_string(),
                knowledge_base,
                engine,
                &why,
            ),
            FactoryError::FeatureOff(_)
            | FactoryError::NotMade(_)
            | FactoryError::Unready { .. } => {
                worker_messages_boot_provider_unmade(knowledge_base, engine, provider, &why)
            }
        }
    })
}
