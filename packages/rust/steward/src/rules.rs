//! The rules, and what a resource lacks by one (STEWARD.md § The rules).
//!
//! A rule is carried out as Protocol's table states it, and so is a word that
//! is defined: nothing here goes by the name of either. A fact alone is code
//! of its own. Each word says one thing of one resource, and of what its
//! display holds, of which there is at most one. So a rule has at most one
//! case for each resource: its parts are each so or not, and nothing is
//! searched for. A rule or a definition for which that would not do, as one
//! about two resources at once, is refused when it is read, and not carried
//! out in part.

use jiff::SignedDuration;
use serde_json::Value;
use std::collections::BTreeSet;
use std::fmt;
use xynolog::media_types::{MEDIA_TYPES, TextSource, base_media_type, text_source_of};
use xynolog::resources::primary_representation;
use xynolog::service_tables::{steward_rules, steward_words};
use xynolog::types::{
    AnchoredTextJobParams, DerivedTextMediaType, JobRule, JobType, JobYield, RepresentationRel,
    ResourceDescriptor, ResourceDescriptorRepresentations, ResourceId, StewardRulePart,
    StewardRulesDefinitionsItem, StewardRulesRulesItem, StewardRulesRulesItemForWord as Person,
    StewardWords, StewardWordsFactsItemOfItem as Kind, StewardWordsFactsItemWord as Fact,
    YieldJobDescription,
};

/// What a resource's display holds now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Content {
    /// Without its parameters, and in lower case.
    media_type: String,
    pub checksum: String,
}

impl Content {
    /// The content of `checksum`, whose media type the record has as `format`.
    pub fn new(format: &str, checksum: &str) -> Content {
        Content {
            media_type: base_media_type(format),
            checksum: checksum.to_owned(),
        }
    }
}

/// What the record holds of one resource, as far as the words say it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Facts {
    pub resource_id: ResourceId,
    pub archived: bool,
    /// None for a resource with no display.
    pub display: Option<Content>,
    /// The content each of its anchored texts was read from, by its checksum.
    pub texts: BTreeSet<String>,
}

impl Facts {
    /// What a resource's description says of it.
    pub fn of(resource: &ResourceDescriptor) -> Facts {
        let representations = match &resource.representations {
            ResourceDescriptorRepresentations::Representation(only) => std::slice::from_ref(only),
            ResourceDescriptorRepresentations::List(several) => several.as_slice(),
        };
        Facts {
            resource_id: resource.id.clone(),
            archived: resource.archived == Some(true),
            display: primary_representation(resource)
                .map(|display| Content::new(&display.media_type, &display.checksum)),
            texts: representations
                .iter()
                .filter(|held| held.rel == Some(RepresentationRel::AnchoredText))
                .filter_map(|text| text.content_checksum.clone())
                .collect(),
        }
    }

    /// Whether `fact` is so of the resource, and of what its display holds.
    fn has(&self, fact: Fact) -> bool {
        let is_of_display =
            |is_so: &dyn Fn(&Content) -> bool| self.display.as_ref().is_some_and(is_so);
        match fact {
            Fact::Resource => true,
            Fact::Archived => self.archived,
            Fact::Content => self.display.is_some(),
            Fact::Decoded => {
                is_of_display(&|content| text_source_of(&content.media_type) == TextSource::Decode)
            }
            Fact::Derived => {
                is_of_display(&|content| text_source_of(&content.media_type) == TextSource::Derived)
            }
            Fact::Anchored => is_of_display(&|content| self.texts.contains(&content.checksum)),
        }
    }
}

/// What a word says: a fact, or, of one that is defined, each way for it to
/// be so.
#[derive(Debug, Clone)]
enum Word {
    Fact(Fact),
    Defined(Vec<Vec<Part>>),
}

/// One part of the left side of a rule, or of a way: a word, and whether it
/// must not be so.
#[derive(Debug, Clone)]
struct Part {
    denied: bool,
    word: Word,
}

impl Word {
    fn is_so(&self, facts: &Facts) -> bool {
        match self {
            Word::Fact(fact) => facts.has(*fact),
            Word::Defined(ways) => ways.iter().any(|way| are_so(way, facts)),
        }
    }
}

fn are_so(parts: &[Part], facts: &Facts) -> bool {
    parts
        .iter()
        .all(|part| part.word.is_so(facts) != part.denied)
}

/// A rule or a definition this Steward cannot carry out, and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unread {
    what: String,
    why: String,
}

impl fmt::Display for Unread {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} cannot be carried out: {}", self.what, self.why)
    }
}

impl std::error::Error for Unread {}

/// The variables of a rule, or of a way: the one resource it is about, and
/// the one content.
#[derive(Default)]
struct Variables<'a> {
    resource: Option<&'a str>,
    content: Option<&'a str>,
}

