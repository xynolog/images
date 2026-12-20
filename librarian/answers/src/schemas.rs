//! Whether the models the Librarian is started on hold a reply to a schema
//! (protocol/contract/LIBRARIAN.md § Boot). Both actors ask for elements a
//! provider holds to one, and a model that cannot would answer neither.

use xynolog::service_texts::librarian_messages_boot_schema_unheld;
use xynolog::timing::INFERENCE_SCHEMA_TIMEOUT;
use xynolog::types::LibrarianHealthActorsItem;
use xynolog_inference::client::InferenceClient;
use xynolog_inference::error::InferenceError;

use crate::said;

/// Ask of both models at once whether each holds a reply to a schema, and
/// refuse, in the words given, the first that does not. One that is not
/// heard of in time, or whose provider fails to say, refuses nothing: that
/// it is not known is logged.
pub async fn both_hold_to_a_schema(
    matcher: &impl InferenceClient,
    gatherer: &impl InferenceClient,
) -> Result<(), String> {
    let (matcher, gatherer) = tokio::join!(
        holds_to_a_schema(LibrarianHealthActorsItem::Matcher, matcher),
        holds_to_a_schema(LibrarianHealthActorsItem::Gatherer, gatherer),
    );
    matcher.and(gatherer)
}

async fn holds_to_a_schema(
    actor: LibrarianHealthActorsItem,
    model: &impl InferenceClient,
) -> Result<(), String> {
    let unknown =
        match tokio::time::timeout(INFERENCE_SCHEMA_TIMEOUT, model.holds_to_a_schema()).await {
            Ok(Ok(())) => return Ok(()),
            Ok(Err(InferenceError::StructuredUnsupported(unheld))) => {
                return Err(librarian_messages_boot_schema_unheld(
                    actor.as_str(),
                    model.model_id(),
                    &xynolog_logging::chain(&unheld),
                ));
            }
            Ok(Err(failed)) => xynolog_logging::chain(&failed),
            Err(_) => format!(
                "its provider did not say within {} ms",
                INFERENCE_SCHEMA_TIMEOUT.as_millis()
            ),
        };
    said::schema_unanswered(actor, model.model_id(), &unknown).write();
    Ok(())
}
