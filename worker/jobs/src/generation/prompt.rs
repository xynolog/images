//! What a generation says to its model, made of what the job asks for and of
//! the context gathered for it: the annotation or the resource in focus, the
//! neighbourhood the knowledge graph shows, and the passages found similar.
//! Every passage the prompt shows is labelled with the id of its source in
//! square brackets, which is what a model cites by, and with the source's name
//! before it wherever the context names the source.
//!
//! The worker service's suite states whole prompts of it, in Protocol's
//! `specs/src/worker/prompt-cases.json`.

use std::collections::HashMap;

use xynolog::knowledge_graph_views::derive_views;
use xynolog::types::{
    AnnotationBodies, AnnotationBody, AnnotationId, GatheredContext, GatheredContextFocus,
    GatheredContextFocusAnnotation, GatheredContextFocusResource, GenerationJobParams,
    GraphConnection, InvalidIdentifier, KnowledgeGraphNodesItem, Motivation, ResourceId,
    SemanticMatch, SupportedMediaType,
};

use super::document::tokens_asked;
use crate::languages::{ENGLISH, language_name};
use crate::said;

/// How much of a resource's content a prompt carries, in code points. What is
/// past it never reaches the model.
pub(crate) const RESOURCE_CONTENT_CAP: usize = 4000;

/// How many of the similar passages a prompt carries: the best by score.
pub(crate) const SEMANTIC_MATCH_LIMIT: usize = 3;

/// How much of each similar passage a prompt carries, in code points.
pub(crate) const SEMANTIC_MATCH_CODE_POINTS: usize = 240;

/// A Typst source that did not compile, and what the compiler said of it:
/// what the model is handed to write the document again.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Repair {
    pub source: String,
    pub error: String,
}

/// The prompt that asks for the document `params` describes, written as
/// `written_as`: the job's own format, or Markdown where the job states none.
/// `repair`, where one is given, is put before the model as its own failed
/// attempt.
///
/// A `task` or a `structure` that is none of the canonical ones is passed to
/// the model as the job wrote it, and a warning says so. Anything the job
/// says as nothing is as if it were left out.
///
/// Fails where the context's graph names, where a resource is to be, what is
/// no resource's id.
pub fn generation_prompt(
    params: &GenerationJobParams,
    written_as: SupportedMediaType,
    repair: Option<&Repair>,
) -> Result<String, InvalidIdentifier> {
    let context = &params.context;
    let (focus, graph) = match &context.focus {
        GatheredContextFocus::Annotation(focus) => (
            of_an_annotation(focus),
            of_the_graph(
                context,
                &focus.source_resource.id,
                Some(&focus.annotation.id),
            )?,
        ),
        GatheredContextFocus::Resource(focus) => (
            of_a_resource(focus, &names_of(context)),
            of_the_graph(context, &focus.resource.id, None)?,
        ),
    };
    let found = context.semantic_context.as_ref();
    Ok(format!(
        "{lead}\n{instruction}{repair}\n{focus_on}{focus}{graph}{similar}{source_language}{language}\n\n\
         Requirements:\n- Aim for approximately {tokens} tokens of content\n- Be factual and informative\
         {structure}{cite}\n{format}",
        lead = lead(params.task.as_deref(), &params.title),
        // The job's own prompt leads as an instruction: the task is what to make, and this is how.
        instruction = stated(params.prompt.as_deref())
            .map_or_else(String::new, |prompt| format!("Instruction: {prompt}")),
        repair = repair.map_or_else(String::new, repairing),
        focus_on = listed(params.entity_types.as_ref()).map_or_else(String::new, |types| format!(
            "Focus on these entity types: {types}."
        )),
        similar = found.map_or_else(String::new, |found| of_passages(&found.similar)),
        // The language the document is written in and the language of what the prompt carries are two things: a German
        // reader may ask for a German account of an English source.
        source_language =
            stated(params.source_language.as_deref()).map_or_else(String::new, |tag| format!(
                "\n\nThe source resource and embedded context are in {}.",
                language_name(tag)
            )),
        language = stated(params.language.as_deref())
            .filter(|tag| *tag != ENGLISH)
            .map_or_else(String::new, |tag| format!(
                "\n\nIMPORTANT: Write the entire resource in {}.",
                language_name(tag)
            )),
        tokens = tokens_asked(params),
        structure = stated(params.structure.as_deref())
            .map_or_else(String::new, |structure| structured(structure, written_as)),
        cite = if params.cite == Some(true) { CITE } else { "" },
        format = format_of(written_as),
    ))
}

