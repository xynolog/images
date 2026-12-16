//! The work a Smelter plans when it starts: what its index and its
//! anchored-text store hold, held to what the catalog says they should.
//!
//! Protocol's `specs/src/smelter/reconcile-cases.json` is the rule, and
//! protocol/contract/SMELTER.md § Reconcile says it in prose;
//! `tests/reconcile_cases.rs` holds this to it. A plan is worked out from
//! what it is handed and from nothing else: it reads nothing, waits on
//! nothing and logs nothing. The reads are the Smelter's, and so is doing
//! the work.
//!
//! **A checksum is compared as it is written.** The checksum on a resource's
//! points, the key of an anchored-text entry and the checksum the catalog
//! states for a resource's first representation are each the SHA-256 of the
//! bytes, in lower-case hex and with nothing before it: the Archivist writes
//! that, and the Smelter writes the other two. A plan compares them as text.
//!
//! **So is a media type.** A resource's points state the media type its
//! bytes were read as, which is the one the Archivist answered them with: the
//! catalog's, as it is written, with whatever parameters it states. The same
//! bytes read as another type are another text, so a plan compares the two
//! as text.
//!
//! **A decline is remembered.** A resource whose bytes gave no text has no
//! points, and the index remembers which bytes those were and what they were
//! read as. A plan does not set out to index such a resource again while the
//! catalog states those bytes and that type of it.
//!
//! **Entity types are compared as sets:** in no order, and a type stated
//! twice is stated once. A resource's are compared, and so are those of an
//! annotation that has a point.
//!
//! **An annotation quotes text when its quote has a character that is not
//! white space**, and white space is Unicode's White_Space property
//! (`char::is_whitespace`).

use std::collections::{BTreeMap, BTreeSet};

use xynolog::annotations::{annotation_exact_text, entity_types};
use xynolog::media_types::{TextSource, text_source_of, yields_geometry_of};
use xynolog::resources::{primary_representation, resource_entity_types};
use xynolog::types::{Annotation, AnnotationId, ResourceDescriptor, ResourceId};
use xynolog_vectors::store::{AnnotationStamp, Declined, ResourceStamp};

/// What the catalog says of a resource whose media type has text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embeddable {
    /// The checksum of its first representation: of the bytes a Smelter
    /// would read. `None` where the catalog states none.
    pub checksum: Option<String>,
    /// The media type of its first representation, as the catalog states
    /// it: what a Smelter would read its bytes as.
    pub media_type: String,
    /// Its entity types, which its points are to carry.
    pub entity_types: BTreeSet<String>,
    /// Whether reading its text gives where each run of it is on a page:
    /// whether its bytes should have an anchored-text entry.
    pub yields_geometry: bool,
}

/// One item of planned work.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    /// Index a resource's text, in place of whatever points it has.
    Embed(ResourceId),
    /// Rewrite the entity types a resource's points carry. Nothing is
    /// embedded.
    Restamp(ResourceId),
    /// Derive a resource's anchored text again. Nothing is embedded, and the
    /// index is not touched.
    Reanchor(ResourceId),
    /// Take a resource's points out, and what is remembered of its decline.
    Purge(ResourceId),
    /// Index an annotation that quotes text, on a resource of the catalog.
    EmbedAnnotation {
        resource: ResourceId,
        annotation: Box<Annotation>,
    },
    /// Rewrite the entity types an annotation's point carries. Nothing is
    /// embedded.
    RestampAnnotation {
        resource: ResourceId,
        annotation: AnnotationId,
    },
    /// Take an annotation's point out. Which resource the annotation was on
    /// is no part of the plan: its point says so.
    PurgeAnnotation(AnnotationId),
}

/// What the index and the anchored-text store hold when a start reads them.
#[derive(Debug, Clone, Default)]
pub struct Held {
    /// The stamp of each resource the index holds points for.
    pub resources: BTreeMap<ResourceId, ResourceStamp>,
    /// What the index remembers of each resource it declined.
    pub declined: BTreeMap<ResourceId, Declined>,
    /// Each annotation the index holds a point for. A plan reads its entity
    /// types alone.
    pub annotations: BTreeMap<AnnotationId, AnnotationStamp>,
    /// The keys of the anchored-text store.
    pub anchored: BTreeSet<String>,
}

/// Whether an annotation quotes text: whether the text its target quotes has
/// a character that is not white space.
pub fn quotes_text(annotation: &Annotation) -> bool {
    !annotation_exact_text(annotation).trim().is_empty()
}

