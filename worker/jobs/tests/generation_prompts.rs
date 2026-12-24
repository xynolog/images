//! What a generation says to its model, past what Protocol's `yield` cases
//! state (`tests/prompt_cases.rs` holds those): an annotation's comment, what
//! a resource focus says beyond its content, the knowledge graph and the
//! similar passages, sections in each format, a task and a structure of the
//! job's own, and what is left unsaid. Each is held here by a whole prompt
//! written out by hand, or by the part of one it changes.

use serde_json::{Value, json};
use xynolog::types::{GenerationJobParams, SupportedMediaType};
use xynolog_logging::testing::{logged_by, logging};
use xynolog_worker_jobs::generation::prompt::{Repair, generation_prompt};

const MARKDOWN: SupportedMediaType = SupportedMediaType::TextMarkdown;

/// `base` with the members of each of `more` in it.
fn with(base: Value, more: &[Value]) -> Value {
    let mut all = base;
    for members in more {
        let members = members.as_object().expect("an object").clone();
        all.as_object_mut().expect("an object").extend(members);
    }
    all
}

/// The prompt of a `yield` job that states `asked`, whose context is focused
/// on `focus` and holds `shared` beside it.
fn said(asked: Value, focus: Value, shared: Value, written_as: SupportedMediaType) -> String {
    let context = with(
        json!({ "focus": focus, "graph": { "nodes": [], "edges": [] }, "metadata": {} }),
        &[shared],
    );
    let job = with(
        json!({ "storageUri": "file://generated/out" }),
        &[asked, json!({ "context": context })],
    );
    let params: GenerationJobParams = serde_json::from_value(job).expect("a yield job's params");
    generation_prompt(&params, written_as, None).expect("the context names resources")
}

fn descriptor(id: &str, name: &str) -> Value {
    json!({ "@context": "https://schema.org", "@id": id, "name": name, "representations": [] })
}

/// A focus on the resource `res-main`, with `more` said of it.
fn on_a_resource(more: Value) -> Value {
    with(
        json!({ "kind": "resource", "resource": descriptor("res-main", "Main Notes") }),
        &[more],
    )
}

/// A focus on an annotation of `motivation` in `res-main`, with `body`,
/// around the words `in 1843`.
fn on_an_annotation(motivation: &str, body: Option<Value>) -> Value {
    let mut annotation = annotation("ann-focus", motivation, "res-main");
    if let Some(body) = body {
        annotation["body"] = body;
    }
    json!({
        "kind": "annotation", "annotation": annotation,
        "sourceResource": descriptor("res-main", "Main Notes"), "selected": { "text": "in 1843" },
    })
}

fn annotation(id: &str, motivation: &str, on: &str) -> Value {
    json!({
        "@context": "http://www.w3.org/ns/anno.jsonld", "type": "Annotation", "id": id,
        "motivation": motivation, "target": { "source": on }, "created": "2026-01-01T00:00:00.000Z",
    })
}

fn node_of(id: &str, on: &str, entity_types: Value) -> Value {
    json!({
        "id": id, "type": "annotation", "label": "linking", "entityTypes": entity_types,
        "annotation": annotation(id, "linking", on),
    })
}

fn a_resource(id: &str, label: &str) -> Value {
    json!({ "id": id, "type": "resource", "label": label })
}

/// `\u{1f600}`, which is one code point and two UTF-16 units, `times` over.
fn grinning(times: usize) -> String {
    "\u{1f600}".repeat(times)
}

// ── whole prompts ───────────────────────────────────────────────────────