/// The model is asked to wrap the words of each claim in a token that names
/// an id the context shows. The worker takes the tokens out, leaving each
/// claim where it stood, and cites exactly the words wrapped. A token with no
/// claim becomes its source's name, and the model is told so.
const CITE: &str = "\n- Ground every claim in the provided context. Cite each claim by wrapping its words, where they \
     stand in your sentence, as [[<id>: the claim's words]], where <id> is an id shown in square brackets in the \
     context above (for a passage labeled [abc], write [[abc: the words that passage supports]]). A claim drawn from \
     several passages lists their ids, separated by commas: [[abc,def: the claim's words]]. Wrap only the words a \
     source supports, cite each source once per claim, and cite only ids that appear in the context. Prefer wrapping \
     words: a bare [[<id>]] is replaced by that source's name, so write one only where the source's name belongs in \
     your sentence.";

// ── what is said, and what is said as nothing ───────────────────────────

/// `text`, where it says something.
fn stated(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

/// `items` as a sentence lists them, where there are any.
fn listed(items: Option<&Vec<String>>) -> Option<String> {
    items
        .filter(|items| !items.is_empty())
        .map(|items| items.join(", "))
}

/// The first `count` code points of `text`.
fn first(text: &str, count: usize) -> &str {
    text.char_indices()
        .nth(count)
        .map_or(text, |(end, _)| &text[..end])
}

// ── what is asked for ───────────────────────────────────────────────────

/// What the model is asked to make of `topic`. A task that is none of the
/// canonical three is the instruction itself.
fn lead(task: Option<&str>, topic: &str) -> String {
    match task {
        None | Some("resource") => {
            format!("Generate a concise, informative resource about \"{topic}\".")
        }
        Some("answer") => format!(
            "Answer the following question directly and concisely, grounded in the provided context: \"{topic}\""
        ),
        Some("summary") => format!("Write a concise summary of \"{topic}\"."),
        Some(task) => {
            said::task_of_its_own(task).write();
            format!("{task}\nTopic: \"{topic}\"")
        }
    }
}

/// What the model is told of its own source that did not compile.
fn repairing(Repair { source, error }: &Repair) -> String {
    format!(
        "\n\nYour previous attempt failed to compile. Fix the error and return the complete corrected document — full \
         source, not a diff.\nCompile error:\n{error}\nPrevious source:\n{source}"
    )
}

/// How the document is to be organized, as `structure` says.
fn structured(structure: &str, written_as: SupportedMediaType) -> String {
    match structure {
        "sections" => match written_as {
            SupportedMediaType::ApplicationPdf => {
                "\n- Organize the content into titled sections (= Heading) with well-structured paragraphs"
            }
            SupportedMediaType::TextPlain => {
                "\n- Organize the content into titled sections with well-structured paragraphs"
            }
            _ => {
                "\n- Organize the content into titled sections (## Section) with well-structured paragraphs\
                 \n- Start with a clear heading (# Title)"
            }
        }
        .to_owned(),
        "prose" => {
            "\n- Write flowing, well-structured paragraphs with no section headings".to_owned()
        }
        "chat" => "\n- Structure the content as a conversational chat transcript — a sequence of alternating, \
                   speaker-labeled turns (no section headings)"
            .to_owned(),
        _ => {
            said::structure_of_its_own(structure).write();
            format!("\n- Organize the output as: {structure}")
        }
    }
}

/// What the document is to be written in. For a PDF that is Typst, which the
/// worker compiles.
fn format_of(written_as: SupportedMediaType) -> &'static str {
    match written_as {
        SupportedMediaType::ApplicationPdf => {
            "- Write the response as Typst markup (the Typst typesetting language — not markdown, not LaTeX)\n\
             - Headings are written as = Heading (deeper levels == Subheading); everything else is plain prose \
             paragraphs\n\
             - Do not emit markdown syntax or code fences"
        }
        SupportedMediaType::TextPlain => {
            "- Write the response as plain text — no formatting markup (no #, *, backticks, headings, or links)\n\
             - Begin with the title on its own first line"
        }
        _ => "- Use markdown formatting\n- Write the response as markdown",
    }
}

