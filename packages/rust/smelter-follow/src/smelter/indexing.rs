//! A resource's points: made from its text, restamped, and taken out.

use serde_json::json;
use sha2::{Digest, Sha256};
use xynolog::anchored_text::unpack_anchored_text;
use xynolog::channels;
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::resources::{decode_representation, resource_entity_types};
use xynolog::types::{
    Envelope, ExtractionDeclinedReason, ExtractionMethod, ExtractionOutcome, ResourceDescriptor,
    ResourceId, SmeltSettled, SmeltSettledOutcome, SmeltSettledReason,
};
use xynolog_observability::telemetry::resident_bytes;
use xynolog_service::content::{Content, ContentReads, ContentUnread};
use xynolog_text::chunk_text;
use xynolog_vectors::embedding::EmbeddingProvider;
use xynolog_vectors::store::{EmbeddingChunk, ResourcePayload, VectorReader, VectorStore};

use super::concluded::Concluded;
use super::{Declined, Inner, Kit, Source, Unindexed};
use crate::failed::Failed;
use crate::reconcile::{Embeddable, Text, embeddable};
use crate::said;

/// What reading a resource's text came to.
enum Read {
    /// Its text, what that was read from, and whether it was read from
    /// pixels.
    Text {
        text: String,
        source: Source,
        machine_read: bool,
    },
    /// Bytes that were read and give no text to index, and why.
    Declined(Declined),
    /// Its text is derived, and it has no anchored text of the bytes it has.
    NoText,
    /// Bytes that could not be read. Nothing is known of them, so nothing is
    /// decided.
    Unread(ContentUnread),
    /// The bytes are not the ones its description says: the resource changed
    /// in between.
    Changed(ContentUnread),
}

/// What setting out to index a resource came to.
pub(super) enum Indexing {
    Done,
    /// It was not indexed, and why.
    Concluded(Concluded),
    /// Its text is derived, and nobody has added one of the bytes it has.
    /// Nothing is decided, and what the index holds of it stays.
    NoText,
    /// It is archived. An archived resource has no points, and nothing of it
    /// is read or decided.
    Archived,
}

impl<K: Kit> Inner<K> {
    /// Make a resource's points from its text as it is now, and signal the
    /// decision.
    ///
    /// Every chunk is embedded before any point is written, so a resource
    /// whose chunks could not all be embedded keeps the points it had. A read
    /// of its description that fails is a failure: points written with no
    /// entity types would be found by a search that was to leave the resource
    /// out.
    pub(super) async fn index_resource(&self, resource: &ResourceId) -> Result<Indexing, Failed> {
        let described = self.reads.described(resource).await?;
        self.index_as(resource, described).await
    }

    /// The same, of a resource that was given a file which is its display or
    /// an anchored text; but one the index says was made from the text it has
    /// is left as it is, and nothing is signalled.
    pub(super) async fn index_added(&self, resource: &ResourceId) -> Result<(), Failed> {
        let described = self.reads.described(resource).await?;
        if let Some(catalog) = embeddable(&described)
            && self.is_indexed_as(resource, &catalog).await?
        {
            return Ok(());
        }
        self.index_as(resource, described).await.map(drop)
    }

    /// Whether the index says that the points of a resource, or its decline,
    /// were made from the text the resource has.
    async fn is_indexed_as(
        &self,
        resource: &ResourceId,
        catalog: &Embeddable,
    ) -> Result<bool, Failed> {
        if let Some(points) = self.index.get_resource_stamp(resource).await? {
            return Ok(catalog.is_of_its_text((&points).into()));
        }
        let declined = self.index.get_declined(resource).await?;
        Ok(declined.is_some_and(|declined| catalog.is_of_its_text((&declined).into())))
    }

    /// Index a resource whose description was `described` when it was asked
    /// for. Where the resource has changed since, it begins again from its
    /// description, once.
    async fn index_as(
        &self,
        resource: &ResourceId,
        mut described: ResourceDescriptor,
    ) -> Result<Indexing, Failed> {
        let mut began_again = false;
        loop {
            if described.archived == Some(true) {
                return Ok(Indexing::Archived);
            }
            match self.text_of(resource, &described).await? {
                Read::Changed(_) if !began_again => {
                    began_again = true;
                    described = self.reads.described(resource).await?;
                }
                read => return self.indexed(resource, &described, read).await,
            }
        }
    }

