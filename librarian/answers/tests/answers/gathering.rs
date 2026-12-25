//! What one gather is handed, for a test: a double of each thing it reads
//! by. The graph around the resource is built, and the lists are read off
//! it, by the crate's own code.

use std::time::Duration;

use serde_json::{Value, json};
use xynolog::types::{
    Annotation, GatherAnnotationRequest, GatherResourceRequest, GatheredContext,
    ResourceDescriptor, SmeltSettledOutcome,
};
use xynolog_graph::store::{EntityTypeCount, GraphConnection};
use xynolog_librarian_answers::gathering::{Sources, Ungathered};
use xynolog_librarian_answers::reads::{Described, Projection};
use xynolog_librarian_answers::{annotation_gather, resource_gather};
use xynolog_service::content::Content;

use crate::doubles::{
    Anchored, Around, ById, Counted, Embedding, Graph, HeldRecord, Index, Model, Served, Signal,
    Smelt, Weave, described, id,
};
use crate::table::{read, wire};

/// The settle bound a test's gather is handed.
pub const SETTLE: Duration = Duration::from_secs(15);

/// A resource whose description says where its bytes, a plain text, are
/// stored, and what their checksum is, with `more` of its members.
pub fn stored(resource: &str, name: &str, more: Value) -> ResourceDescriptor {
    let mut stated = json!({
        "name": name,
        "representations": [{
            "rel": "display", "mediaType": "text/plain",
            "storageUri": format!("file://{resource}"),
            "checksum": checksum(resource),
        }],
    });
    for (member, value) in more.as_object().expect("more members are an object") {
        stated[member] = value.clone();
    }
    described(resource, stated)
}

pub fn checksum(resource: &str) -> String {
    format!("sum-of-{resource}")
}

/// A body item that links to a resource.
pub fn link(to: &str) -> Value {
    json!({"type": "SpecificResource", "source": to, "purpose": "linking"})
}

/// A body item that tags with an entity type.
pub fn tag(value: &str) -> Value {
    json!({"type": "TextualBody", "value": value, "purpose": "tagging"})
}

pub struct World {
    pub record: HeldRecord,
    pub content: Served,
    pub anchored: Anchored,
    pub graph: Graph,
    pub weave: Weave,
    pub index: Index,
    pub embedding: Embedding,
    pub smelt: Smelt,
    pub model: Model,
    pub degraded: Counted<Projection>,
}

impl World {
    /// A world that holds nothing. The index finds nothing alike and has no
    /// points of any resource, the Smelter is signalled to have skipped what
    /// it is asked of, and the model answers a text with the empty text.
    pub fn empty() -> World {
        World {
            record: HeldRecord::default(),
            content: Served::default(),
            anchored: Anchored::default(),
            graph: Graph {
                entity_types: Some(Vec::new()),
                ..Graph::default()
            },
            weave: Weave::of(Signal::Applied),
            index: Index {
                annotations: Some(Ok(Vec::new())),
                alike: vec![Ok(Vec::new())],
                stamp: Some(Ok(None)),
                declined: Some(Ok(None)),
                ..Index::default()
            },
            embedding: Embedding::of(Some(vec![1.0])),
            smelt: Smelt {
                settled: Some(Ok(Some(SmeltSettledOutcome::Skipped))),
                ..Smelt::default()
            },
            model: Model {
                texts: vec![Some("")],
                ..Model::of(None)
            },
            degraded: Counted::default(),
        }
    }

    /// The record holds a resource.
    pub fn records(&mut self, resource: &ResourceDescriptor) {
        self.record.held.insert(
            resource.id.clone(),
            Described {
                resource: resource.clone(),
                last_sequence: 1,
            },
        );
    }

    /// The record holds an annotation on a resource, and the graph does.
    pub fn annotates(&mut self, on: &str, annotation: &Annotation) {
        self.record.annotations.push((id(on), annotation.clone()));
        self.around(on).annotations.push(annotation.clone());
    }

    /// The graph holds a resource, linked to each of `to`.
    pub fn connects(&mut self, resource: &ResourceDescriptor, to: &[&ResourceDescriptor]) {
        let held = ById::Holds(Box::new(resource.clone()));
        self.graph.by_id.insert(resource.id.clone(), held);
        self.around(resource.id.as_str()).connections = to
            .iter()
            .map(|target| GraphConnection {
                target_resource: (*target).clone(),
                annotations: Vec::new(),
                bidirectional: false,
            })
            .collect();
    }

    pub fn around(&mut self, resource: &str) -> &mut Around {
        self.graph.around.entry(id(resource)).or_default()
    }

    /// The bytes of a resource are a text.
    pub fn says(&mut self, resource: &str, text: &str) {
        self.content.held.insert(
            id(resource),
            Content {
                data: text.as_bytes().to_vec(),
                content_type: "text/plain".to_owned(),
            },
        );
    }

    pub fn counts(&mut self, entity_types: &[(&str, u64)]) {
        let counts = entity_types
            .iter()
            .map(|(entity_type, count)| EntityTypeCount {
                entity_type: (*entity_type).to_owned(),
                count: *count,
            });
        self.graph.entity_types = Some(counts.collect());
    }

    pub fn sources(
        &self,
    ) -> Sources<'_, HeldRecord, Served, Anchored, Graph, Weave, Index, Model, Counted<Projection>>
    {
        Sources {
            record: &self.record,
            content: &self.content,
            anchored: &self.anchored,
            graph: &self.graph,
            weave: &self.weave,
            vectors: &self.index,
            model: &self.model,
            degraded: &self.degraded,
        }
    }

    pub async fn around_annotation(
        &self,
        request: &GatherAnnotationRequest,
    ) -> Result<GatheredContext, Ungathered> {
        let sources = self.sources();
        sent(annotation_gather::gather(
            request,
            &sources,
            &self.embedding,
        ))
        .await
    }

    /// The context around a resource, by the options a request states.
    pub async fn around_resource(
        &self,
        resource: &str,
        options: Value,
    ) -> Result<GatheredContext, Ungathered> {
        let request: GatherResourceRequest =
            serde_json::from_value(json!({"resourceId": resource, "options": options}))
                .expect("a test states a request's members");
        let sources = self.sources();
        sent(resource_gather::gather(
            &request,
            &sources,
            &self.smelt,
            SETTLE,
        ))
        .await
    }

    /// That nothing was read.
    pub fn unasked(&self) {
        assert!(self.record.asked.all().is_empty());
        assert!(self.content.asked.all().is_empty());
        assert!(self.graph.read.all().is_empty());
        assert!(self.index.asked_alike.all().is_empty());
        assert!(self.model.asked.all().is_empty());
    }

    pub fn read_bytes_of(&self) -> Vec<String> {
        let asked = self.content.asked.all();
        asked.iter().map(ToString::to_string).collect()
    }
}

/// A gather a service may run on any thread of its own.
fn sent<F: Future + Send>(gather: F) -> F {
    gather
}

/// What a gather answered, as the bus carries it: a member that is absent is
/// seen to be.
pub fn said(gathered: Result<GatheredContext, Ungathered>) -> Value {
    let said = wire(&gathered.expect("the gather is answered"));
    // The bus could carry it.
    read::<GatheredContext>(&said);
    said
}

/// The ids of a graph's nodes, in order.
pub fn nodes(said: &Value) -> Vec<&str> {
    said["graph"]["nodes"]
        .as_array()
        .expect("a graph has nodes")
        .iter()
        .map(|node| node["id"].as_str().expect("a node has an id"))
        .collect()
}
