//! The work a start plans, held to Protocol's
//! `specs/src/smelter/reconcile-cases.json`.
//!
//! It is the table every Smelter runs, so that one index and one catalog come
//! to the same work whoever plans it. A case is run
//! through the two functions a reconcile plans with and through nothing else
//! of the Smelter: `classify_embeddable`, which asks what each catalog
//! resource's media type means and which text it has, and `plan_reconcile`.
//! There is no bus and no index here, and none of the work is done.
//!
//! The table states a case's work as a set. Planned and stated work are
//! compared as lists in one order all the same, so that an item planned
//! twice does not pass for one. The one order the rule states is checked of
//! every plan as it was planned: no resource is indexed after an annotation
//! on it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use serde_json::{Value, json};
use xynolog::types::{
    AnchoredTextFieldsFormat, Annotation, AnnotationId, ResourceDescriptor, ResourceId,
    SmelterReconcileSummary,
};
use xynolog_protocol_data::{
    SmelterReconcileCasesCasesItem as Case, SmelterReconcileCasesCatalogItem as Listed,
    SmelterReconcileCasesEmbed, SmelterReconcileCasesEmbedAnnotation,
    SmelterReconcileCasesEmbedAnnotationKind, SmelterReconcileCasesEmbedKind,
    SmelterReconcileCasesPurge, SmelterReconcileCasesPurgeAnnotation,
    SmelterReconcileCasesPurgeAnnotationKind, SmelterReconcileCasesPurgeKind,
    SmelterReconcileCasesRestamp, SmelterReconcileCasesRestampAnnotation,
    SmelterReconcileCasesRestampAnnotationKind, SmelterReconcileCasesRestampKind,
    SmelterReconcileCasesWorkItem as Stated, smelter_reconcile_cases,
};
use xynolog_smelter_follow::reconcile::{
    Held, Work, classify_embeddable, plan_reconcile, quotes_text,
};
use xynolog_vectors::store::{AnnotationStamp, Declined, ResourceStamp};

fn protocol() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol")
}

fn resource(id: &str) -> ResourceId {
    ResourceId::new(id).expect("the table names resources by their ids")
}

fn annotation_id(id: &str) -> AnnotationId {
    AnnotationId::new(id).expect("the table names annotations by their ids")
}

/// A resource as the catalog answers one. One that has no media type has no
/// display, and so no checksum.
fn described(
    id: &str,
    media_type: Option<&str>,
    checksum: Option<&str>,
    entity_types: &[String],
) -> ResourceDescriptor {
    with_representations(id, display_of(id, media_type, checksum), entity_types)
}

/// The display of a resource of this media type and checksum: none where it
/// states neither.
fn display_of(id: &str, media_type: Option<&str>, checksum: Option<&str>) -> Vec<Value> {
    match (media_type, checksum) {
        (None, None) => Vec::new(),
        (Some(media_type), Some(checksum)) => {
            vec![json!({"rel": "display", "mediaType": media_type, "checksum": checksum})]
        }
        (None, Some(_)) | (Some(_), None) => {
            panic!("{id} states a part of a display: a display has a media type and a checksum")
        }
    }
}

fn with_representations(
    id: &str,
    representations: Vec<Value>,
    entity_types: &[String],
) -> ResourceDescriptor {
    serde_json::from_value(json!({
        "@context": "https://schema.org",
        "@id": id,
        "name": format!("Name of {id}"),
        "representations": representations,
        "entityTypes": entity_types,
    }))
    .unwrap_or_else(|unread| panic!("{id} is not read as a resource: {unread}"))
}