    /// Index a resource whose description is `described` from what reading
    /// its text came to.
    async fn indexed(
        &self,
        resource: &ResourceId,
        described: &ResourceDescriptor,
        read: Read,
    ) -> Result<Indexing, Failed> {
        let (text, source, machine_read) = match read {
            Read::Text {
                text,
                source,
                machine_read,
            } => (text, source, machine_read),
            Read::NoText => return Ok(Indexing::NoText),
            Read::Declined(declined) => {
                return self
                    .conclude(resource, Unindexed::Declined(declined))
                    .await
                    .map(Indexing::Concluded);
            }
            Read::Unread(unread) | Read::Changed(unread) => {
                return self
                    .conclude(resource, Unindexed::Unread(unread))
                    .await
                    .map(Indexing::Concluded);
            }
        };
        let chunks = chunk_text(&text, &self.chunking);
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
        let payload = ResourcePayload {
            content_checksum: source.checksum.clone(),
            anchored_text_checksum: source.anchored_text_checksum,
            media_type: source.media_type,
            entity_types: resource_entity_types(described).to_vec(),
            machine_read,
        };
        self.index
            .upsert_resource_vectors(resource, &points, &payload)
            .await?;
        self.settle(SmeltSettled {
            resource_id: resource.clone(),
            content_checksum: source.checksum,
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

    /// A resource's text, as it is stored now; or why there is none to index.
    /// Where its description says the text is derived, that is its anchored
    /// text, and the display's bytes are not read.
    async fn text_of(
        &self,
        resource: &ResourceId,
        described: &ResourceDescriptor,
    ) -> Result<Read, Failed> {
        match embeddable(described) {
            Some(Embeddable {
                checksum,
                media_type,
                text: Text::Derived(text),
                ..
            }) => Ok(match text {
                Some(text) => {
                    self.anchored_text(resource, checksum, media_type, text)
                        .await
                }
                None => Read::NoText,
            }),
            _ => self.decoded(resource).await,
        }
    }

    /// The text of a resource's display, decoded.
    ///
    /// The bytes are read and their checksum taken before anything is
    /// decided, so whatever is decided is said of those bytes, whatever the
    /// description says. The content type they come with says whether they are
    /// text.
    async fn decoded(&self, resource: &ResourceId) -> Result<Read, Failed> {
        let Content { data, content_type } = match self.archivist.read(resource, None).await {
            Ok(content) => content,
            Err(unread) => return Ok(Read::Unread(unread)),
        };
        let source = Source {
            checksum: checksum_of(&data),
            media_type: content_type,
            anchored_text_checksum: None,
        };
        Ok(match text_source_of(&source.media_type) {
            TextSource::None => Read::Declined(Declined {
                source,
                reason: SmeltSettledReason::NoExtractor,
            }),
            TextSource::Decode => {
                let text =
                    decode_representation(&data, &source.media_type).map_err(Failed::Undecoded)?;
                Read::of(text, source, false)
            }
            TextSource::Derived => Read::Changed(ContentUnread::Failed(format!(
                "the bytes of {resource} are {}, whose text is derived, and its description says another type",
                source.media_type
            ))),
        })
    }

    /// The anchored text of a resource, the one of checksum `text`, which was
    /// read from the display's bytes, of `checksum` and `media_type`. The
    /// file is taken where its bytes are that text's: a newer text of the
    /// same bytes is written over it before the record says so.
    async fn anchored_text(
        &self,
        resource: &ResourceId,
        checksum: String,
        media_type: String,
        text: String,
    ) -> Read {
        let data = match self.archivist.read(resource, Some(&text)).await {
            Ok(content) => content.data,
            Err(absent @ ContentUnread::Absent(_)) => return Read::Changed(absent),
            Err(unread) => return Read::Unread(unread),
        };
        if checksum_of(&data) != text {
            return Read::Changed(ContentUnread::Failed(format!(
                "the file read as the anchored text of {resource} is not the one of checksum {text}"
            )));
        }
        let source = Source {
            checksum,
            media_type,
            anchored_text_checksum: Some(text),
        };
        match unpack_anchored_text(&data) {
            Err(unread) => Read::Unread(ContentUnread::Failed(said::words_of(&unread))),
            Ok(ExtractionOutcome::ExtractionDeclined(refused)) => Read::Declined(Declined {
                source,
                reason: settled_reason(refused.declined),
            }),
            Ok(ExtractionOutcome::ExtractedText(read)) => {
                Read::of(read.text, source, read.method == ExtractionMethod::Ocr)
            }
        }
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
}

impl Read {
    /// A text that was read, or the decline of one that is nothing but white
    /// space.
    fn of(text: String, source: Source, machine_read: bool) -> Read {
        if text.trim().is_empty() {
            return Read::Declined(Declined {
                source,
                reason: SmeltSettledReason::Empty,
            });
        }
        Read::Text {
            text,
            source,
            machine_read,
        }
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

/// The reason a document that was declined is skipped for: the word its
/// anchored text has, in the type `smelt:settled` carries.
fn settled_reason(declined: ExtractionDeclinedReason) -> SmeltSettledReason {
    match declined {
        ExtractionDeclinedReason::NoTextLayer => SmeltSettledReason::NoTextLayer,
        ExtractionDeclinedReason::Encrypted => SmeltSettledReason::Encrypted,
        ExtractionDeclinedReason::Corrupt => SmeltSettledReason::Corrupt,
        ExtractionDeclinedReason::TooLarge => SmeltSettledReason::TooLarge,
        ExtractionDeclinedReason::LanguageNotTaken => SmeltSettledReason::LanguageNotTaken,
    }
}
