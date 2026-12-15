//! The work a start plans, held to Protocol's
//! `specs/src/smelter/reconcile-cases.json`.
//!
//! It is the table every Smelter runs, so that one index, one catalog and one
//! anchored-text store come to the same work whoever plans it. A case is run
//! through the two functions a reconcile plans with and through nothing else
//! of the Smelter: `classify_embeddable`, which asks what each catalog
//! resource's media type means, and `plan_reconcile`. There is no bus and no
//! store here, and none of the work is done.
//!
//! The table states a case's work as a set. Planned and stated work are
//! compared as lists in one order all the same, so that an item planned
//! twice does not pass for one. The one order the rule states is checked of
//! every plan as it was planned: no resource is indexed after an annotation
//! on it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xynolog::protocol_data::{
    SmelterReconcileCasesCasesItem as Case, SmelterReconcileCasesCatalogItem as Listed,
    SmelterReconcileCasesEmbed, SmelterReconcileCasesEmbedAnnotation,
    SmelterReconcileCasesEmbedAnnotationKind, SmelterReconcileCasesEmbedKind,
    SmelterReconcileCasesPurge, SmelterReconcileCasesPurgeAnnotation,
    SmelterReconcileCasesPurgeAnnotationKind, SmelterReconcileCasesPurgeKind,
    SmelterReconcileCasesReanchor, SmelterReconcileCasesReanchorKind, SmelterReconcileCasesRestamp,
    SmelterReconcileCasesRestampAnnotation, SmelterReconcileCasesRestampAnnotationKind,
    SmelterReconcileCasesRestampKind, SmelterReconcileCasesWorkItem as Stated,
    smelter_reconcile_cases,
};
use xynolog::types::{Annotation, AnnotationId, ResourceDescriptor, ResourceId};
use xynolog_smelter_follow::reconcile::{Held, Work, classify_embeddable, plan_reconcile};
use xynolog_vectors::store::{AnnotationStamp, Declined, ResourceStamp};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol")
}

fn resource(id: &str) -> ResourceId {
    ResourceId::new(id).expect("the table names resources by their ids")
}

fn annotation_id(id: &str) -> AnnotationId {
    AnnotationId::new(id).expect("the table names annotations by their ids")
}

/// A resource as the catalog answers one. One that has no media type has no
/// representation, and so no checksum.
fn described(
    id: &str,
    media_type: Option<&str>,
    checksum: Option<&str>,
    entity_types: &[String],
) -> ResourceDescriptor {
    let representations = match (media_type, checksum) {
        (None, None) => json!([]),
        (None, Some(_)) => {
            panic!("{id} states a checksum and no media type: a checksum is a representation's")
        }
        (Some(media_type), None) => json!([{"mediaType": media_type}]),
        (Some(media_type), Some(checksum)) => {
            json!([{"mediaType": media_type, "checksum": checksum}])
        }
    };
    serde_json::from_value(json!({
        "@context": "https://schema.org",
        "@id": id,
        "name": format!("Name of {id}"),
        "representations": representations,
        "entityTypes": entity_types,
    }))
    .unwrap_or_else(|unread| panic!("{id} is not read as a resource: {unread}"))
}

fn descriptor_of(listed: &Listed) -> ResourceDescriptor {
    described(
        &listed.id,
        listed.media_type.as_deref(),
        listed.checksum.as_deref(),
        &listed.entity_types,
    )
}

/// An annotation as the Archivist answers one, whose body states `tags` as
/// its entity types: it has no body where there are none. Its target quotes
/// `quote`.
fn annotation_on(resource: &str, annotation: &str, quote: &str, tags: &[String]) -> Annotation {
    let mut stated = json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": annotation,
        "motivation": "linking",
        "target": {"source": resource, "selector": {"type": "TextQuoteSelector", "exact": quote}},
        "created": "2020-03-04T05:06:07.000Z",
    });
    if !tags.is_empty() {
        let body: Vec<Value> = tags
            .iter()
            .map(|tag| json!({"type": "TextualBody", "value": tag, "purpose": "tagging"}))
            .collect();
        stated["body"] = json!(body);
    }
    serde_json::from_value(stated)
        .unwrap_or_else(|unread| panic!("{annotation} is not read as an annotation: {unread}"))
}

