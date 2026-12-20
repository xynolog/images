//! What a `mark` job says to its model: the prompt of each kind of detection,
//! around one piece of the text.
//!
//! A prompt asks for the text of each span, `exact`, and for what stands
//! before and after it, and never for an offset: where a span is, is found in
//! the text afterwards. The words are those the worker service's suite holds a
//! worker to, as the cases of Protocol's `specs/src/worker/prompt-cases.json`
//! state them.
//!
//! Two languages may be named, and neither depends on the other. `language`
//! is the one the model is to write in, which matters to a comment and to an
//! assessment and to nothing else a detection makes. `source_language` is the
//! one the text is in. Each is said by its English name.
//!
//! A prompt carries its piece as it is given. Whoever cuts the piece sizes
//! it, and a prompt that cut it again would lose text without a word.

use xynolog::types::{
    AssessingJobParams, CommentingJobParams, HighlightingJobParams, TagCategory, TagSchema,
};

use crate::languages::{ENGLISH, language_name};
use crate::numbers::written;

/// What a job states, where it says something: an empty text says nothing.
fn said(text: Option<&str>) -> Option<&str> {
    text.filter(|text| !text.is_empty())
}

/// How many spans a job asks for in 2000 words, as a prompt writes it. None
/// asked for is nothing said.
fn aim(density: Option<f64>) -> Option<String> {
    density.filter(|density| *density != 0.0).map(written)
}

/// The line that says what language the text is in, where the job says.
fn in_the_language(source_language: Option<&str>) -> String {
    said(source_language).map_or_else(String::new, |tag| {
        format!("\n\nSource text language: {}.", language_name(tag))
    })
}

/// The line that says what language the model is to write in, where the job
/// says and it is not English.
fn to_be_written_in(language: Option<&str>, what: &str) -> String {
    said(language)
        .filter(|tag| *tag != ENGLISH)
        .map_or_else(String::new, |tag| {
            format!(
                "\n\nIMPORTANT: Write your {what} in {}.",
                language_name(tag)
            )
        })
}

const COMMENTS_AS_INSTRUCTED: &str = r#"
---

