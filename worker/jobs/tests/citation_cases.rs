//! The citation resolver, held to Protocol's
//! `specs/src/worker/citation-cases.json`.
//!
//! It is the table every worker's resolver runs, so that one generated text
//! yields one resolved text and one set of citations whichever language
//! resolved it.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use serde_json::{Value, json};
use xynolog::media_types::MEDIA_TYPES;
use xynolog::protocol_data::{
    WorkerCitationCases, WorkerCitationCasesCitationsItem, WorkerCitationCasesFormat,
    worker_citation_cases,
};
use xynolog::text_offsets::Offsets;
use xynolog::types::{AnnotationId, GatheredContext, ResourceId, SupportedMediaType};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_worker_jobs::citations::{
    CitableIds, DroppedCitation, GenerationCitation, ResolvedCitations, collect_citable_ids,
    resolve_citation_tokens,
};

const MARKDOWN: SupportedMediaType = SupportedMediaType::TextMarkdown;

fn table() -> WorkerCitationCases {
    let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../protocol");
    worker_citation_cases(&protocol).expect("the citation table is read as its type")
}

fn format_of(stated: &WorkerCitationCasesFormat) -> SupportedMediaType {
    match stated {
        WorkerCitationCasesFormat::TextPlain => SupportedMediaType::TextPlain,
        WorkerCitationCasesFormat::TextMarkdown => SupportedMediaType::TextMarkdown,
        WorkerCitationCasesFormat::ApplicationPdf => SupportedMediaType::ApplicationPdf,
    }
}

/// A citation as the table states one. Its ids are ids: one the table states
/// that is none fails here.
fn citation_of(stated: &WorkerCitationCasesCitationsItem) -> GenerationCitation {
    let offset = |stated| u64::try_from(stated).expect("the table states an offset");
    GenerationCitation {
        resource_id: ResourceId::new(stated.resource_id.as_str()).expect("a resource's id"),
        annotation_id: stated
            .annotation_id
            .as_deref()
            .map(|id| AnnotationId::new(id).expect("an annotation's id")),
        start: offset(stated.start),
        end: offset(stated.end),
        exact: stated.exact.clone(),
    }
}

/// The first id of a citation that cites nothing: what the table states of
/// one.
fn first_id(dropped: &DroppedCitation) -> &str {
    match dropped {
        DroppedCitation::ResourceNotShown { resource }
        | DroppedCitation::AnnotationNotShown { resource, .. }
        | DroppedCitation::NotNamed { resource } => resource,
    }
}

#[test]
fn the_table_writes_a_name_in_every_format_a_yield_job_writes() {
    // A format the registry comes to mark generatable is one a name must be written in: the table states how, before a
    // worker can.
    let written: BTreeSet<&str> = table()
        .cases
        .iter()
        .map(|case| case.format.as_str())
        .collect();
    let generatable: BTreeSet<&str> = MEDIA_TYPES
        .iter()
        .filter(|row| row.generatable)
        .map(|row| row.media_type)
        .collect();
    assert_eq!(written, generatable);
}

#[test]
fn each_text_is_resolved_as_the_table_says() {
    let cases = table().cases;
    assert!(
        cases.len() >= 46,
        "the citation table has fewer cases than it did: a gate that runs less passes on silence"
    );
    for case in &cases {
        let citable = CitableIds {
            resource_ids: case.context_resource_ids.iter().cloned().collect(),
            annotation_ids: case.context_annotation_ids.iter().cloned().collect(),
            names: case.context_names.clone(),
        };
        let resolved = resolve_citation_tokens(&case.text, &citable, format_of(&case.format))
            .unwrap_or_else(|refused| panic!("{}: {refused}", case.why));
        assert_eq!(resolved.content, case.resolved.text, "{}", case.why);
        let stated: Vec<_> = case.resolved.citations.iter().map(citation_of).collect();
        assert_eq!(resolved.citations, stated, "{}", case.why);
        let dropped: Vec<&str> = resolved.dropped.iter().map(first_id).collect();
        assert_eq!(dropped, case.dropped, "{}", case.why);
        // What the table states is true of the text it states it of: a citation's words are the text between its
        // offsets.
        let offsets = Offsets::of(&resolved.content);
        for citation in &resolved.citations {
            let words = offsets.between(citation.start as usize, citation.end as usize);
            assert_eq!(words, Some(citation.exact.as_str()), "{}", case.why);
        }
    }
}

#[test]
fn each_context_makes_citable_the_ids_the_table_says() {
    let contexts = table().contexts;
    assert!(
        contexts.len() >= 5,
        "the citation table has fewer contexts than it did: a gate that runs less passes on silence"
    );
    for case in contexts {
        // A gathered context is the SDK's shape, read as the SDK reads one off the wire.
        let context: Option<GatheredContext> = case.context.map(|stated| {
            serde_json::from_value(stated).unwrap_or_else(|unread| panic!("{}: {unread}", case.why))
        });
        let stated = CitableIds {
            resource_ids: case.resource_ids.into_iter().collect(),
            annotation_ids: case.annotation_ids.into_iter().collect(),
            names: case.names,
        };
        assert_eq!(
            collect_citable_ids(context.as_ref()),
            stated,
            "{}",
            case.why
        );
    }
}