// ── what is in focus ────────────────────────────────────────────────────

/// The handle a resource is shown under, and cited by.
fn handle(resource_id: &str) -> String {
    format!("[{resource_id}]")
}

/// What is said of an annotation in focus, and of the passage it marks.
fn of_an_annotation(focus: &GatheredContextFocusAnnotation) -> String {
    let (annotation, source) = (&focus.annotation, &focus.source_resource);
    let mut said = format!(
        "\n\nAnnotation context:\n- Annotation motivation: {}\n- Source resource: {} {}",
        annotation.motivation.as_str(),
        source.name,
        handle(source.id.as_str())
    );
    let words = match annotation.motivation {
        Motivation::Commenting => Some("Comment"),
        Motivation::Assessing => Some("Assessment"),
        _ => None,
    };
    if let Some(label) = words
        && let Some(value) = words_of(annotation.body.as_ref())
    {
        said += &format!("\n- {label}: {value}");
    }
    // A hint says what to write about, beside the passage or in its place.
    if let Some(hint) = stated(focus.user_hint.as_deref()) {
        said += &format!("\n- User hint (steers what to generate): {hint}");
    }
    if let Some(selected) = &focus.selected {
        let before = stated(selected.before.as_deref())
            .map_or_else(String::new, |before| format!("...{before}"));
        let after = stated(selected.after.as_deref())
            .map_or_else(String::new, |after| format!("{after}..."));
        said += &format!(
            "\n\nSource document context:\n---\n{before}\n**[{}]**\n{after}\n---\n",
            selected.text
        );
    }
    said
}

/// The words of a comment or an assessment, which are its first body's, where
/// that is text that says something.
fn words_of(body: Option<&AnnotationBodies>) -> Option<&str> {
    let first = match body? {
        AnnotationBodies::AnnotationBody(body) => body,
        AnnotationBodies::List(bodies) => bodies.first()?,
    };
    match first {
        AnnotationBody::TextualBody(text) => stated(Some(&text.value)),
        AnnotationBody::SpecificResource(_) => None,
    }
}

/// The name the context's graph gives each of its resources.
fn names_of(context: &GatheredContext) -> HashMap<&str, &str> {
    context
        .graph
        .nodes
        .iter()
        .filter_map(|node| match node {
            KnowledgeGraphNodesItem::GraphResourceNode(node) => {
                Some((node.id.as_str(), node.label.as_str()))
            }
            KnowledgeGraphNodesItem::GraphAnnotationNode(_) => None,
        })
        .collect()
}

/// What is said of a resource in focus: its summary, the references suggested
/// for it, and the content gathered with it.
///
/// Each related resource's content is shown under its name, which the graph
/// gives: the gather takes related resources from the graph's resource nodes.
/// One it does not name is shown by its handle alone. An id is no name.
fn of_a_resource(focus: &GatheredContextFocusResource, names: &HashMap<&str, &str>) -> String {
    let resource = &focus.resource;
    let mut said = format!(
        "\n\nResource context:\n- Resource: {} {}",
        resource.name,
        handle(resource.id.as_str())
    );
    if let Some(summary) = stated(focus.summary.as_deref()) {
        said += &format!("\n- Summary: {summary}");
    }
    if let Some(references) = listed(focus.suggested_references.as_ref()) {
        said += &format!("\n- Suggested references: {references}");
    }
    let Some(content) = &focus.content else {
        return said;
    };
    if let Some(main) = stated(content.main.as_deref()) {
        said += &format!(
            "\n\nResource content:\n---\n{}\n---",
            first(main, RESOURCE_CONTENT_CAP)
        );
    }
    let related: Vec<String> = content
        .related
        .iter()
        .flatten()
        .map(|(id, text)| {
            let named = stated(names.get(id.as_str()).copied())
                .map_or_else(String::new, |name| format!("{name} "));
            format!(
                "{named}{}\n{}",
                handle(id),
                first(text, RESOURCE_CONTENT_CAP)
            )
        })
        .collect();
    if !related.is_empty() {
        said += &format!(
            "\n\nRelated resource content:\n---\n{}\n---",
            related.join("\n\n")
        );
    }
    said
}

