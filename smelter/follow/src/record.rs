//! What a Smelter reads of the record beside its events: the catalog of what
//! is not archived, a resource's description, and its annotations.
//!
//! It reads the catalog and a resource's description from the Archivist, over
//! the bus (protocol/contract/SMELTER.md § What it follows), and a resource's
//! annotations from the Archivist's own `GET /resources/{id}/annotations`, as
//! its service account: their number follows the document's, so they are no
//! bus read. It opens no file of the record. A resource's bytes are another
//! read, and no part of this (`xynolog_service::content`), and so is the
//! record read by position (`xynolog_service::follower`).

use std::sync::Arc;

use tokio_util::sync::CancellationToken;
use xynolog::bus::{Bus, reply_channels_for};
use xynolog::channels::{BrowseResourceRequested, BrowseResourcesRequested, Channel};
use xynolog::errors::RequestFailure;
use xynolog::resources::resource_entity_types;
use xynolog::types::{Annotation, BrowseResourceRequest, ResourceDescriptor, ResourceId};
use xynolog_service::archivist::{AnnotationReads, AnnotationsUnread};
use xynolog_service::catalog;

/// The replies to the operations a Smelter awaits: its stream names them.
pub fn read_replies() -> Vec<&'static str> {
    reply_channels_for(&[
        BrowseResourcesRequested::NAME,
        BrowseResourceRequested::NAME,
    ])
}

/// The record, as a Smelter reads it over the bus and from the Archivist.
pub struct Reads<C> {
    bus: Bus,
    annotations: Arc<C>,
    stopping: CancellationToken,
}

impl<C: AnnotationReads> Reads<C> {
    /// Once `stopping` is cancelled, a page of the catalog nobody answers is
    /// not asked for again.
    pub fn new(bus: Bus, annotations: Arc<C>, stopping: CancellationToken) -> Reads<C> {
        Reads {
            bus,
            annotations,
            stopping,
        }
    }

    pub fn bus(&self) -> &Bus {
        &self.bus
    }

    /// Every resource of the catalog that is not archived.
    pub async fn resources(&self) -> Result<Vec<ResourceDescriptor>, RequestFailure> {
        catalog::resources(&self.bus, &self.stopping, Some(false)).await
    }

    /// A resource's description, as the Archivist answers it now.
    pub async fn described(
        &self,
        resource_id: &ResourceId,
    ) -> Result<ResourceDescriptor, RequestFailure> {
        let asked = BrowseResourceRequest {
            resource_id: resource_id.clone(),
        };
        let answered = self
            .bus
            .request::<BrowseResourceRequested>(&asked, None)
            .await?;
        Ok(answered.response.resource)
    }

    /// A resource's entity types, as its description states them now. A read
    /// that fails is a failure: points written with no entity types would be
    /// found by a search that was to leave the resource out.
    pub async fn entity_types(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<String>, RequestFailure> {
        Ok(resource_entity_types(&self.described(resource_id).await?).to_vec())
    }

    /// Whether a resource is archived, as its description states it now: one
    /// that is, is no resource of the catalog.
    pub async fn archived(&self, resource_id: &ResourceId) -> Result<bool, RequestFailure> {
        Ok(self.described(resource_id).await?.archived == Some(true))
    }

    /// A resource's annotations, as the record's view holds them.
    pub async fn annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, AnnotationsUnread> {
        Ok(self
            .annotations
            .read_annotations(resource_id)
            .await?
            .annotations)
    }
}
