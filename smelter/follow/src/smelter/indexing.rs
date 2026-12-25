//! A resource's points and its anchored text: made from its bytes, restamped, and
//! taken out.

use serde_json::json;
use sha2::{Digest, Sha256};
use xynolog::channels;
use xynolog::media_types::{TextSource, text_source_of, yields_geometry_of};
use xynolog::resources::{decode_representation, primary_representation, resource_entity_types};
use xynolog::types::{
    Envelope, ExtractionDeclinedReason, ExtractionMethod, ExtractionOutcome, ResourceDescriptor,
    ResourceId, SmeltSettled, SmeltSettledOutcome, SmeltSettledReason,
};
use xynolog_observability::telemetry::resident_bytes;
use xynolog_service::content::{Content, ContentReads, ContentUnread};
use xynolog_text::chunk_text;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{EmbeddingChunk, VectorStore};

use super::concluded::Concluded;
use super::{Declined, Inner, Kit, Unindexed};
use crate::anchored::AnchoredTexts;
use crate::failed::Failed;
use crate::said;

/// What reading a resource's bytes came to.
enum Read {
    /// Its text, the checksum of the bytes it came from, what those bytes
    /// were read as, and whether it was read from pixels.
    Text {
        text: String,
        checksum: String,
        content_type: String,
        machine_read: bool,
    },
    /// Bytes that were read and give no text to index, and why.
    Declined(Declined),
    /// Bytes that could not be read. Nothing is known of them, so nothing is
    /// decided.
    Unread(ContentUnread),
    /// A PDF's bytes, read outside a PDF turn: the description said they were
    /// not, and they were replaced since.
    OutsideTurn,
}

/// What setting out to index a resource came to.
pub(super) enum Indexing {
    Done,
    /// It was not indexed, and why.
    Concluded(Concluded),
    /// It is archived. An archived resource has no points, and nothing of it
    /// is read or decided.
    Archived,
}

impl<K: Kit> Inner<K> {
    /// Make a resource's points from its bytes as they are now, and signal
    /// the decision.
    ///
    /// Every chunk is embedded before any point is written, so a resource
    /// whose chunks could not all be embedded keeps the points it had. A PDF
    /// is indexed in a PDF turn, from reading its bytes to writing its
    /// points. A read of its description that fails is a failure: points
    /// written with no entity types would be found by a search that was to
    /// leave the resource out.
    pub(super) async fn index_resource(&self, resource: &ResourceId) -> Result<Indexing, Failed> {
        let described = self.reads.described(resource).await?;
        if described.archived == Some(true) {
            return Ok(Indexing::Archived);
        }
        if a_pdf(&described) {
            let _turn = self.pdf_turn().await?;
            let read = self.text_of(resource, true).await?;
            return self.indexed(resource, &described, read).await;
        }
        match self.text_of(resource, false).await? {
            Read::OutsideTurn => {
                let _turn = self.pdf_turn().await?;
                let read = self.text_of(resource, true).await?;
                self.indexed(resource, &described, read).await
            }
            read => self.indexed(resource, &described, read).await,
        }
    }