Return a JSON array of comments. Each comment must have:
- "exact": the exact text passage being commented on (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage
- "comment": your comment following the instructions above

Respond with a valid JSON array.

Example:
[
  {"exact": "the quarterly review meeting", "prefix": "We need to schedule ", "suffix": " for next month.", "comment": "Who will lead this? Should we invite the external auditors?"}
]"#;

const COMMENTS_THAT_EXPLAIN: &str = r#"
---

Return a JSON array of comments. Each comment should have:
- "exact": the exact text passage being commented on (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage
- "comment": your explanatory comment (1-3 sentences, provide context/background/clarification)

Respond with a valid JSON array.

Example format:
[
  {"exact": "Ouranos", "prefix": "In the beginning, ", "suffix": " ruled the universe", "comment": "Ouranos (also spelled Uranus) is the primordial Greek deity personifying the sky. In Hesiod's Theogony, he is the son and husband of Gaia (Earth) and father of the Titans."}
]"#;

/// The prompt of a commenting job, around `piece`.
///
/// With instructions it follows them, in the tone and with the density the
/// job states. With none it asks for comments that explain. The density is
/// how many comments to aim for in 2000 words.
pub fn comment_prompt(piece: &str, params: &CommentingJobParams) -> String {
    let languages = in_the_language(params.source_language.as_deref())
        + &to_be_written_in(params.language.as_deref(), "comments");
    let tone = params.tone.map(|tone| tone.as_str());
    let aim = aim(params.density);
    if let Some(instructions) = said(params.instructions.as_deref()) {
        let in_tone = tone.map_or_else(String::new, |tone| format!(" Use a {tone} tone."));
        let how_many = aim.map_or_else(String::new, |aim| {
            format!("\n\nAim for approximately {aim} comments per 2000 words of text.")
        });
        return format!(
            "Add comments to passages in this text following these instructions:

{instructions}{in_tone}{how_many}{languages}

Text to analyze:
---
{piece}{COMMENTS_AS_INSTRUCTED}"
        );
    }
    let in_tone = tone.map_or_else(String::new, |tone| {
        format!("\n\nTone: Use a {tone} style in your comments.")
    });
    let how_many = aim.map_or_else(
        || "\n- Aim for 3-8 comments per 2000 words (not too sparse or dense)".to_owned(),
        |aim| format!("\n- Aim for approximately {aim} comments per 2000 words"),
    );
    format!(
        "Identify passages in this text that would benefit from explanatory comments.
For each passage, provide contextual information, clarification, or background.{in_tone}

Guidelines:
- Select passages that reference technical terms, historical figures, complex concepts, or unclear references
- Provide comments that ADD VALUE beyond restating the text
- Focus on explanation, background, or connections to other ideas
- Avoid obvious or trivial comments
- Keep comments concise (1-3 sentences typically){how_many}{languages}

Text to analyze:
---
{piece}{COMMENTS_THAT_EXPLAIN}"
    )
}

const HIGHLIGHTS_AS_INSTRUCTED: &str = r#"
---

Return a JSON array of highlights. Each highlight must have:
- "exact": the exact text passage to highlight (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage

Respond with a valid JSON array.

Example:
[
  {"exact": "revenue grew 45% year-over-year", "prefix": "In Q3 2024, ", "suffix": ", exceeding all forecasts."}
]"#;

const HIGHLIGHTS_OF_WHAT_MATTERS: &str = r#"
---

Return a JSON array of highlights. Each highlight should have:
- "exact": the exact text passage to highlight (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage

Respond with a valid JSON array.

Example format:
[
  {"exact": "we will discontinue support for legacy systems by March 2025", "prefix": "After careful consideration, ", "suffix": ". This decision affects"}
]"#;

/// The prompt of a highlighting job, around `piece`.
///
/// With instructions it follows them, with the density the job states. With
/// none it asks for what is important in the text. The density is how many
/// highlights to aim for in 2000 words.
pub fn highlight_prompt(piece: &str, params: &HighlightingJobParams) -> String {
    let in_the_language = in_the_language(params.source_language.as_deref());
    let aim = aim(params.density);
    if let Some(instructions) = said(params.instructions.as_deref()) {
        let how_many = aim.map_or_else(String::new, |aim| {
            format!("\n\nAim for approximately {aim} highlights per 2000 words of text.")
        });
        return format!(
            "Identify passages in this text to highlight following these instructions:

{instructions}{how_many}{in_the_language}

Text to analyze:
---
{piece}{HIGHLIGHTS_AS_INSTRUCTED}"
        );
    }
    let how_many = aim.map_or_else(
        || "\n- Aim for 3-8 highlights per 2000 words (be selective)".to_owned(),
        |aim| format!("\n- Aim for approximately {aim} highlights per 2000 words"),
    );
    format!(
        "Identify passages in this text that merit highlighting for their importance or salience.
Focus on content that readers should notice and remember.

Guidelines:
- Highlight key claims, findings, or conclusions
- Highlight important definitions, terminology, or concepts
- Highlight notable quotes or particularly striking statements
- Highlight critical decisions, action items, or turning points
- Select passages that are SIGNIFICANT, not just interesting
- Avoid trivial or obvious content{how_many}{in_the_language}

Text to analyze:
---
{piece}{HIGHLIGHTS_OF_WHAT_MATTERS}"
    )
}

const ASSESSMENTS_AS_INSTRUCTED: &str = r#"
---

Return a JSON array of assessments. Each assessment must have:
- "exact": the exact text passage being assessed (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage
- "assessment": your assessment following the instructions above

Respond with a valid JSON array.

Example:
[
  {"exact": "the quarterly revenue target", "prefix": "We established ", "suffix": " for Q4 2024.", "assessment": "This target seems ambitious given market conditions. Consider revising based on recent trends."}
]"#;

const ASSESSMENTS_THAT_EVALUATE: &str = r#"
---

Return a JSON array of assessments. Each assessment should have:
- "exact": the exact text passage being assessed (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage
- "assessment": your analytical assessment (1-3 sentences, evaluate validity/strength/implications)

Respond with a valid JSON array.

Example format:
[
  {"exact": "AI will replace most jobs by 2030", "prefix": "Many experts predict that ", "suffix": ", fundamentally reshaping", "assessment": "This claim lacks nuance and supporting evidence. Employment patterns historically show job transformation rather than wholesale replacement. The timeline appears speculative without specific sector analysis."}
]"#;

/// The prompt of an assessing job, around `piece`.
///
/// With instructions it follows them, in the tone and with the density the
/// job states. With none it asks for assessments that evaluate. The density
/// is how many assessments to aim for in 2000 words.
pub fn assessment_prompt(piece: &str, params: &AssessingJobParams) -> String {
    let languages = in_the_language(params.source_language.as_deref())
        + &to_be_written_in(params.language.as_deref(), "assessments");
    let tone = params.tone.map(|tone| tone.as_str());
    let aim = aim(params.density);
    if let Some(instructions) = said(params.instructions.as_deref()) {
        let in_tone = tone.map_or_else(String::new, |tone| format!(" Use a {tone} tone."));
        let how_many = aim.map_or_else(String::new, |aim| {
            format!("\n\nAim for approximately {aim} assessments per 2000 words of text.")
        });
        return format!(
            "Assess passages in this text following these instructions:

{instructions}{in_tone}{how_many}{languages}

Text to analyze:
---
{piece}{ASSESSMENTS_AS_INSTRUCTED}"
        );
    }
    let in_tone = tone.map_or_else(String::new, |tone| {
        format!("\n\nTone: Use a {tone} style in your assessments.")
    });
    let how_many = aim.map_or_else(
        || "\n- Aim for 2-6 assessments per 2000 words (focus on key passages)".to_owned(),
        |aim| format!("\n- Aim for approximately {aim} assessments per 2000 words"),
    );
    format!(
        "Identify passages in this text that merit critical assessment or evaluation.
For each passage, provide analysis of its validity, strength, or implications.{in_tone}

Guidelines:
- Select passages containing claims, arguments, conclusions, or assertions
- Assess evidence quality, logical soundness, or practical implications
- Provide assessments that ADD INSIGHT beyond restating the text
- Focus on passages where evaluation would help readers form judgments
- Keep assessments concise yet substantive (1-3 sentences typically){how_many}{languages}

Text to analyze:
---
{piece}{ASSESSMENTS_THAT_EVALUATE}"
    )
}

// The last example's `\n` are the two characters, a backslash and an n: it is JSON, as the model is to write it.
const TAGS: &str = r#"
---

Return a JSON array of tags. Each tag should have:
- "exact": the exact text passage (quoted verbatim from source)
- "prefix": up to 64 characters of text immediately before the passage
- "suffix": up to 64 characters of text immediately after the passage

Respond with a valid JSON array.

Example format:
[
  {"exact": "What duty did the defendant owe?", "prefix": "The central question is: ", "suffix": " This question must be"},
  {"exact": "In tort law, a duty of care is established when...", "prefix": "Legal framework:\n", "suffix": "\n\nApplying this standard"}
]"#;

/// The prompt of a tagging job for one `category` of its `schema`, around
/// `piece`.
///
/// A tag's category is the schema's own word, which the model does not write:
/// so no language is asked for, and only the text's is said.
pub fn tag_prompt(
    piece: &str,
    schema: &TagSchema,
    category: &TagCategory,
    source_language: Option<&str>,
) -> String {
    let key_questions = category
        .examples
        .iter()
        .map(|example| format!("- {example}"))
        .collect::<Vec<_>>()
        .join("\n");
    format!(
        "You are analyzing a text using the {framework} framework.

Schema: {schema_description}
Domain: {domain}

Your task: Identify passages that serve the structural role of \"{role}\".

Category: {role}
Description: {role_description}
Key questions:
{key_questions}

Guidelines:
- Focus on STRUCTURAL FUNCTION, not semantic content
- A passage serves the \"{role}\" role if it performs this function in the document's structure
- Look for passages that explicitly fulfill this role
- Passages can be sentences, paragraphs, or sections
- Aim for precision - only tag passages that clearly serve this structural role
- Typical documents have 1-5 instances of each category (some may have 0){in_the_language}

Text to analyze:
---
{piece}{TAGS}",
        framework = schema.name,
        schema_description = schema.description,
        domain = schema.domain,
        role = category.name,
        role_description = category.description,
        in_the_language = in_the_language(source_language),
    )
}

const NAMES_ONLY: &str = r#"
Find direct mentions only (names, proper nouns). Do not include pronouns or descriptive references.
"#;

const NAMES_AND_DESCRIPTIONS: &str = r#"
Include both:
- Direct mentions (names, proper nouns)
- Descriptive references (substantive phrases that refer to entities)

For descriptive references, include:
- Definite descriptions: "the Nobel laureate", "the tech giant", "the former president"
- Role-based references: "the CEO", "the physicist", "the author", "the owner", "the contractor"
- Epithets with context: "the Cupertino-based company", "the iPhone maker"
- References to entities even when identity is unknown or unspecified

Do NOT include:
- Simple pronouns alone: he, she, it, they, him, her, them
- Generic determiners alone: this, that, these, those
- Possessives without substance: his, her, their, its

Examples:
- For "Marie Curie", include "the Nobel laureate" and "the physicist" but NOT "she"
- For an unknown person, include "the owner" or "the contractor" (role-based references count even when identity is unspecified)
"#;

const MENTIONS: &str = r#"
"""

Respond with a JSON array of entities found. Each entity should have:
- exact: the exact text span from the input (quoted verbatim — character-for-character)
- entityType: one of the provided entity types
- prefix: up to 64 characters of text immediately before the entity (used to disambiguate when the same text appears more than once)
- suffix: up to 64 characters of text immediately after the entity (same purpose)

If no entities are found, respond with an empty array [].

Example output:
[{"exact":"Alice","entityType":"Person","prefix":"","suffix":" went to"},{"exact":"Paris","entityType":"Location","prefix":"went to ","suffix":" yesterday"}]"#;

/// The entity types one call asks about, as its prompts name them.
pub(crate) fn asked_for(entity_types: &[&str]) -> String {
    entity_types.join(", ")
}

/// The prompt of a linking job's extraction, around `piece`: the mentions of
/// `entity_types`.
///
/// It asks for names alone, or with `include_descriptive_references` for a
/// description that stands for an entity too ("the physicist"), and never for
/// a bare pronoun.
pub fn mention_prompt(
    piece: &str,
    entity_types: &[&str],
    include_descriptive_references: bool,
    source_language: Option<&str>,
) -> String {
    let which = if include_descriptive_references {
        NAMES_AND_DESCRIPTIONS
    } else {
        NAMES_ONLY
    };
    let in_the_language = said(source_language).map_or_else(String::new, |tag| {
        format!("\nSource text language: {}.\n", language_name(tag))
    });
    format!(
        "Identify entity references in the following text. Look for mentions of: {types}.
{which}{in_the_language}
Text to analyze:
\"\"\"
{piece}{MENTIONS}",
        types = asked_for(entity_types),
    )
}

/// The prompt of a linking job's count, around `piece`: how many mentions of
/// `entity_types` the same piece holds.
///
/// It asks of the same text, of the same types, in the same words, whatever
/// the extraction was asked. The answer is asked for as structure
/// ([`AnswerFormat::Count`](crate::answer_formats::AnswerFormat)), and the
/// prompt says the shape it is held to.
pub fn count_prompt(piece: &str, entity_types: &[&str]) -> String {
    format!(
        "Count every mention of: {types} in the following text. Repeated mentions of the same entity count separately. \
         Respond with a JSON array of one object: [{{\"count\": <the number>}}].

Text:
\"\"\"
{piece}
\"\"\"",
        types = asked_for(entity_types),
    )
}