// No case of the table rests on a character about which the white space a language is born with disagrees. These do.

/// A context that showed the resource `r1`, named Rome.
fn rome() -> CitableIds {
    CitableIds {
        resource_ids: BTreeSet::from(["r1".to_owned()]),
        annotation_ids: BTreeSet::new(),
        names: BTreeMap::from([("r1".to_owned(), "Rome".to_owned())]),
    }
}

/// The name a context gives its focus, where that is named `name`.
fn name_given(name: &str) -> Option<String> {
    let context: GatheredContext = serde_json::from_value(json!({
        "focus": {
            "kind": "resource",
            "resource": {
                "@context": "https://xynolog.dev/context/v1",
                "@id": "res-1",
                "name": name,
                "representations": [],
            },
        },
        "graph": {"nodes": [], "edges": []},
        "metadata": {},
    }))
    .expect("a gathered context");
    collect_citable_ids(Some(&context)).names.remove("res-1")
}

fn resolved(content: &str, citable: &CitableIds) -> ResolvedCitations {
    resolve_citation_tokens(content, citable, MARKDOWN).expect("a name is written in Markdown")
}

fn resource_not_shown(resource: &str) -> DroppedCitation {
    DroppedCitation::ResourceNotShown {
        resource: resource.to_owned(),
    }
}

#[test]
fn the_next_line_is_white_space() {
    // U+0085 has the White_Space property. It ends no id, so what holds it is no token; and it is no part of a name's
    // ends.
    assert_eq!(
        resolved("One. [[r\u{85}1]]", &rome()),
        ResolvedCitations {
            content: "One. [[r\u{85}1]]".to_owned(),
            citations: vec![],
            dropped: vec![],
        }
    );
    assert_eq!(name_given("\u{85}Rome\u{85}").as_deref(), Some("Rome"));
}

#[test]
fn the_byte_order_mark_and_a_unit_separator_are_not_white_space() {
    // U+FEFF, which JavaScript's own counts, and U+001F, which Python's own does, do not have the property. Each is a
    // character of an id like any other: the token is one, and names no resource id. And each is a character of a name
    // like any other.
    for character in ['\u{feff}', '\u{1f}'] {
        assert_eq!(
            resolved(&format!("One. [[r{character}1]]"), &rome()),
            ResolvedCitations {
                content: "One.".to_owned(),
                citations: vec![],
                dropped: vec![resource_not_shown(&format!("r{character}1"))],
            }
        );
        let name = format!("{character}Rome");
        assert_eq!(name_given(&name), Some(name));
    }
}

#[test]
fn a_name_is_written_in_no_format_that_no_rule_writes_in() {
    // A yield job is refused a format the registry does not mark generatable before anything is asked. Were one to
    // reach here, a name would not be put in it unwritten.
    let refused = resolve_citation_tokens("[[r1]]", &rome(), SupportedMediaType::TextHtml)
        .expect_err("no rule writes a name in HTML");
    assert_eq!(
        refused.to_string(),
        "No rule writes a cited name in text/html"
    );
}

#[test]
fn logging_citations_that_cite_nothing() {
    logging();
    let citable = CitableIds {
        resource_ids: BTreeSet::from(["r1".to_owned(), "r9".to_owned()]),
        annotation_ids: BTreeSet::from(["ann-7".to_owned()]),
        ..rome()
    };
    assert_eq!(
        resolved("[[r9]] One. [[zzz]] [[r1/ann-8]]", &citable).dropped,
        [
            DroppedCitation::NotNamed {
                resource: "r9".to_owned()
            },
            resource_not_shown("zzz"),
            DroppedCitation::AnnotationNotShown {
                resource: "r1".to_owned(),
                annotation: "ann-8".to_owned()
            },
        ]
    );
}

#[test]
fn each_citation_that_cites_nothing_is_warned_of_by_why() {
    let lines: Vec<Value> = logged_by("logging_citations_that_cite_nothing")
        .into_iter()
        .map(Value::Object)
        .collect();
    assert_eq!(
        lines,
        [
            json!({
                "level": "warn",
                "message": "Citation token names a source the context gave no name but its id — dropped",
                "resourceId": "r9",
            }),
            json!({
                "level": "warn",
                "message": "Citation token references an id absent from the provided context — dropped",
                "resourceId": "zzz",
            }),
            json!({
                "level": "warn",
                "message": "Citation token references an annotation absent from the provided context — dropped",
                "resourceId": "r1",
                "annotationId": "ann-8",
            }),
        ]
    );
}