#[test]
fn an_annotation_s_comment_its_neighbourhood_and_the_similar_passages_are_put_before_the_model() {
    let neighbourhood = json!({
        "graph": {
            "nodes": [
                a_resource("res-main", "Main Notes"),
                { "id": "res-peer", "type": "resource", "label": "Peer", "entityTypes": ["Author", "Org"] },
                a_resource("res-bare", "Bare"),
                a_resource("res-citing", "Citing Paper"),
                node_of("ann-cite", "res-citing", json!([])),
                node_of("ann-sib", "res-main", json!(["Date"])),
                node_of("ann-focus", "res-main", json!(["Focal"])),
            ],
            "edges": [
                { "source": "res-main", "target": "res-peer", "type": "related" },
                { "source": "res-main", "target": "res-bare", "type": "related" },
                { "source": "ann-cite", "target": "res-citing", "type": "annotation-of" },
                { "source": "ann-cite", "target": "res-main", "type": "cites" },
                { "source": "ann-sib", "target": "res-main", "type": "annotation-of" },
                { "source": "ann-focus", "target": "res-main", "type": "annotation-of" },
            ],
        },
        "inferredRelationshipSummary": "Main Notes is cited once.",
        "semanticContext": { "similar": [
            { "text": "The least similar.", "resourceId": "res-low", "resourceName": "Low", "score": 0.2 },
            { "text": "A scanned passage.", "resourceId": "res-scan", "resourceName": "Scan", "score": 0.875, "machineRead": true },
            { "text": "From an annotation.", "resourceId": "res-ann", "resourceName": "Annotated", "score": 0.9, "annotationId": "ann-9" },
            { "text": grinning(250), "resourceId": "res-long", "resourceName": "Long", "score": 0.625 },
        ] },
    });
    let asked = json!({
        "title": "When was it published?", "prompt": "Be brief.", "entityTypes": ["Person", "Date"],
        "language": "fr", "sourceLanguage": "de", "maxTokens": 800, "task": "answer",
        "structure": "sections", "cite": true,
    });
    let body =
        json!([{ "type": "TextualBody", "value": "A doubtful date.", "purpose": "commenting" }]);

    let prompt = said(
        asked,
        on_an_annotation("commenting", Some(body)),
        neighbourhood,
        MARKDOWN,
    );

    // The three best passages, best first, each under its source's name and handle and cut at 240 code points; a score is
    // said to two places, a half rounded up.
    let long = grinning(240);
    assert_eq!(
        prompt,
        format!(
            "Answer the following question directly and concisely, grounded in the provided context: \"When was it published?\"
Instruction: Be brief.
Focus on these entity types: Person, Date.

Annotation context:
- Annotation motivation: commenting
- Source resource: Main Notes [res-main]
- Comment: A doubtful date.

Source document context:
---

**[in 1843]**

---


Knowledge graph context:
- Connected resources: Peer (Author, Org) [res-peer], Bare [res-bare]
- This resource is cited by 1 other resource: Citing Paper [res-citing]
- Related entity types in this document: Date
- Relationship summary: Main Notes is cited once.

Related passages from the knowledge base:
- Annotated [res-ann/ann-9] (0.90) From an annotation.
- Scan [res-scan] (0.88) [OCR] A scanned passage.
- Long [res-long] (0.63) {long}
Passages marked [OCR] were read from scanned images by character recognition; treat their exact wording and numbers as uncertain, and say so if you rely on one.

The source resource and embedded context are in German.

IMPORTANT: Write the entire resource in French.

Requirements:
- Aim for approximately 800 tokens of content
- Be factual and informative
- Organize the content into titled sections (## Section) with well-structured paragraphs
- Start with a clear heading (# Title)
- Ground every claim in the provided context. Cite each claim by wrapping its words, where they stand in your sentence, as [[<id>: the claim's words]], where <id> is an id shown in square brackets in the context above (for a passage labeled [abc], write [[abc: the words that passage supports]]). A claim drawn from several passages lists their ids, separated by commas: [[abc,def: the claim's words]]. Wrap only the words a source supports, cite each source once per claim, and cite only ids that appear in the context. Prefer wrapping words: a bare [[<id>]] is replaced by that source's name, so write one only where the source's name belongs in your sentence.
- Use markdown formatting
- Write the response as markdown"
        )
    );
}

#[test]
fn a_resource_s_summary_its_references_and_the_content_gathered_with_it_are_put_before_the_model() {
    let focus = on_a_resource(json!({
        "summary": "Notes on a machine.",
        "suggestedReferences": ["Babbage", "Lovelace"],
        "content": {
            "main": grinning(4001),
            "related": { "res-rel-1": "First related.", "res-rel-2": "R".repeat(4001) },
        },
    }));
    // A related resource is a resource node of the graph, which names it: the gather takes them from there.
    let graph = json!({ "graph": {
        "nodes": [a_resource("res-rel-1", "Rel One"), a_resource("res-rel-2", "Rel Two")],
        "edges": [],
    } });

    let prompt = said(
        json!({ "title": "The machine", "task": "summary", "structure": "chat" }),
        focus,
        graph,
        SupportedMediaType::TextPlain,
    );

    // A resource's content is cut at 4000 code points, the focus's and each related one's: a character is never cut in two.
    let (main, related) = (grinning(4000), "R".repeat(4000));
    assert_eq!(
        prompt,
        format!(
            "Write a concise summary of \"The machine\".



Resource context:
- Resource: Main Notes [res-main]
- Summary: Notes on a machine.
- Suggested references: Babbage, Lovelace

Resource content:
---
{main}
---

Related resource content:
---
Rel One [res-rel-1]
First related.

Rel Two [res-rel-2]
{related}
---

Requirements:
- Aim for approximately 500 tokens of content
- Be factual and informative
- Structure the content as a conversational chat transcript — a sequence of alternating, speaker-labeled turns (no section headings)
- Write the response as plain text — no formatting markup (no #, *, backticks, headings, or links)
- Begin with the title on its own first line"
        )
    );
}

#[test]
fn logging_a_task_and_a_structure_of_a_job_s_own() {
    logging();
    let job = json!({
        "title": "Engines", "storageUri": "file://generated/out", "prompt": "Keep it light.",
        "task": "Write a limerick.", "structure": "three stanzas",
        "context": {
            "focus": on_a_resource(json!({})), "graph": { "nodes": [], "edges": [] }, "metadata": {},
        },
    });
    let params: GenerationJobParams = serde_json::from_value(job).expect("a yield job's params");
    let repair = Repair {
        source: "= T\n#let x = [".to_owned(),
        error: "error: unclosed delimiter\n".to_owned(),
    };

    let prompt = generation_prompt(&params, SupportedMediaType::ApplicationPdf, Some(&repair));

    // A PDF is asked for as Typst, and a source that did not compile is handed back with what the compiler said.
    assert_eq!(
        prompt.expect("the context names resources"),
        "Write a limerick.
Topic: \"Engines\"
Instruction: Keep it light.

Your previous attempt failed to compile. Fix the error and return the complete corrected document — full source, not a diff.
Compile error:
error: unclosed delimiter

Previous source:
= T
#let x = [


Resource context:
- Resource: Main Notes [res-main]

Requirements:
- Aim for approximately 500 tokens of content
- Be factual and informative
- Organize the output as: three stanzas
- Write the response as Typst markup (the Typst typesetting language — not markdown, not LaTeX)
- Headings are written as = Heading (deeper levels == Subheading); everything else is plain prose paragraphs
- Do not emit markdown syntax or code fences"
    );
}

#[test]
fn a_task_and_a_structure_that_are_none_of_the_canonical_ones_are_passed_on_and_each_is_warned_of()
{
    assert_eq!(
        logged_by("logging_a_task_and_a_structure_of_a_job_s_own"),
        [
            json!({
                "level": "warn", "task": "Write a limerick.",
                "message": "Unknown task — using it verbatim as the framing instruction",
            }),
            json!({
                "level": "warn", "structure": "three stanzas",
                "message": "Unknown structure — passing it through as freeform organization guidance",
            }),
        ]
        .map(|line| line.as_object().expect("an object").clone())
    );
}

// ── what a job leaves unsaid ────────────────────────────────────────────

/// The prompt of a job that says no more than its title.
const PLAIN: &str = "Generate a concise, informative resource about \"Engines\".



Resource context:
- Resource: Main Notes [res-main]

Requirements:
- Aim for approximately 500 tokens of content
- Be factual and informative
- Use markdown formatting
- Write the response as markdown";

/// The prompt of a job titled `Engines`, of `res-main`, that states `asked`.
fn of_engines(asked: Value, written_as: SupportedMediaType) -> String {
    let asked = with(json!({ "title": "Engines" }), &[asked]);
    said(asked, on_a_resource(json!({})), json!({}), written_as)
}

#[test]
fn logging_what_adds_nothing() {
    logging();
    // Said as nothing, a thing is as unsaid as one left out, and the canonical task is the one a job that states none has.
    for asked in [
        json!({}),
        json!({ "task": "resource" }),
        json!({ "structure": "" }),
        json!({ "cite": false }),
        json!({ "prompt": "" }),
        json!({ "entityTypes": [] }),
        json!({ "language": "" }),
        json!({ "language": "en" }),
        json!({ "sourceLanguage": "" }),
    ] {
        assert_eq!(of_engines(asked.clone(), MARKDOWN), PLAIN, "{asked}");
    }
    let nothing_gathered = on_a_resource(json!({
        "summary": "", "suggestedReferences": [], "content": { "main": "", "related": {} },
    }));
    let shared = json!({ "inferredRelationshipSummary": "", "semanticContext": { "similar": [] } });
    assert_eq!(
        said(
            json!({ "title": "Engines" }),
            nothing_gathered,
            shared,
            MARKDOWN
        ),
        PLAIN
    );
}

#[test]
fn what_a_job_leaves_unsaid_adds_nothing_to_its_prompt_and_is_not_warned_of() {
    assert_eq!(logged_by("logging_what_adds_nothing"), []);
}

// ── the parts a job changes ─────────────────────────────────────────────

#[test]
fn sections_are_asked_for_in_the_format_s_own_headings_and_a_title_only_of_markdown() {
    for (written_as, sections) in [
        (
            MARKDOWN,
            "- Organize the content into titled sections (## Section) with well-structured paragraphs\n\
             - Start with a clear heading (# Title)\n\
             - Use markdown formatting",
        ),
        (
            SupportedMediaType::TextPlain,
            "- Organize the content into titled sections with well-structured paragraphs\n\
             - Write the response as plain text",
        ),
        (
            SupportedMediaType::ApplicationPdf,
            "- Organize the content into titled sections (= Heading) with well-structured paragraphs\n\
             - Write the response as Typst markup",
        ),
    ] {
        let prompt = of_engines(json!({ "structure": "sections" }), written_as);
        let stated = format!("\n- Be factual and informative\n{sections}");
        assert!(prompt.contains(&stated), "{prompt}");
    }
}

#[test]
fn only_a_comment_s_or_an_assessment_s_own_words_are_said_of_an_annotation() {
    let text = |value: &str| json!({ "type": "TextualBody", "value": value });
    for (motivation, body, line) in [
        (
            "assessing",
            Some(text("Unsupported.")),
            "- Assessment: Unsupported.\n",
        ),
        (
            "commenting",
            Some(text("One body, and no list.")),
            "- Comment: One body, and no list.\n",
        ),
        // Only the first body is read, and only where it is text that says something.
        (
            "commenting",
            Some(json!([{ "type": "SpecificResource", "source": "res-peer" }, text("Second.")])),
            "",
        ),
        ("commenting", Some(json!([text("")])), ""),
        ("commenting", Some(json!([])), ""),
        ("commenting", None, ""),
        // What any other annotation's body says is not said.
        ("linking", Some(json!([text("Person")])), ""),
    ] {
        let focus = on_an_annotation(motivation, body.clone());
        let prompt = said(json!({ "title": "Engines" }), focus, json!({}), MARKDOWN);
        let stated = format!(
            "\n\nAnnotation context:\n- Annotation motivation: {motivation}\n\
             - Source resource: Main Notes [res-main]\n{line}\nSource document context:"
        );
        assert!(prompt.contains(&stated), "{motivation} {body:?}: {prompt}");
    }
}

#[test]
fn an_annotation_of_a_whole_resource_is_said_with_no_passage() {
    let mut focus = on_an_annotation("linking", None);
    focus.as_object_mut().expect("an object").remove("selected");
    focus["userHint"] = json!("");
    let prompt = said(json!({ "title": "Engines" }), focus, json!({}), MARKDOWN);
    assert!(
        prompt.contains("\n- Source resource: Main Notes [res-main]\n\nRequirements:"),
        "{prompt}"
    );
}

#[test]
fn a_resource_cited_by_more_than_one_other_says_how_many() {
    let graph = json!({ "graph": {
        "nodes": [
            a_resource("res-main", "Main Notes"), a_resource("res-a", "Paper A"), a_resource("res-b", "Paper B"),
            node_of("ann-a", "res-a", json!([])), node_of("ann-b", "res-b", json!([])),
        ],
        "edges": [
            { "source": "ann-a", "target": "res-a", "type": "annotation-of" },
            { "source": "ann-a", "target": "res-main", "type": "cites" },
            { "source": "ann-b", "target": "res-b", "type": "annotation-of" },
            { "source": "ann-b", "target": "res-main", "type": "cites" },
        ],
    } });
    let prompt = said(
        json!({ "title": "Engines" }),
        on_a_resource(json!({})),
        graph,
        MARKDOWN,
    );
    assert!(
        prompt.contains(
            "\n\nKnowledge graph context:\n- This resource is cited by 2 other resources: Paper A [res-a], Paper B [res-b]\n\nRequirements:"
        ),
        "{prompt}"
    );
}

#[test]
fn a_language_the_registry_lacks_is_said_by_its_tag() {
    let prompt = of_engines(
        json!({ "language": "pt-BR", "sourceLanguage": "tlh" }),
        MARKDOWN,
    );
    assert!(
        prompt.contains(
            "\n\nThe source resource and embedded context are in tlh.\n\nIMPORTANT: Write the entire resource in pt-BR.\n\nRequirements:"
        ),
        "{prompt}"
    );
}

#[test]
fn a_related_resource_the_graph_does_not_name_is_shown_by_its_handle_alone() {
    // A context may carry related content for a resource its graph has no node for: the schema does not tie the two. The
    // name is the graph's to give, so where it has none, or an empty one, none is made up: an id is not a name.
    let related =
        json!({ "res-rel-8": "Labelled with nothing.", "res-rel-9": "Not in the graph." });
    let prompt = said(
        json!({ "title": "Engines" }),
        on_a_resource(json!({ "content": { "related": related } })),
        json!({ "graph": { "nodes": [a_resource("res-rel-8", "")], "edges": [] } }),
        MARKDOWN,
    );
    assert!(
        prompt.contains(
            "\n\nRelated resource content:\n---\n[res-rel-8]\nLabelled with nothing.\n\n[res-rel-9]\nNot in the graph.\n---\n\nRequirements:"
        ),
        "{prompt}"
    );
}

// ── the passages found similar ──────────────────────────────────────────

/// What a prompt says of the passages found similar, `matches`.
fn similar_to(matches: Value) -> String {
    let prompt = said(
        json!({ "title": "Engines" }),
        on_a_resource(json!({})),
        json!({ "semanticContext": { "similar": matches } }),
        MARKDOWN,
    );
    let (_, after) = prompt
        .split_once("\n\nRelated passages from the knowledge base:\n")
        .expect("passages are said");
    let (passages, _) = after
        .split_once("\n\nRequirements:")
        .expect("the requirements follow");
    passages.to_owned()
}

fn passage(id: &str, score: f64) -> Value {
    json!({ "text": format!("Of {id}."), "resourceId": id, "resourceName": "Source", "score": score })
}

#[test]
fn passages_of_one_score_keep_the_order_the_context_gave_them() {
    assert_eq!(
        similar_to(json!([
            passage("res-a", 0.5),
            passage("res-b", 0.75),
            passage("res-c", 0.5),
            passage("res-d", 0.5)
        ])),
        "- Source [res-b] (0.75) Of res-b.\n- Source [res-a] (0.50) Of res-a.\n- Source [res-c] (0.50) Of res-c."
    );
}

#[test]
fn a_passage_read_by_character_recognition_is_marked_and_the_mark_is_explained_where_there_is_one()
{
    const NOTE: &str =
        "\nPassages marked [OCR] were read from scanned images by character recognition; ";
    let read_by = |machine: bool, id: &str, score: f64| {
        let mut passage = passage(id, score);
        passage["machineRead"] = json!(machine);
        passage
    };
    let marked = similar_to(json!([
        read_by(false, "res-a", 0.9),
        read_by(true, "res-b", 0.8)
    ]));
    let passages = "- Source [res-a] (0.90) Of res-a.\n- Source [res-b] (0.80) [OCR] Of res-b.";
    assert!(marked.starts_with(&format!("{passages}{NOTE}")), "{marked}");
    // One that is not among the best is not put before the model, and there is then no mark to explain.
    let unmarked = similar_to(json!([
        passage("res-a", 0.9),
        passage("res-b", 0.8),
        passage("res-c", 0.7),
        read_by(true, "res-d", 0.6),
    ]));
    assert!(!unmarked.contains("OCR"), "{unmarked}");
}

#[test]
fn a_score_is_said_to_two_places_and_an_exact_half_is_rounded_up() {
    for (score, said) in [
        (0.125, "0.13"),
        (0.375, "0.38"),
        (0.625, "0.63"),
        (-0.125, "-0.13"),
        (0.994, "0.99"),
        // No exact half: the nearest number a float holds is under it.
        (0.995, "0.99"),
        (0.996, "1.00"),
        (1.0, "1.00"),
        (0.0, "0.00"),
    ] {
        assert_eq!(
            similar_to(json!([passage("res-a", score)])),
            format!("- Source [res-a] ({said}) Of res-a.")
        );
    }
}