impl<'a> Variables<'a> {
    /// Take the variables of one part, each of the kind its word has there.
    /// Whether they are the ones taken before, and none is of both kinds.
    fn take(&mut self, kinds: &[Kind], of: &'a [String]) -> bool {
        kinds.len() == of.len()
            && kinds.iter().zip(of).all(|(kind, name)| {
                let (held, other) = match kind {
                    Kind::Resource => (&mut self.resource, self.content),
                    Kind::Content => (&mut self.content, self.resource),
                };
                other != Some(name) && *held.get_or_insert(name) == name
            })
    }

    /// What kind of thing the variable `name` is, where a part has said it.
    fn kind(&self, name: &str) -> Option<Kind> {
        let of = |held: Option<&str>, kind| (held == Some(name)).then_some(kind);
        of(self.resource, Kind::Resource).or_else(|| of(self.content, Kind::Content))
    }

    /// Whether each of them is one of `names`.
    fn are_among(&self, names: &[String]) -> bool {
        [self.resource, self.content]
            .into_iter()
            .flatten()
            .all(|variable| names.iter().any(|name| name == variable))
    }
}

/// One word a rule can be made of, and the kind of thing it takes in each
/// place.
#[derive(Debug, Clone)]
struct Known {
    name: String,
    of: Vec<Kind>,
    word: Word,
}

/// The words a rule can be made of.
#[derive(Debug, Clone)]
pub struct Words(Vec<Known>);

impl Words {
    /// The facts of `words`, and what `definitions` make of them. A word is
    /// defined by those before it.
    pub fn read(
        words: &StewardWords,
        definitions: &[StewardRulesDefinitionsItem],
    ) -> Result<Words, Unread> {
        let facts = words.facts.iter().map(|fact| Known {
            name: fact.word.as_str().to_owned(),
            of: fact.of.clone(),
            word: Word::Fact(fact.word),
        });
        let mut read = Words(facts.collect());
        for definition in definitions {
            let word = read.defined(definition).map_err(|why| Unread {
                what: format!("the definition of {}", definition.word),
                why,
            })?;
            read.0.push(word);
        }
        Ok(read)
    }

    fn named(&self, name: &str) -> Option<&Known> {
        self.0.iter().find(|known| known.name == name)
    }