    async fn pdf_turn(&self) -> Result<tokio::sync::SemaphorePermit<'_>, Failed> {
        self.pdf_turns.acquire().await.map_err(|_| Failed::Stopping)
    }

    /// Index a resource whose description is `described` from what reading
    /// its bytes came to.
    async fn indexed(
        &self,
        resource: &ResourceId,
        described: &ResourceDescriptor,
        read: Read,
    ) -> Result<Indexing, Failed> {
        let (text, checksum, content_type, machine_read) = match read {
            Read::Text {
                text,
                checksum,
                content_type,
                machine_read,
            } => (text, checksum, content_type, machine_read),
            Read::Declined(declined) => {
                return self
                    .conclude(resource, Unindexed::Declined(declined))
                    .await
                    .map(Indexing::Concluded);
            }
            Read::Unread(unread) => {
                return self
                    .conclude(resource, Unindexed::Unread(unread))
                    .await
                    .map(Indexing::Concluded);
            }
            Read::OutsideTurn => {
                unreachable!("bytes read in a PDF turn are never read outside one")
            }
        };
        let chunks = chunk_text(&text, &self.chunking);
        let types = resource_entity_types(described).to_vec();
        let embeddings = self.embedded(&chunks).await?;
        let points: Vec<EmbeddingChunk> = chunks
            .into_iter()
            .zip(embeddings)
            .enumerate()
            .map(|(index, (text, embedding))| EmbeddingChunk {
                chunk_index: u32::try_from(index)
                    .expect("a resource's chunks are counted in a u32"),
                text,
                embedding,
            })
            .collect();
        self.index
            .upsert_resource_vectors(
                resource,
                &points,
                &checksum,
                &content_type,
                &types,
                machine_read,
            )
            .await?;
        self.settle(SmeltSettled {
            resource_id: resource.clone(),
            content_checksum: checksum,
            outcome: SmeltSettledOutcome::Indexed,
            reason: None,
        })
        .await;
        xynolog_logging::info(
            "Indexed resource",
            json!({"resourceId": resource.as_str(), "chunks": points.len(), "residentBytes": resident_bytes()}),
        );
        Ok(Indexing::Done)
    }

    /// The vectors of `texts`, one for each, in their order.
    pub(super) async fn embedded(&self, texts: &[String]) -> Result<Vec<Vec<f64>>, Failed> {
        let embeddings = self.provider.embed_documents(texts).await?;
        if embeddings.len() != texts.len() {
            return Err(Failed::Vectors {
                texts: texts.len(),
                vectors: embeddings.len(),
            });
        }
        Ok(embeddings)
    }

    /// A resource's text, from its bytes as they are stored now; or why there
    /// is none to index.
    ///
    /// The bytes are read and their checksum taken before anything is
    /// decided, so whatever is decided is said of those bytes. The content
    /// type says where the text comes from: decoded from the bytes, derived
    /// from a PDF, or nowhere. A PDF's bytes read outside a PDF turn are let
    /// go of, and that is answered: they are read again in the turn.
    async fn text_of(&self, resource: &ResourceId, in_turn: bool) -> Result<Read, Failed> {
        let Content { data, content_type } = match self.archivist.read(resource).await {
            Ok(content) => content,
            Err(unread) => return Ok(Read::Unread(unread)),
        };
        let checksum = checksum_of(&data);
        let declined = |reason| {
            Read::Declined(Declined {
                checksum: checksum.clone(),
                content_type: content_type.clone(),
                reason,
            })
        };
        let (text, machine_read) = match text_source_of(&content_type) {
            TextSource::None => return Ok(declined(SmeltSettledReason::NoExtractor)),
            TextSource::Decode => (
                decode_representation(&data, &content_type).map_err(Failed::Undecoded)?,
                false,
            ),
            TextSource::PdfTextLayer => {
                if !in_turn {
                    return Ok(Read::OutsideTurn);
                }
                match self.derived(resource, &checksum, data).await? {
                    ExtractionOutcome::ExtractionDeclined(refused) => {
                        return Ok(declined(settled_reason(refused.declined)));
                    }
                    ExtractionOutcome::ExtractedText(derived) => {
                        if let Some(confidence) = derived
                            .ocr_confidence
                            .as_ref()
                            .filter(|confidence| confidence.low_confidence_words > 0)
                        {
                            // How well the pixels were read, which no reader of the index can work out again.
                            xynolog_logging::info(
                                "OCR read words it was unsure of",
                                json!({
                                    "resourceId": resource.as_str(),
                                    "contentType": content_type,
                                    "mean": confidence.mean,
                                    "lowConfidenceWords": confidence.low_confidence_words,
                                    "totalWords": confidence.total_words,
                                }),
                            );
                        }
                        if let Some(unread) = derived
                            .unread_pages
                            .as_ref()
                            .filter(|pages| !pages.is_empty())
                        {
                            // The resource is indexed, and a search cannot see these pages.
                            xynolog_logging::info(
                                "Partial extraction coverage",
                                json!({
                                    "resourceId": resource.as_str(),
                                    "contentType": content_type,
                                    "unreadPages": unread,
                                }),
                            );
                        }
                        (derived.text, derived.method == ExtractionMethod::Ocr)
                    }
                }
            }
        };
        if text.trim().is_empty() {
            return Ok(declined(SmeltSettledReason::Empty));
        }
        Ok(Read::Text {
            text,
            checksum,
            content_type,
            machine_read,
        })
    }

    /// What deriving a PDF's text comes to, for a resource's bytes of this
    /// checksum: the stored outcome, or derived and stored. Bytes whose
    /// outcome is stored are not derived again, a decline no more than a
    /// text. An outcome that cannot be stored is still the outcome: the entry
    /// is found missing when the Smelter next starts.
    async fn derived(
        &self,
        resource: &ResourceId,
        checksum: &str,
        data: Vec<u8>,
    ) -> Result<ExtractionOutcome, Failed> {
        if let Some(held) = self.anchored.read(resource, checksum).await {
            return Ok(held);
        }
        let outcome = self.extractor.extract(data).await?;
        if let Err(unkept) = self.anchored.write(resource, checksum, &outcome).await {
            xynolog_logging::warn(
                "An anchored-text entry could not be written",
                json!({"resourceId": resource.as_str(), "contentChecksum": checksum, "error": unkept.to_string()}),
            );
        }
        Ok(outcome)
    }

    /// Signal a decision on `smelt:settled`. A signal that cannot be sent
    /// undoes nothing: whoever waits is left to the end of its own wait.
    pub(super) async fn settle(&self, settled: SmeltSettled) {
        let sent = self
            .reads
            .bus()
            .emit::<channels::SmeltSettled>(&settled, Envelope::default())
            .await;
        if let Err(unsent) = sent {
            xynolog_logging::warn(
                "Failed to emit smelt:settled",
                json!({
                    "resourceId": settled.resource_id.as_str(),
                    "outcome": settled.outcome.as_str(),
                    "error": said::words_of(&unsent),
                }),
            );
        }
    }

    /// Rewrite the entity types on a resource's points to the resource's
    /// entity types as they now are. Nothing is embedded.
    pub(super) async fn restamp(&self, resource: &ResourceId) -> Result<(), Failed> {
        let types = self.reads.entity_types(resource).await?;
        self.index
            .update_resource_entity_types(resource, &types)
            .await?;
        xynolog_logging::info(
            "Restamped resource entity types",
            json!({"resourceId": resource.as_str(), "entityTypes": types}),
        );
        Ok(())
    }

    /// Take out the points of a resource that is none of the catalog's
    /// resources with text, or what is remembered of its decline.
    pub(super) async fn purge(&self, resource: &ResourceId) -> Result<(), Failed> {
        self.index.delete_resource_vectors(resource).await?;
        xynolog_logging::info(
            "Reconcile deleted orphan resource vectors",
            json!({"resourceId": resource.as_str()}),
        );
        Ok(())
    }

    /// Derive a resource's anchored text where the store has no entry for
    /// its bytes, and store it.
    ///
    /// The entry is filed under the checksum of the bytes read here, and not
    /// under the one the catalog stated: bytes that changed since are
    /// described by the entry they get. Nothing is embedded, the index is not
    /// touched and nothing is signalled. An entry that is there is kept.
    ///
    /// Fails where the bytes cannot be read and where the entry cannot be
    /// written: here the entry is the work, so a rebuild that could not store
    /// one says so. It is done in a PDF turn: what is re-anchored is a PDF as
    /// the catalog states it, or a resource a rebuild named, which holds the
    /// turn for as long as it takes to find it has no PDF.
    pub(super) async fn reanchor(&self, resource: &ResourceId) -> Result<(), Failed> {
        let _turn = self.pdf_turn().await?;
        let content = self.archivist.read(resource).await?;
        if !yields_geometry_of(&content.content_type) {
            // Planned from what the catalog said, which the bytes no longer are: there is nothing to derive.
            xynolog_logging::info(
                "Re-anchor found no text with places on a page",
                json!({"resourceId": resource.as_str(), "contentType": content.content_type}),
            );
            return Ok(());
        }
        let checksum = checksum_of(&content.data);
        if self.anchored.read(resource, &checksum).await.is_some() {
            return Ok(());
        }
        let outcome = self.extractor.extract(content.data).await?;
        self.anchored.write(resource, &checksum, &outcome).await?;
        let kind = match outcome {
            ExtractionOutcome::ExtractedText(_) => "extracted",
            ExtractionOutcome::ExtractionDeclined(_) => "declined",
        };
        xynolog_logging::info(
            "Re-anchored resource",
            json!({
                "resourceId": resource.as_str(),
                "contentChecksum": checksum,
                "outcome": kind,
                "residentBytes": resident_bytes(),
            }),
        );
        Ok(())
    }
}

/// The checksum of some bytes, as the Archivist writes one: their SHA-256, in
/// lower-case hex. The one place a checksum is worked out.
fn checksum_of(data: &[u8]) -> String {
    Sha256::digest(data)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// Whether a resource's description says its bytes are a PDF's: whether it
/// is indexed in a PDF turn.
fn a_pdf(described: &ResourceDescriptor) -> bool {
    primary_representation(described).is_some_and(|representation| {
        text_source_of(&representation.media_type) == TextSource::PdfTextLayer
    })
}

/// The reason a decline of a PDF's extraction is signalled with: the same
/// word, in the type `smelt:settled` carries.
fn settled_reason(declined: ExtractionDeclinedReason) -> SmeltSettledReason {
    match declined {
        ExtractionDeclinedReason::NoTextLayer => SmeltSettledReason::NoTextLayer,
        ExtractionDeclinedReason::Encrypted => SmeltSettledReason::Encrypted,
        ExtractionDeclinedReason::Corrupt => SmeltSettledReason::Corrupt,
        ExtractionDeclinedReason::TooLarge => SmeltSettledReason::TooLarge,
    }
}
