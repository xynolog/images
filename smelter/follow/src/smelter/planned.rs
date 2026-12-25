//! Planned work: the pieces a plan is done in, and each piece done in its turn,
//! looked at again where the record has moved since.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use futures::future::join_all;
use serde_json::json;
use xynolog::types::{Annotation, AnnotationId, ResourceId};
use xynolog_core::streams::StreamName;
use xynolog_vectors::store::AnnotationStamp;

use super::concluded::Concluded;
use super::indexing::Indexing;
use super::{Inner, Kit, WAVE};
use crate::failed::Failed;
use crate::reconcile::{Work, classify_embeddable, quotes_text};
use crate::said;

/// One piece of planned work: what it is about, and what it does. It is about
/// a resource, or an annotation whose point names no resource.
pub(super) enum Piece {
    Index(ResourceId),
    Restamp(ResourceId),
    Reanchor(ResourceId),
    Purge(ResourceId),
    IndexAnnotations(ResourceId, Vec<Annotation>),
    RestampAnnotations(ResourceId, Vec<AnnotationId>),
    /// The resource its point says it is on, where it names one.
    Unindex(Option<ResourceId>, AnnotationId),
}

impl Piece {
    /// Its kind, as the plan's table words it.
    fn kind(&self) -> &'static str {
        match self {
            Piece::Index(_) => "embed",
            Piece::Restamp(_) => "restamp",
            Piece::Reanchor(_) => "reanchor",
            Piece::Purge(_) => "purge",
            Piece::IndexAnnotations(..) => "embed-annotation",
            Piece::RestampAnnotations(..) => "restamp-annotation",
            Piece::Unindex(..) => "purge-annotation",
        }
    }

    /// The id of what it is about, and the log it takes its turn in the lane
    /// of: none where no log is there to order it against.
    fn about(&self) -> (String, Option<StreamName>) {
        match self {
            Piece::Index(resource)
            | Piece::Restamp(resource)
            | Piece::Reanchor(resource)
            | Piece::Purge(resource)
            | Piece::IndexAnnotations(resource, _)
            | Piece::RestampAnnotations(resource, _)
            | Piece::Unindex(Some(resource), _) => (
                resource.as_str().to_owned(),
                Some(StreamName::Resource(resource.clone())),
            ),
            Piece::Unindex(None, annotation) => (annotation.as_str().to_owned(), None),
        }
    }
}

/// What a piece of planned work came to.
pub(super) enum Came {
    Done,
    /// A resource it set out to index that was not.
    Concluded(Concluded),
    /// At its turn, the record no longer wanted it: it was not done.
    Unwanted,
    Failed,
}

impl<K: Kit> Inner<K> {
    /// Whether an event of this resource has been taken since the reconcile
    /// under way began to read. What was planned for a resource no event has
    /// been taken of is still what the record wants: an event taken later
    /// takes its turn after the piece, and mends what the piece did. What was
    /// planned for one an event has been taken of may be of a record that has
    /// moved.
    fn moved_since_planned(&self, resource: &ResourceId) -> bool {
        self.state()
            .moved
            .as_ref()
            .is_some_and(|moved| moved.contains(resource))
    }

    /// Say that a piece of planned work was not done, the record having moved
    /// since it was planned.
    fn unwanted(kind: &str, about: &str) -> Came {
        xynolog_logging::info(
            "Reconcile left planned work undone, which a later event made unwanted",
            json!({"kind": kind, "about": about}),
        );
        Came::Unwanted
    }

    /// Do one piece of planned work.
    async fn done(&self, piece: Piece) -> Result<Came, Failed> {
        let kind = piece.kind();
        match piece {
            Piece::Index(resource) => Ok(match self.index_resource(&resource).await? {
                Indexing::Done => Came::Done,
                Indexing::Concluded(concluded) => Came::Concluded(concluded),
                // Since it was planned.
                Indexing::Archived => Inner::<K>::unwanted(kind, resource.as_str()),
            }),
            Piece::Restamp(resource) => self.restamp(&resource).await.map(|()| Came::Done),
            Piece::Reanchor(resource) => self.reanchor(&resource).await.map(|()| Came::Done),
            Piece::Purge(resource) => {
                // Unless it has become one of the catalog's resources with text since.
                if self.moved_since_planned(&resource) {
                    let described = self.reads.described(&resource).await?;
                    if described.archived != Some(true)
                        && !classify_embeddable(std::slice::from_ref(&described)).is_empty()
                    {
                        return Ok(Inner::<K>::unwanted(kind, resource.as_str()));
                    }
                }
                self.purge(&resource).await.map(|()| Came::Done)
            }
            Piece::IndexAnnotations(resource, planned) => {
                // Those the record still has, on a resource it still lists.
                if !self.moved_since_planned(&resource) {
                    self.index_annotations(&resource, &planned).await?;
                    return Ok(Came::Done);
                }
                if self.reads.archived(&resource).await? {
                    return Ok(Inner::<K>::unwanted(kind, resource.as_str()));
                }
                let wanted: BTreeSet<&AnnotationId> =
                    planned.iter().map(|annotation| &annotation.id).collect();
                // Each as the record has it now, which is what an event that arrived since would have indexed.
                let still: Vec<Annotation> = self
                    .reads
                    .annotations(&resource)
                    .await?
                    .into_iter()
                    .filter(|annotation| wanted.contains(&annotation.id))
                    .collect();
                let kept: BTreeSet<&AnnotationId> =
                    still.iter().map(|annotation| &annotation.id).collect();
                for gone in wanted.difference(&kept) {
                    Inner::<K>::unwanted(kind, gone.as_str());
                }
                self.index_annotations(&resource, &still).await?;
                Ok(Came::Done)
            }
            Piece::RestampAnnotations(resource, rewritten) => self
                .restamp_annotations(&resource, &rewritten)
                .await
                .map(|()| Came::Done),
            Piece::Unindex(on, annotation) => {
                // Unless the catalog has it since.
                if let Some(resource) = on.as_ref()
                    && self.moved_since_planned(resource)
                    && self.quoting_on(resource, &annotation).await?
                {
                    return Ok(Inner::<K>::unwanted(kind, annotation.as_str()));
                }
                self.unindex_annotation(&annotation)
                    .await
                    .map(|()| Came::Done)
            }
        }
    }