/// The plan of a case, from what a start hands it: the stamps as the index
/// lists them, the resources as the catalog answers them, and every
/// annotation of every resource of the catalog with the resource it is on.
fn plan_of(case: &Case) -> Vec<Work> {
    let held = Held {
        resources: case
            .index
            .resources
            .iter()
            .map(|held| {
                let stamp = ResourceStamp {
                    content_checksum: held.checksum.clone(),
                    media_type: held.media_type.clone(),
                    entity_types: held.entity_types.clone(),
                    machine_read: false,
                };
                (resource(&held.id), stamp)
            })
            .collect(),
        // The table states no reason: a plan reads none.
        declined: case
            .index
            .declined
            .iter()
            .map(|remembered| {
                let declined = Declined {
                    content_checksum: remembered.checksum.clone(),
                    media_type: remembered.media_type.clone(),
                    reason: "empty".to_owned(),
                };
                (resource(&remembered.id), declined)
            })
            .collect(),
        // The plan is told nothing of a point but its entity types.
        annotations: case
            .index
            .annotations
            .iter()
            .map(|point| {
                let stamp = AnnotationStamp {
                    resource_id: None,
                    entity_types: point.entity_types.clone(),
                };
                (annotation_id(&point.id), stamp)
            })
            .collect(),
        anchored: case.anchored.iter().cloned().collect(),
    };
    let catalog: Vec<ResourceDescriptor> = case.catalog.iter().map(descriptor_of).collect();
    let live: Vec<(ResourceId, Annotation)> = case
        .catalog
        .iter()
        .flat_map(|on| {
            on.annotations.iter().map(|each| {
                let annotation = annotation_on(&on.id, &each.id, &each.quote, &each.entity_types);
                (resource(&on.id), annotation)
            })
        })
        .collect();
    plan_reconcile(&held, &classify_embeddable(&catalog), &live)
}

/// A planned item as the table words one: the one place the kinds of `Work`
/// meet the table's. A kind added to `Work` and given no word here does not
/// compile.
fn in_table_words(item: &Work) -> Stated {
    match item {
        Work::Embed(resource) => Stated::Embed(SmelterReconcileCasesEmbed {
            kind: SmelterReconcileCasesEmbedKind::Value,
            resource: resource.as_str().to_owned(),
        }),
        Work::Restamp(resource) => Stated::Restamp(SmelterReconcileCasesRestamp {
            kind: SmelterReconcileCasesRestampKind::Value,
            resource: resource.as_str().to_owned(),
        }),
        Work::Reanchor(resource) => Stated::Reanchor(SmelterReconcileCasesReanchor {
            kind: SmelterReconcileCasesReanchorKind::Value,
            resource: resource.as_str().to_owned(),
        }),
        Work::Purge(resource) => Stated::Purge(SmelterReconcileCasesPurge {
            kind: SmelterReconcileCasesPurgeKind::Value,
            resource: resource.as_str().to_owned(),
        }),
        Work::EmbedAnnotation {
            resource,
            annotation,
        } => Stated::EmbedAnnotation(SmelterReconcileCasesEmbedAnnotation {
            kind: SmelterReconcileCasesEmbedAnnotationKind::Value,
            annotation: annotation.id.as_str().to_owned(),
            resource: resource.as_str().to_owned(),
        }),
        Work::RestampAnnotation {
            resource,
            annotation,
        } => Stated::RestampAnnotation(SmelterReconcileCasesRestampAnnotation {
            kind: SmelterReconcileCasesRestampAnnotationKind::Value,
            annotation: annotation.as_str().to_owned(),
            resource: resource.as_str().to_owned(),
        }),
        Work::PurgeAnnotation(annotation) => {
            Stated::PurgeAnnotation(SmelterReconcileCasesPurgeAnnotation {
                kind: SmelterReconcileCasesPurgeAnnotationKind::Value,
                annotation: annotation.as_str().to_owned(),
            })
        }
    }
}

/// Work in one order, whatever order it was planned or stated in: each item
/// as its JSON. A list, so that an item planned twice is not taken for one.
fn in_one_order<'a>(work: impl IntoIterator<Item = &'a Stated>) -> Vec<String> {
    let mut written: Vec<String> = work
        .into_iter()
        .map(|item| serde_json::to_string(item).expect("an item of work writes as JSON"))
        .collect();
    written.sort();
    written
}

/// The resources a plan indexes after it indexes an annotation on them:
/// where the one order the rule states is broken.
fn indexed_after_an_annotation_on_it(plan: &[Work]) -> Vec<ResourceId> {
    let mut annotated = BTreeSet::new();
    let mut late = Vec::new();
    for item in plan {
        match item {
            Work::EmbedAnnotation { resource, .. } => {
                annotated.insert(resource.clone());
            }
            Work::Embed(resource) if annotated.contains(resource) => late.push(resource.clone()),
            _ => {}
        }
    }
    late
}