// ── what is around it ───────────────────────────────────────────────────

/// What the knowledge graph shows around `main`, the resource in focus or the
/// one `focal` is an annotation of, or nothing where it shows nothing.
fn of_the_graph(
    context: &GatheredContext,
    main: &ResourceId,
    focal: Option<&AnnotationId>,
) -> Result<String, InvalidIdentifier> {
    let views = derive_views(&context.graph, main, focal)?;
    let mut lines = Vec::new();
    if !views.connections.is_empty() {
        let connected: Vec<String> = views.connections.iter().map(connection).collect();
        lines.push(format!("Connected resources: {}", connected.join(", ")));
    }
    if !views.cited_by.is_empty() {
        let count = views.cited_by.len();
        let citers: Vec<String> = views
            .cited_by
            .iter()
            .map(|citer| {
                format!(
                    "{} {}",
                    citer.resource_name,
                    handle(citer.resource_id.as_str())
                )
            })
            .collect();
        lines.push(format!(
            "This resource is cited by {count} other resource{}: {}",
            if count > 1 { "s" } else { "" },
            citers.join(", ")
        ));
    }
    if let Some(types) = listed(Some(&views.sibling_entity_types)) {
        lines.push(format!("Related entity types in this document: {types}"));
    }
    if let Some(summary) = stated(context.inferred_relationship_summary.as_deref()) {
        lines.push(format!("Relationship summary: {summary}"));
    }
    Ok(if lines.is_empty() {
        String::new()
    } else {
        format!("\n\nKnowledge graph context:\n- {}", lines.join("\n- "))
    })
}

/// A connected resource, by its name, its entity types where it has any, and
/// its handle.
fn connection(connected: &GraphConnection) -> String {
    let types = listed(Some(&connected.entity_types))
        .map_or_else(String::new, |types| format!(" ({types})"));
    let handle = handle(connected.resource_id.as_str());
    format!("{}{types} {handle}", connected.resource_name)
}

/// The passages found similar: the best few by score, each cut short and
/// under its source's name and handle.
fn of_passages(similar: &[SemanticMatch]) -> String {
    // The sort keeps passages of one score in the order the context gave them.
    let mut best: Vec<&SemanticMatch> = similar.iter().collect();
    best.sort_by(|one, other| other.score.total_cmp(&one.score));
    best.truncate(SEMANTIC_MATCH_LIMIT);
    if best.is_empty() {
        return String::new();
    }
    let read_by_machine = |passage: &SemanticMatch| passage.machine_read == Some(true);
    let lines: Vec<String> = best
        .iter()
        .map(|passage| {
            let from = passage
                .annotation_id
                .as_ref()
                .map_or_else(String::new, |annotation| format!("/{annotation}"));
            format!(
                "- {} [{}{from}] ({}){} {}",
                passage.resource_name,
                passage.resource_id,
                two_places(passage.score),
                if read_by_machine(passage) {
                    " [OCR]"
                } else {
                    ""
                },
                first(&passage.text, SEMANTIC_MATCH_CODE_POINTS)
            )
        })
        .collect();
    // A passage marked so was recognized from a scanned image, and its wording, its digits above all, may be misread. The
    // model is the only reader of these passages, and is told.
    let note = if best.iter().any(|passage| read_by_machine(passage)) {
        "\nPassages marked [OCR] were read from scanned images by character recognition; treat their exact wording and \
         numbers as uncertain, and say so if you rely on one."
    } else {
        ""
    };
    format!(
        "\n\nRelated passages from the knowledge base:\n{}{note}",
        lines.join("\n")
    )
}

/// `score` to two decimal places, a number exactly halfway between two
/// rounded away from nought.
///
/// Rust writes such a number as its even neighbour: 0.625 as `0.62`, and it is
/// `0.63` here. A float is exactly halfway where it is an odd number of
/// eighths, and nowhere else.
fn two_places(score: f64) -> String {
    let eighths = score * 8.0;
    if eighths.abs() % 2.0 == 1.0 {
        format!("{:.2}", score + 0.005_f64.copysign(score))
    } else {
        format!("{score:.2}")
    }
}