    /// Whether a resource of the catalog has this annotation now, quoting
    /// text: whether the annotation is to have a point.
    async fn quoting_on(
        &self,
        resource: &ResourceId,
        annotation: &AnnotationId,
    ) -> Result<bool, Failed> {
        if self.reads.archived(resource).await? {
            return Ok(false);
        }
        Ok(self
            .reads
            .annotations(resource)
            .await?
            .iter()
            .any(|held| held.id == *annotation && quotes_text(held)))
    }

    /// Do planned work, at most `WAVE` pieces at a time, each in its turn,
    /// and answer what each came to, in their order. One plan's work is done
    /// at a time: a rebuild that is commanded while a reconcile's work is
    /// being done waits for it, and the other way about.
    pub(super) async fn drain(self: &Arc<Self>, pieces: Vec<Piece>) -> Vec<Came> {
        let _alone = self.draining.lock().await;
        let mut came = Vec::with_capacity(pieces.len());
        let mut pieces = pieces.into_iter().peekable();
        while pieces.peek().is_some() {
            let wave: Vec<Piece> = pieces.by_ref().take(WAVE).collect();
            came.extend(join_all(wave.into_iter().map(|piece| self.do_piece(piece))).await);
        }
        came
    }

    /// Do one piece of planned work, in its resource's lane, among the
    /// resource's runs, where it is about one. One that fails is logged and
    /// answered as failed.
    async fn do_piece(self: &Arc<Self>, piece: Piece) -> Came {
        let kind = piece.kind();
        let (about, log) = piece.about();
        let done = match log {
            Some(log) => {
                let smelter = self.clone();
                self.following
                    .in_turn(&log, async move { smelter.done(piece).await })
                    .await
                    .unwrap_or(Err(Failed::Stopping))
            }
            None => self.done(piece).await,
        };
        match done {
            Ok(came) => came,
            Err(failure) => {
                let mut said =
                    json!({"kind": kind, "about": about, "error": said::words_of(&failure)});
                if let Failed::Embedding(xynolog_vectors::embedding::EmbeddingError::Provider(
                    refused,
                )) = &failure
                {
                    said["provider"] = json!(refused.provider);
                    said["model"] = json!(refused.model);
                    said["status"] = json!(refused.status);
                }
                xynolog_logging::error("Smelter failed to do planned work", said);
                Came::Failed
            }
        }
    }
}

/// The pieces a plan is done in, in the plan's order. `points` is what the
/// index said of each annotation's point when the plan was made.
///
/// Each item is a piece, but for the annotations of one resource that are
/// indexed, and those whose entity types are rewritten: each of the two is
/// one piece, where the first of them was planned. The quotes are then
/// embedded in one batch, and the Archivist is asked once.
pub(super) fn pieces_of(
    work: &[Work],
    points: &BTreeMap<AnnotationId, AnnotationStamp>,
) -> Vec<Piece> {
    let mut pieces: Vec<Piece> = Vec::new();
    let mut indexing: BTreeMap<ResourceId, usize> = BTreeMap::new();
    let mut restamping: BTreeMap<ResourceId, usize> = BTreeMap::new();
    for item in work {
        match item {
            Work::Embed(resource) => pieces.push(Piece::Index(resource.clone())),
            Work::Restamp(resource) => pieces.push(Piece::Restamp(resource.clone())),
            Work::Reanchor(resource) => pieces.push(Piece::Reanchor(resource.clone())),
            Work::Purge(resource) => pieces.push(Piece::Purge(resource.clone())),
            Work::EmbedAnnotation {
                resource,
                annotation,
            } => {
                let at = *indexing.entry(resource.clone()).or_insert_with(|| {
                    pieces.push(Piece::IndexAnnotations(resource.clone(), Vec::new()));
                    pieces.len() - 1
                });
                if let Piece::IndexAnnotations(_, planned) = &mut pieces[at] {
                    planned.push((**annotation).clone());
                }
            }
            Work::RestampAnnotation {
                resource,
                annotation,
            } => {
                let at = *restamping.entry(resource.clone()).or_insert_with(|| {
                    pieces.push(Piece::RestampAnnotations(resource.clone(), Vec::new()));
                    pieces.len() - 1
                });
                if let Piece::RestampAnnotations(_, rewritten) = &mut pieces[at] {
                    rewritten.push(annotation.clone());
                }
            }
            Work::PurgeAnnotation(gone) => {
                // It takes its turn among the events of the resource its point says it is on.
                let on = points.get(gone).and_then(|point| point.resource_id.clone());
                pieces.push(Piece::Unindex(on, gone.clone()));
            }
        }
    }
    pieces
}