fn strs(list: &[String]) -> Vec<&str> {
    list.iter().map(String::as_str).collect()
}

fn each_once(stated: &[&str]) -> bool {
    stated.iter().collect::<BTreeSet<_>>().len() == stated.len()
}

fn table() -> Vec<Case> {
    let table =
        smelter_reconcile_cases(&protocol()).expect("the reconcile table is read as its type");
    assert!(
        table.cases.len() >= 50,
        "the reconcile table has fewer cases than it did: a gate that runs less passes on silence"
    );
    table.cases
}

#[test]
fn each_case_is_told_from_the_others_by_its_why() {
    let cases = table();
    let whys: Vec<&str> = cases.iter().map(|case| case.why.as_str()).collect();
    assert!(each_once(&whys));
}

#[test]
fn every_list_of_a_case_states_each_thing_once() {
    for case in table() {
        // One list of both: an index holds a resource's points or remembers
        // its decline, and never both.
        let mut lists: Vec<Vec<&str>> = vec![
            case.index
                .resources
                .iter()
                .map(|held| held.id.as_str())
                .chain(
                    case.index
                        .declined
                        .iter()
                        .map(|remembered| remembered.id.as_str()),
                )
                .collect(),
            case.index
                .annotations
                .iter()
                .map(|point| point.id.as_str())
                .collect(),
            strs(&case.anchored),
            case.catalog
                .iter()
                .map(|listed| listed.id.as_str())
                .collect(),
            case.catalog
                .iter()
                .flat_map(|listed| listed.annotations.iter().map(|each| each.id.as_str()))
                .collect(),
        ];
        lists.extend(
            case.index
                .resources
                .iter()
                .map(|held| strs(&held.entity_types)),
        );
        lists.extend(
            case.index
                .annotations
                .iter()
                .map(|point| strs(&point.entity_types)),
        );
        lists.extend(case.catalog.iter().map(|listed| strs(&listed.entity_types)));
        lists.extend(case.catalog.iter().flat_map(|listed| {
            listed
                .annotations
                .iter()
                .map(|each| strs(&each.entity_types))
        }));
        for stated in lists {
            assert!(each_once(&stated), "{}: {stated:?}", case.why);
        }
    }
}

#[test]
fn some_case_plans_to_index_a_resource_and_an_annotation_on_it() {
    // The order checked of every plan holds nothing unless some plan has both.
    let plans_both = |case: &Case| {
        let indexed: BTreeSet<&str> = case
            .work
            .iter()
            .filter_map(|item| match item {
                Stated::Embed(embed) => Some(embed.resource.as_str()),
                _ => None,
            })
            .collect();
        case.work.iter().any(|item| match item {
            Stated::EmbedAnnotation(embed) => indexed.contains(embed.resource.as_str()),
            _ => false,
        })
    };
    assert!(table().iter().any(plans_both));
}

#[test]
fn the_check_of_the_order_finds_a_resource_indexed_after_an_annotation_on_it() {
    let (r1, r2) = (resource("res-1"), resource("res-2"));
    let annotation = Box::new(annotation_on("res-1", "ann-1", "Black Hawk", &[]));
    let on_r1 = Work::EmbedAnnotation {
        resource: r1.clone(),
        annotation,
    };
    let late = [
        on_r1.clone(),
        Work::Embed(r1.clone()),
        Work::Embed(r2.clone()),
    ];
    assert_eq!(indexed_after_an_annotation_on_it(&late), vec![r1.clone()]);
    let in_order = [Work::Embed(r1), on_r1, Work::Embed(r2)];
    assert_eq!(
        indexed_after_an_annotation_on_it(&in_order),
        Vec::<ResourceId>::new()
    );
}

#[test]
fn a_start_plans_the_work_the_table_states_and_indexes_no_resource_after_an_annotation_on_it() {
    let mut differ = BTreeMap::new();
    for case in table() {
        let plan = plan_of(&case);
        assert_eq!(
            indexed_after_an_annotation_on_it(&plan),
            Vec::<ResourceId>::new(),
            "{}",
            case.why
        );
        let planned: Vec<Stated> = plan.iter().map(in_table_words).collect();
        let (planned, stated) = (in_one_order(&planned), in_one_order(&case.work));
        if planned != stated {
            differ.insert(case.why.clone(), (planned, stated));
        }
    }
    assert!(
        differ.is_empty(),
        "the plans that are not the table's (planned, stated): {differ:#?}"
    );
}
