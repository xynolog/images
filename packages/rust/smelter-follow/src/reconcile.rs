//! The work a Smelter plans when it starts: what its index holds, held to what
//! the catalog says it should.
//!
//! Protocol's `specs/src/smelter/reconcile-cases.json` is the rule, and
//! protocol/contract/SMELTER.md § Reconcile says it in prose;
//! `tests/reconcile_cases.rs` holds this to it. A plan is worked out from
//! what it is handed and from nothing else: it reads nothing, waits on
//! nothing and logs nothing. The reads are the Smelter's, and so is doing
//! the work.
//!
//! **A checksum is compared as it is written.** The checksums on a resource's
//! points, and those the catalog states for its display and for its anchored
//! text, are each the SHA-256 of the bytes, in lower-case hex and with
//! nothing before it: the Archivist writes that, and so does the Smelter. A
//! plan compares them as text.
//!
//! **So is a media type.** A resource's points state the media type its
//! bytes were read as, which is the one the Archivist answered them with: the
//! catalog's, as it is written, with whatever parameters it states. The same
//! bytes read as another type are another text, so a plan compares the two
//! as text.
//!
//! **A decline is remembered.** A resource whose bytes gave no text has no
//! points, and the index remembers which bytes those were, what they were
//! read as, and which anchored text said so. A plan does not set out to index
//! such a resource again while the catalog states the same of it.
//!
//! **A resource whose text is derived and that has none is left as it is.**
//! There is nothing to index until somebody adds a text of its present bytes.
//! What the index holds of it stays, whatever that was made from.
//!
//! **Entity types are compared as sets:** in no order, and a type stated
//! twice is stated once. A resource's are compared, and so are those of an
//! annotation that has a point.
//!
//! **An annotation quotes text when its quote has a character that is not
//! white space**, and white space is Unicode's White_Space property
//! (`char::is_whitespace`).

use std::collections::{BTreeMap, BTreeSet};

use xynolog::anchored_text::anchored_text_checksum;
use xynolog::annotations::{annotation_exact_text, entity_types};
use xynolog::media_types::{TextSource, text_source_of};
use xynolog::resources::{primary_representation, resource_entity_types};
use xynolog::types::{Annotation, AnnotationId, ResourceDescriptor, ResourceId};
use xynolog_vectors::store::{AnnotationStamp, Declined, ResourceStamp};

/// Where the text of a resource is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Text {
    /// It is the display's bytes, decoded.
    Decoded,
    /// It is the anchored text of this checksum; `None` where the resource has
    /// none that was read from the bytes its display has now.
    Derived(Option<String>),
}

/// What the catalog says of a resource whose media type has text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embeddable {
    /// The checksum of its display.
    pub checksum: String,
    /// The media type of its display, as the catalog states it.
    pub media_type: String,
    pub text: Text,
    /// Its entity types, which its points are to carry.
    pub entity_types: BTreeSet<String>,
}

/// What the index says something of a resource's was made from, its points or
/// what is remembered of its decline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MadeFrom<'a> {
    pub checksum: Option<&'a str>,
    pub media_type: Option<&'a str>,
    pub anchored_text: Option<&'a str>,
}

impl<'a> From<&'a ResourceStamp> for MadeFrom<'a> {
    fn from(points: &'a ResourceStamp) -> MadeFrom<'a> {
        MadeFrom {
            checksum: points.content_checksum.as_deref(),
            media_type: points.media_type.as_deref(),
            anchored_text: points.anchored_text_checksum.as_deref(),
        }
    }
}

impl<'a> From<&'a Declined> for MadeFrom<'a> {
    fn from(declined: &'a Declined) -> MadeFrom<'a> {
        MadeFrom {
            checksum: Some(&declined.content_checksum),
            media_type: Some(&declined.media_type),
            anchored_text: declined.anchored_text_checksum.as_deref(),
        }
    }
}

impl Embeddable {
    /// Whether `made` is known to be of the text the resource has: of its
    /// bytes, read as its media type, and of its anchored text where its text
    /// is one.
    pub fn is_of_its_text(&self, made: MadeFrom<'_>) -> bool {
        made.checksum == Some(self.checksum.as_str())
            && made.media_type == Some(self.media_type.as_str())
            && match &self.text {
                Text::Decoded => true,
                Text::Derived(text) => text.is_some() && made.anchored_text == text.as_deref(),
            }
    }
}

/// One item of planned work.
#[derive(Debug, Clone, PartialEq)]
pub enum Work {
    /// Index a resource's text, in place of whatever points it has.
    Embed(ResourceId),
    /// Rewrite the entity types a resource's points carry. Nothing is
    /// embedded.
    Restamp(ResourceId),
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

/// What the index holds when a start reads it.
#[derive(Debug, Clone, Default)]
pub struct Held {
    /// The stamp of each resource the index holds points for.
    pub resources: BTreeMap<ResourceId, ResourceStamp>,
    /// What the index remembers of each resource it declined.
    pub declined: BTreeMap<ResourceId, Declined>,
    /// Each annotation the index holds a point for. A plan reads its entity
    /// types alone.
    pub annotations: BTreeMap<AnnotationId, AnnotationStamp>,
}

/// Whether an annotation quotes text: whether the text its target quotes has
/// a character that is not white space.
pub fn quotes_text(annotation: &Annotation) -> bool {
    !annotation_exact_text(annotation).trim().is_empty()
}

/// What the catalog says of a resource, where its media type has text. Whether
/// a type has text, and whether that is derived, is asked of the type
/// (`xynolog::media_types`), and which anchored text a resource has is the
/// rule every reader takes one by (`xynolog::anchored_text`). A resource with
/// no display has no media type, and so no text.
pub fn embeddable(resource: &ResourceDescriptor) -> Option<Embeddable> {
    let display = primary_representation(resource)?;
    let text = match text_source_of(&display.media_type) {
        TextSource::None => return None,
        TextSource::Decode => Text::Decoded,
        TextSource::Derived => {
            Text::Derived(anchored_text_checksum(resource).ok().map(str::to_owned))
        }
    };
    Some(Embeddable {
        checksum: display.checksum.clone(),
        media_type: display.media_type.clone(),
        text,
        entity_types: resource_entity_types(resource).iter().cloned().collect(),
    })
}

/// The resources whose media type has text, each with what the catalog says
/// of it.
pub fn classify_embeddable(resources: &[ResourceDescriptor]) -> BTreeMap<ResourceId, Embeddable> {
    resources
        .iter()
        .filter_map(|resource| Some((resource.id.clone(), embeddable(resource)?)))
        .collect()
}

/// The work that brings an index to what the catalog says, in an order it can
/// be done in.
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
        let points = held.resources.get(resource);
        let to_embed = match (&catalog.text, points) {
            (Text::Derived(None), _) => false,
            (_, None) => !held
                .declined
                .get(resource)
                .is_some_and(|declined| catalog.is_of_its_text(declined.into())),
            (_, Some(points)) => !catalog.is_of_its_text(points.into()),
        };
        if to_embed {
            // Indexing reads the entity types afresh too.
            work.push(Work::Embed(resource.clone()));
        } else if let Some(points) = points {
            // A tag changes no byte, so the checksums say nothing of it.
            let carried: BTreeSet<&String> = points.entity_types.iter().collect();
            if carried != catalog.entity_types.iter().collect() {
                work.push(Work::Restamp(resource.clone()));
            }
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