/// A resource as the table states one, its anchored text listed before its
/// display: where a representation stands says nothing of it.
fn descriptor_of(listed: &Listed) -> ResourceDescriptor {
    let anchored = listed.anchored_text.iter().map(|text| {
        json!({
            "rel": "anchored-text",
            "mediaType": AnchoredTextFieldsFormat::ApplicationVndXynologAnchoredTextPlusJson.as_str(),
            "checksum": text.checksum,
            "contentChecksum": text.content_checksum,
        })
    });
    let display = display_of(
        &listed.id,
        listed.media_type.as_deref(),
        listed.checksum.as_deref(),
    );
    let representations = anchored.chain(display).collect();
    with_representations(&listed.id, representations, &listed.entity_types)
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
                    anchored_text_checksum: held.anchored_text_checksum.clone(),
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
                    anchored_text_checksum: remembered.anchored_text_checksum.clone(),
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
        table.cases.len() >= 55,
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

// ── What no case of the table rests on ─────────────────────────────────

const CHECKSUM: &str = "5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f5f";

fn tags(stated: &[&str]) -> Vec<String> {
    stated.iter().map(|tag| (*tag).to_owned()).collect()
}

/// The plan of a resource whose points carry `carried` and whose catalog
/// entry states `stated`, with nothing else held.
fn plan_of_points(carried: &[&str], stated: &[&str]) -> Vec<Work> {
    let held = Held {
        resources: BTreeMap::from([(
            resource("res-1"),
            ResourceStamp {
                content_checksum: Some(CHECKSUM.to_owned()),
                anchored_text_checksum: None,
                media_type: Some("text/markdown".to_owned()),
                entity_types: tags(carried),
                machine_read: false,
            },
        )]),
        ..Held::default()
    };
    let catalog = [described(
        "res-1",
        Some("text/markdown"),
        Some(CHECKSUM),
        &tags(stated),
    )];
    plan_reconcile(&held, &classify_embeddable(&catalog), &[])
}

/// The plan for one annotation on a resource whose points are as the
/// catalog says: whatever is planned is planned of the annotation.
/// `carrying` is the entity types its point carries, or `None` where it has
/// no point.
fn plan_about(annotation: &Annotation, carrying: Option<&[&str]>) -> Vec<Work> {
    let mut held = Held {
        resources: BTreeMap::from([(
            resource("res-1"),
            ResourceStamp {
                content_checksum: Some(CHECKSUM.to_owned()),
                anchored_text_checksum: None,
                media_type: Some("text/markdown".to_owned()),
                entity_types: Vec::new(),
                machine_read: false,
            },
        )]),
        ..Held::default()
    };
    if let Some(carried) = carrying {
        held.annotations.insert(
            annotation.id.clone(),
            AnnotationStamp {
                resource_id: None,
                entity_types: tags(carried),
            },
        );
    }
    let catalog = [described(
        "res-1",
        Some("text/markdown"),
        Some(CHECKSUM),
        &[],
    )];
    plan_reconcile(
        &held,
        &classify_embeddable(&catalog),
        &[(resource("res-1"), annotation.clone())],
    )
}

// The next line (U+0085) and the ideographic space (U+3000) have Unicode's
// White_Space property. The byte order mark (U+FEFF) and the unit separator
// (U+001F) do not have it.

#[test]
fn an_annotation_quotes_text_when_its_quote_has_a_character_that_is_not_unicode_s_white_space() {
    for (quote, is_text) in [
        ("\u{85}", false),
        ("\u{3000}\u{85}", false),
        ("\u{feff}", true),
        ("\u{1f}", true),
    ] {
        let annotation = annotation_on("res-1", "ann-1", quote, &[]);
        assert_eq!(quotes_text(&annotation), is_text, "{quote:?}");
        // With no point it is indexed only if it quotes text, and with one
        // its point is taken out only if it quotes none.
        let without_a_point = if is_text {
            vec![Work::EmbedAnnotation {
                resource: resource("res-1"),
                annotation: Box::new(annotation.clone()),
            }]
        } else {
            Vec::new()
        };
        let with_a_point = if is_text {
            Vec::new()
        } else {
            vec![Work::PurgeAnnotation(annotation_id("ann-1"))]
        };
        assert_eq!(plan_about(&annotation, None), without_a_point, "{quote:?}");
        assert_eq!(
            plan_about(&annotation, Some(&[])),
            with_a_point,
            "{quote:?}"
        );
    }
}

#[test]
fn an_annotation_of_a_resource_as_a_whole_quotes_no_text() {
    // The table states an annotation that quotes none by a quote that is
    // empty. One whose target selects nothing quotes none either.
    let whole: Annotation = serde_json::from_value(json!({
        "@context": "http://www.w3.org/ns/anno.jsonld",
        "type": "Annotation",
        "id": "ann-1",
        "motivation": "linking",
        "target": "res-1",
        "created": "2020-03-04T05:06:07.000Z",
    }))
    .expect("an annotation of a resource as a whole is read as one");
    assert!(!quotes_text(&whole));
    assert_eq!(plan_about(&whole, None), Vec::new());
    assert_eq!(
        plan_about(&whole, Some(&[])),
        vec![Work::PurgeAnnotation(annotation_id("ann-1"))]
    );
}

/// Entity types the same as a set: one stated twice, and another order.
const SAME_SETS: [(&[&str], &[&str]); 3] = [
    (&["Person", "Person"], &["Person"]),
    (&["Person"], &["Person", "Person"]),
    (&["a", "b"], &["b", "a"]),
];

#[test]
fn points_that_carry_the_catalog_s_entity_types_as_a_set_are_not_restamped() {
    for (carried, stated) in SAME_SETS {
        assert_eq!(
            plan_of_points(carried, stated),
            Vec::new(),
            "{carried:?} and {stated:?}"
        );
    }
}

#[test]
fn a_point_that_carries_its_annotation_s_entity_types_as_a_set_is_not_restamped() {
    let restamped = vec![Work::RestampAnnotation {
        resource: resource("res-1"),
        annotation: annotation_id("ann-1"),
    }];
    for (carried, stated) in SAME_SETS {
        let same = annotation_on("res-1", "ann-1", "Black Hawk", &tags(stated));
        assert_eq!(
            plan_about(&same, Some(carried)),
            Vec::new(),
            "{carried:?} and {stated:?}"
        );
        // One type more or one fewer is another set, and the point's are
        // rewritten.
        let mut more = tags(stated);
        more.push("Treaty".to_owned());
        let more = annotation_on("res-1", "ann-1", "Black Hawk", &more);
        assert_eq!(
            plan_about(&more, Some(carried)),
            restamped,
            "{carried:?} and one more"
        );
        let none = annotation_on("res-1", "ann-1", "Black Hawk", &[]);
        assert_eq!(
            plan_about(&none, Some(carried)),
            restamped,
            "{carried:?} and none"
        );
    }
}

#[test]
fn a_reconcile_s_summary_is_said_in_the_eleven_members_the_protocol_names_with_the_skipped_counted_by_reason()
 {
    let summary = SmelterReconcileSummary {
        resources_embedded: 1,
        resources_skipped: BTreeMap::from([
            ("empty".to_owned(), 2),
            ("no-text-layer".to_owned(), 3),
        ]),
        resources_unavailable: 4,
        resources_failed: 5,
        resources_restamped: 6,
        resource_vectors_deleted: 7,
        annotations_embedded: 8,
        annotations_restamped: 9,
        annotation_vectors_deleted: 10,
        resources_eligible: 11,
        resources_indexed: 12,
    };
    let said = serde_json::to_value(&summary).expect("a summary writes as JSON");
    assert_eq!(
        said,
        json!({
            "resourcesEmbedded": 1,
            "resourcesSkipped": {"empty": 2, "no-text-layer": 3},
            "resourcesUnavailable": 4,
            "resourcesFailed": 5,
            "resourcesRestamped": 6,
            "resourceVectorsDeleted": 7,
            "annotationsEmbedded": 8,
            "annotationsRestamped": 9,
            "annotationVectorsDeleted": 10,
            "resourcesEligible": 11,
            "resourcesIndexed": 12,
        })
    );
    // Nothing skipped is an object with no member, and not a member left out.
    let none_skipped = SmelterReconcileSummary {
        resources_skipped: BTreeMap::new(),
        ..summary
    };
    let said_none = serde_json::to_value(&none_skipped).expect("a summary writes as JSON");
    assert_eq!(said_none["resourcesSkipped"], json!({}));
    // The names are the page's: its rule of what a reconcile reports gives
    // each in brackets.
    let page = std::fs::read_to_string(protocol().join("contract/SMELTER.md"))
        .expect("protocol/contract/SMELTER.md is read");
    let (_, after) = page
        .split_once("**It reports**")
        .expect("protocol/contract/SMELTER.md no longer says what a reconcile reports");
    let (rule, _) = after
        .split_once("*Held by")
        .expect("what a reconcile reports is held by nothing the page names");
    let named: BTreeSet<&str> = rule
        .split("(`")
        .skip(1)
        .filter_map(|after| after.split_once("`)").map(|(name, _)| name))
        .filter(|name| name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        .collect();
    assert_eq!(named.len(), 11, "{named:?}");
    let written: BTreeSet<&str> = said
        .as_object()
        .expect("a summary is an object")
        .keys()
        .map(String::as_str)
        .collect();
    assert_eq!(written, named);
}