/// The resources whose media type has text, each with what the catalog says
/// of it. Whether a type has text, and whether reading it gives places on a
/// page, is asked of the type (`xynolog::media_types`). A resource with no
/// representation has no media type, and so no text.
pub fn classify_embeddable(resources: &[ResourceDescriptor]) -> BTreeMap<ResourceId, Embeddable> {
    resources
        .iter()
        .filter_map(|resource| {
            let representation = primary_representation(resource)?;
            let media_type = representation.media_type.as_str();
            if text_source_of(media_type) == TextSource::None {
                return None;
            }
            let embeddable = Embeddable {
                checksum: representation.checksum.clone(),
                media_type: media_type.to_owned(),
                entity_types: resource_entity_types(resource).iter().cloned().collect(),
                yields_geometry: yields_geometry_of(media_type),
            };
            Some((resource.id.clone(), embeddable))
        })
        .collect()
}

/// The work that brings an index and an anchored-text store to what the
/// catalog says, in an order it can be done in.
///
/// `embeddable` is `classify_embeddable`'s answer for the catalog's
/// resources, and `live` every annotation of every resource of the catalog,
/// with the resource it is on: of a resource whose media type has no text
/// too, and whether or not it quotes anything.
///
/// An `Embed` of a resource comes before every `EmbedAnnotation` on it: an
/// annotation's point takes the mark of text read from pixels from its
/// resource's points as they then are. The work is otherwise in no stated
/// order.
pub fn plan_reconcile(
    held: &Held,
    embeddable: &BTreeMap<ResourceId, Embeddable>,
    live: &[(ResourceId, Annotation)],
) -> Vec<Work> {
    // Whatever the index holds of a resource that is none of the catalog's with text is taken out: its
    // points, or what is remembered of its decline. An index holds one of the two, and each resource is
    // planned once.
    let held_resources: BTreeSet<&ResourceId> =
        held.resources.keys().chain(held.declined.keys()).collect();
    let mut work: Vec<Work> = held_resources
        .into_iter()
        .filter(|resource| !embeddable.contains_key(*resource))
        .map(|resource| Work::Purge(resource.clone()))
        .collect();

    for (resource, catalog) in embeddable {
        let unanchored =
            |checksum: &String| catalog.yields_geometry && !held.anchored.contains(checksum);
        let Some(indexed) = held.resources.get(resource) else {
            let remembered = held.declined.get(resource);
            let declined_as_stated = remembered.is_some_and(|remembered| {
                catalog.checksum.as_ref() == Some(&remembered.content_checksum)
                    && catalog.media_type == remembered.media_type
            });
            if !declined_as_stated {
                // No points, and no decline of the bytes and the type the catalog states. A catalog that
                // states no checksum does not say that the bytes are the ones that were declined.
                work.push(Work::Embed(resource.clone()));
            } else if catalog.checksum.as_ref().is_some_and(unanchored) {
                // Declined, and the store has lost what the document was declined by: that is derived
                // again.
                work.push(Work::Reanchor(resource.clone()));
            }
            continue;
        };
        if catalog
            .checksum
            .as_ref()
            .is_some_and(|checksum| indexed.content_checksum.as_ref() != Some(checksum))
        {
            // Points made from earlier bytes, or points that state no checksum at all. Indexing reads the
            // entity types afresh too.
            work.push(Work::Embed(resource.clone()));
            continue;
        }
        if indexed.media_type.as_ref() != Some(&catalog.media_type) {
            // The same bytes, read as another type or as none that is stated: another text.
            work.push(Work::Embed(resource.clone()));
            continue;
        }
        let carried: BTreeSet<&String> = indexed.entity_types.iter().collect();
        if carried != catalog.entity_types.iter().collect() {
            // A tag changes no byte, so the checksums say nothing of it.
            work.push(Work::Restamp(resource.clone()));
        }
        // Beside a restamp or alone: each mends its own half. A catalog that states no checksum does not
        // say whether the bytes changed, so nothing is derived again for it. The store is asked by the
        // checksum, which is what names the bytes, and not by the resource.
        if catalog.checksum.as_ref().is_some_and(unanchored) {
            work.push(Work::Reanchor(resource.clone()));
        }
    }

    let mut quoting: BTreeSet<&AnnotationId> = BTreeSet::new();
    for (resource, annotation) in live {
        if !quotes_text(annotation) {
            continue;
        }
        quoting.insert(&annotation.id);
        match held.annotations.get(&annotation.id) {
            None => work.push(Work::EmbedAnnotation {
                resource: resource.clone(),
                annotation: Box::new(annotation.clone()),
            }),
            Some(point) => {
                let carried: BTreeSet<&str> =
                    point.entity_types.iter().map(String::as_str).collect();
                let stated: BTreeSet<&str> = entity_types(annotation).into_iter().collect();
                if carried != stated {
                    // A body changes nothing an annotation quotes, so the point's vector is as it should
                    // be.
                    work.push(Work::RestampAnnotation {
                        resource: resource.clone(),
                        annotation: annotation.id.clone(),
                    });
                }
            }
        }
    }

    work.extend(
        held.annotations
            .keys()
            .filter(|annotation| !quoting.contains(annotation))
            .map(|annotation| Work::PurgeAnnotation(annotation.clone())),
    );
    work
}