    /// `stated`, each of its variables put with those `variables` has.
    fn parts<'a>(
        &self,
        stated: &'a [StewardRulePart],
        variables: &mut Variables<'a>,
    ) -> Result<Vec<Part>, String> {
        let read = |part: &'a StewardRulePart| {
            Ok(Part {
                denied: part.not.is_some(),
                word: self.said(&part.word, &part.of, variables)?,
            })
        };
        stated.iter().map(read).collect()
    }

    /// What `word` says of `of`.
    fn said<'a>(
        &self,
        word: &str,
        of: &'a [String],
        variables: &mut Variables<'a>,
    ) -> Result<Word, String> {
        let known = self
            .named(word)
            .ok_or_else(|| format!("no word before it is {word}"))?;
        if !variables.take(&known.of, of) {
            return Err("it is not about one resource and one content of it".to_owned());
        }
        Ok(known.word.clone())
    }

    /// The word `definition` defines, by the words there are.
    fn defined(&self, definition: &StewardRulesDefinitionsItem) -> Result<Known, String> {
        if self.named(&definition.word).is_some() {
            return Err("there is a word of that name".to_owned());
        }
        let mut kinds: Option<Vec<Kind>> = None;
        let mut ways = Vec::new();
        for way in &definition.ways {
            let mut variables = Variables::default();
            ways.push(self.parts(&way.r#where, &mut variables)?);
            if !variables.are_among(&definition.of) {
                return Err(format!("{} is of something else than the word", way.name));
            }
            let of = definition.of.iter().map(|name| variables.kind(name));
            let of: Vec<Kind> = of
                .collect::<Option<_>>()
                .ok_or_else(|| format!("{} does not say what each of its things is", way.name))?;
            if *kinds.get_or_insert_with(|| of.clone()) != of {
                return Err("two of its ways are not of the same things".to_owned());
            }
        }
        Ok(Known {
            name: definition.word.clone(),
            of: kinds.ok_or("it has no way to be so")?,
            word: Word::Defined(ways),
        })
    }
}

/// One rule, read.
#[derive(Debug, Clone)]
pub struct Rule {
    pub name: String,
    r#where: Vec<Part>,
    holds: Word,
    /// How many of its jobs for one thing may end for a passing reason.
    pub retry_count: u64,
    pub retry_every: SignedDuration,
}

/// The rules, each as a job names it, and after how many failures in a row
/// one pauses.
#[derive(Debug, Clone)]
pub struct Rules {
    pub rules: Vec<(JobRule, Rule)>,
    pub pause_after_count: u64,
}

impl Rules {
    /// The rules Protocol states, by the words it defines.
    pub fn stated() -> Result<Rules, Unread> {
        let table = steward_rules().expect("the SDK holds the table of the rules");
        let words = steward_words().expect("the SDK holds the table of the words");
        let words = Words::read(&words, &table.definitions)?;
        let read = |stated: &StewardRulesRulesItem| {
            let rule = Rule::read(stated, &words)?;
            let named = serde_json::from_value(Value::String(rule.name.clone())).map_err(|_| {
                Rule::unread(&rule.name, "no job can say that it asked for it".to_owned())
            })?;
            Ok((named, rule))
        };
        Ok(Rules {
            rules: table.rules.iter().map(read).collect::<Result<_, _>>()?,
            pause_after_count: table.pause_after_count,
        })
    }
}

impl Rule {
    /// The rule a row states, of these words.
    pub fn read(stated: &StewardRulesRulesItem, words: &Words) -> Result<Rule, Unread> {
        Rule::read_by(stated, words).map_err(|why| Rule::unread(&stated.name, why))
    }

    fn unread(name: &str, why: String) -> Unread {
        Unread {
            what: format!("the rule {name}"),
            why,
        }
    }

    fn read_by(stated: &StewardRulesRulesItem, words: &Words) -> Result<Rule, String> {
        let mut variables = Variables::default();
        let rule = Rule {
            name: stated.name.clone(),
            r#where: words.parts(&stated.r#where, &mut variables)?,
            holds: words.said(&stated.holds.word, &stated.holds.of, &mut variables)?,
            retry_count: stated.retry.count,
            retry_every: i64::try_from(stated.retry.every_ms)
                .map(SignedDuration::from_millis)
                .expect("a time the wire can state"),
        };
        let is_of_one = variables.take(&[Kind::Resource, Kind::Content], &stated.make.of)
            && match stated.r#for.word {
                Person::Creator => variables.take(&[Kind::Resource], &stated.r#for.of),
            };
        if !is_of_one {
            return Err("it is not about one resource and one content of it".to_owned());
        }
        if !rule.is_of_the_display() {
            return Err("nothing in it says that the content is the display's".to_owned());
        }
        match (stated.make.job_type, stated.make.yields) {
            (JobType::Yield, Some(JobYield::AnchoredText)) => {}
            (JobType::Yield, Some(JobYield::Resource) | None) | (JobType::Mark, _) => {
                return Err("it asks for a job that no rule asks for".to_owned());
            }
        }
        match rule.lacking_no_job() {
            None => Ok(rule),
            Some(media_type) => Err(format!(
                "it would ask for the text of {media_type}, which no job makes"
            )),
        }
    }

    /// Whether a part of it says, and does not deny, that the content is what
    /// the display holds.
    fn is_of_the_display(&self) -> bool {
        self.r#where
            .iter()
            .any(|part| !part.denied && matches!(part.word, Word::Fact(Fact::Content)))
    }

    /// A media type of whose content it could be lacking what no job makes.
    /// What the words say goes by what is asked here and by nothing else, so
    /// a rule that is read never lacks a thing that cannot be asked for.
    fn lacking_no_job(&self) -> Option<&'static str> {
        let resource_id: ResourceId =
            serde_json::from_value(Value::String("any".to_owned())).expect("an id");
        let is_lacking = |media_type: &str| {
            let content = Content::new(media_type, "any");
            job_for(&resource_id, &content).is_none()
                && [false, true].into_iter().any(|archived| {
                    [None, Some(content.checksum.clone())]
                        .into_iter()
                        .any(|text| {
                            self.lacks(&Facts {
                                resource_id: resource_id.clone(),
                                archived,
                                display: Some(content.clone()),
                                texts: text.into_iter().collect(),
                            })
                            .is_some()
                        })
                })
        };
        MEDIA_TYPES
            .iter()
            .map(|row| row.media_type)
            .find(|media_type| is_lacking(media_type))
    }

    /// What the resource lacks by it: the content whose job is to be asked
    /// for. None where the left side is not so, and where the right side is.
    pub fn lacks<'a>(&self, facts: &'a Facts) -> Option<&'a Content> {
        facts
            .display
            .as_ref()
            .filter(|_| are_so(&self.r#where, facts) && !self.holds.is_so(facts))
    }
}

/// The job that gives `resource_id` the text of `content`, as a `job:create`
/// for it would say it. None for a media type whose text is not derived.
pub fn job_for(resource_id: &ResourceId, content: &Content) -> Option<YieldJobDescription> {
    let media_type: DerivedTextMediaType =
        serde_json::from_value(Value::String(content.media_type.clone())).ok()?;
    Some(YieldJobDescription {
        resource_id: Some(resource_id.clone()),
        ..YieldJobDescription::new(AnchoredTextJobParams::new(media_type).into())
    })
}
