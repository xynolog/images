//! The spec a service is built against, embedded when it is compiled: the
//! protocol's OpenAPI document, the Archivist's, and their component schemas
//! as validators, each compiled when it is first asked for, all as the SDK
//! holds their texts (`xynolog::schema_texts`), and each bus channel's facts,
//! the schema its payload is validated against and who may emit it among them,
//! as the SDK states them (`xynolog::channels::CHANNEL_FACTS`).

use jsonschema::error::ValidationErrorKind;
use jsonschema::paths::Location;
use jsonschema::{Draft, Registry, ValidationError, Validator};
use serde_json::{Value, json};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fmt::{self, Display};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use xynolog::channels::{CHANNEL_FACTS, ChannelDelivery, ChannelEffect, MayEmit};
use xynolog::schema_texts::{ARCHIVIST_OPENAPI, GATEWAY_OPENAPI, SERVICE_SCHEMAS};

/// What the component schemas are known by among themselves, so that a `$ref`
/// can name one from outside them. Nothing is fetched from it.
const SCHEMAS: &str = "urn:xynolog:service-schemas";

const RELEASE: &str = include_str!("../../../../version.json");

static VERSION: OnceLock<String> = OnceLock::new();

/// The release this build is: version.json's `version`.
pub fn version() -> &'static str {
    VERSION.get_or_init(|| {
        let release: Value = serde_json::from_str(RELEASE)
            .unwrap_or_else(|e| panic!("the embedded version.json: {e}"));
        release["version"]
            .as_str()
            .unwrap_or_else(|| panic!("the embedded version.json states no version"))
            .to_owned()
    })
}

pub const HTTP_METHODS: [&str; 8] = [
    "get", "put", "post", "delete", "options", "head", "patch", "trace",
];

/// A channel the bus registry declares, as an emit on it is admitted.
#[derive(Debug, Clone, Copy)]
pub struct Declared {
    /// Who may emit it through the gateway.
    pub may_emit: MayEmit,
    /// The schema its payload is validated against; none where it is not validated.
    pub schema: Option<&'static str>,
}

pub struct Spec {
    pub document: Value,
    pub archivist: Value,
    /// The most bytes a frame sent on the bus may be: `POST /bus/emit`'s
    /// `x-xynolog-limits.maxBodyBytes`.
    pub largest_message: usize,
    /// The component schemas, each under `definitions`.
    schemas: Arc<Value>,
    /// Those same schemas, as each validator is compiled from them.
    registry: Registry<'static>,
    /// The validators asked for so far, each by the pointer it was asked by.
    /// Compiling every one there could be takes longer than the rest of a
    /// service's start, and a service asks for few of them.
    compiled: Mutex<HashMap<String, Arc<Validator>>>,
    channels: HashMap<&'static str, Declared>,
    correlated: HashSet<String>,
    writes: HashSet<String>,
}

static SPEC: OnceLock<Spec> = OnceLock::new();

/// The spec, parsed once. Everything in it is checked by this crate's tests,
/// so a failure here is a build that should not exist.
pub fn spec() -> &'static Spec {
    SPEC.get_or_init(|| Spec::parse().unwrap_or_else(|e| panic!("the embedded spec: {e}")))
}

impl Spec {
    fn parse() -> Result<Spec, String> {
        let document: Value = serde_json::from_str(GATEWAY_OPENAPI).map_err(|e| e.to_string())?;
        let archivist: Value =
            serde_json::from_str(ARCHIVIST_OPENAPI).map_err(|e| e.to_string())?;
        let largest_message =
            document["paths"]["/bus/emit"]["post"]["x-xynolog-limits"]["maxBodyBytes"]
                .as_u64()
                .and_then(|bytes| usize::try_from(bytes).ok())
                .ok_or("the gateway's API states no maxBodyBytes for post /bus/emit")?;
        let schemas: Arc<Value> =
            Arc::new(serde_json::from_str(SERVICE_SCHEMAS).map_err(|e| e.to_string())?);
        let registry = Registry::new()
            .draft(Draft::Draft7)
            .add(SCHEMAS, schemas.clone())
            .and_then(|schemas| schemas.prepare())
            .map_err(|e| e.to_string())?;

        let channels = CHANNEL_FACTS
            .iter()
            .map(|&(channel, facts)| {
                let declared = Declared {
                    may_emit: facts.may_emit,
                    schema: facts.validate,
                };
                (channel, declared)
            })
            .collect();
        let correlated = CHANNEL_FACTS
            .iter()
            .filter(|(_, facts)| facts.delivery == Some(ChannelDelivery::Correlated))
            .map(|(channel, _)| (*channel).to_owned())
            .collect();
        let writes = CHANNEL_FACTS
            .iter()
            .filter(|(_, facts)| facts.effect == Some(ChannelEffect::Writes))
            .map(|(channel, _)| (*channel).to_owned())
            .collect();

        Ok(Spec {
            document,
            archivist,
            largest_message,
            schemas,
            registry,
            compiled: Mutex::default(),
            channels,
            correlated,
            writes,
        })
    }

    /// The validator of a component schema, by its name, or of a part of one,
    /// by the pointer that goes on from the name
    /// (`Annotation/properties/instrument`); one the spec does not declare is
    /// a programming error. It is compiled when it is first asked for.
    pub fn validator(&self, schema: &str) -> Arc<Validator> {
        if let Some(validator) = self.compiled().get(schema) {
            return validator.clone();
        }
        let validator = self
            .compile(schema)
            .unwrap_or_else(|e| panic!("the spec's schema {schema}: {e}"));
        let validator = Arc::new(validator);
        self.compiled().insert(schema.to_owned(), validator.clone());
        validator
    }

    fn compiled(&self) -> MutexGuard<'_, HashMap<String, Arc<Validator>>> {
        self.compiled.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The validator of one schema, with every schema a `$ref` from it follows.
    fn compile(&self, schema: &str) -> Result<Validator, ValidationError<'static>> {
        jsonschema::options()
            .with_draft(Draft::Draft7)
            .should_validate_formats(true)
            .with_registry(&self.registry)
            .build(&json!({ "$ref": format!("{SCHEMAS}#/definitions/{schema}") }))
    }

    /// Each member a component schema requires of an object, by its name, with
    /// the validator of what it must be; one the spec does not declare is a
    /// programming error.
    pub fn required(&self, schema: &str) -> Vec<(&str, Arc<Validator>)> {
        self.schema_at(&format!("/definitions/{schema}/required"))
            .as_array()
            .unwrap_or_else(|| panic!("the schema {schema} requires no list of members"))
            .iter()
            .filter_map(Value::as_str)
            .map(|member| {
                let shape = self.validator(&format!("{schema}/properties/{member}"));
                (member, shape)
            })
            .collect()
    }

    /// The schema at `path`, a pointer from the root of the embedded schemas.
    fn schema_at(&self, path: &str) -> &Value {
        self.schemas
            .pointer(path)
            .unwrap_or_else(|| panic!("the spec declares no schema at {path}"))
    }

    /// The faults `errors`, one validator's of one value, tell of.
    /// A value that has none of the shapes it may have is told so once: where
    /// each shape refuses it at a place that another of the errors finds a
    /// fault at, that fault is the one.
    fn faults(&self, errors: &[ValidationError<'_>]) -> Vec<Fault> {
        let told: Vec<Told<'_>> = errors.iter().map(|error| self.told(error)).collect();
        let is_told = |place: &Location| {
            told.iter().any(|told| match told {
                Told::Faults(faults) => faults.iter().any(|fault| fault.place == *place),
                Told::NoShape { .. } => false,
            })
        };
        let left_to_tell: Vec<bool> = told
            .iter()
            .map(|told| match told {
                Told::Faults(_) => true,
                Told::NoShape { refusals, .. } => !refusals
                    .iter()
                    .all(|shape| shape.iter().any(|refusal| is_told(refusal.instance_path()))),
            })
            .collect();
        told.into_iter()
            .zip(left_to_tell)
            .filter(|(_, left)| *left)
            .flat_map(|(told, _)| match told {
                Told::Faults(faults) => faults,
                Told::NoShape { fault, .. } => vec![fault],
            })
            .collect()
    }

    /// What one of those errors tells. A value that has none of the shapes it
    /// may have is given the faults of the one it says it has; where it says
    /// none of them, or more than one, that is its one fault.
    fn told<'e>(&self, error: &'e ValidationError<'_>) -> Told<'e> {
        let place = error.instance_path();
        let (ValidationErrorKind::AnyOf { context: refusals }
        | ValidationErrorKind::OneOfNotValid { context: refusals }) = error.kind()
        else {
            return Told::Faults(vec![Fault::at(place, error.masked())]);
        };
        // From the root of the embedded schemas: every validator follows a
        // `$ref` to its own schema first.
        let path = error.schema_path().as_str();
        let (parent, keyword) = path
            .rsplit_once('/')
            .unwrap_or_else(|| panic!("{path} names no keyword"));
        let parent = self.schema_at(parent);
        let shapes = parent[keyword]
            .as_array()
            .unwrap_or_else(|| panic!("the spec lists no shapes at {path}"));
        let discriminator = &parent["discriminator"];
        let shape = match (
            discriminator["propertyName"].as_str(),
            discriminator["mapping"].as_object(),
            error.instance().as_object(),
        ) {
            (Some(member), Some(mapping), Some(object)) => {
                let Some(said) = object.get(member) else {
                    let missing = format!("{} is a required property", json!(member));
                    return Told::Faults(vec![Fault::at(place, missing)]);
                };
                let Some(component) = said.as_str().and_then(|said| mapping.get(said)) else {
                    let known: Vec<String> =
                        mapping.keys().map(|name| json!(name).to_string()).collect();
                    let unknown = format!("value is none of {}", known.join(", "));
                    return Told::Faults(vec![Fault::at(&place.join(member), unknown)]);
                };
                shapes.iter().position(|shape| shape["$ref"] == *component)
            }
            _ => self.shape_left(shapes, refusals, error.instance(), place),
        };
        match shape {
            Some(shape) => Told::Faults(self.faults(&refusals[shape])),
            None => Told::NoShape {
                fault: Fault::at(place, error.masked()),
                refusals,
            },
        }
    }

    /// The one of `shapes` the value at `place` has, by what it is and holds,
    /// where `refusals` are each shape's of it. Its JSON type rules out a shape
    /// of another type; a member it has, a shape without that member, where
    /// another has it; and what the member holds, a shape that refuses it,
    /// where another takes it. None where that leaves none, or several.
    fn shape_left(
        &self,
        shapes: &[Value],
        refusals: &[Vec<ValidationError<'static>>],
        value: &Value,
        place: &Location,
    ) -> Option<usize> {
        let mut left: Vec<usize> = (0..shapes.len())
            .filter(|&shape| !is_of_another_type(&refusals[shape], place))
            .collect();
        for member in value.as_object().into_iter().flat_map(|held| held.keys()) {
            let held_at = place.join(member);
            let having: Vec<usize> = (0..shapes.len())
                .filter(|&shape| self.has_member(&shapes[shape], member))
                .collect();
            let taking: Vec<usize> = having
                .iter()
                .copied()
                .filter(|&shape| !refuses_at(&refusals[shape], &held_at))
                .collect();
            let fitting = if taking.is_empty() { having } else { taking };
            if !fitting.is_empty() {
                left.retain(|shape| fitting.contains(shape));
            }
        }
        match left[..] {
            [shape] => Some(shape),
            _ => None,
        }
    }

    /// `shape` declares `member`, itself or in a schema it is made of.
    fn has_member(&self, shape: &Value, member: &str) -> bool {
        if let Some(reference) = shape["$ref"].as_str() {
            return self.has_member(self.schema_at(reference.trim_start_matches('#')), member);
        }
        shape["properties"].get(member).is_some()
            || ["allOf", "anyOf", "oneOf"]
                .iter()
                .filter_map(|keyword| shape[*keyword].as_array())
                .flatten()
                .any(|part| self.has_member(part, member))
    }

    /// The channel, when the registry declares it.
    pub fn channel(&self, channel: &str) -> Option<Declared> {
        self.channels.get(channel).copied()
    }

    /// A reply channel: delivered only to the client whose request it answers.
    pub fn is_correlated(&self, channel: &str) -> bool {
        self.correlated.contains(channel)
    }

    pub fn correlated_channels(&self) -> Vec<String> {
        let mut channels: Vec<String> = self.correlated.iter().cloned().collect();
        channels.sort();
        channels
    }

    /// Emitting `channel` changes the knowledge base.
    pub fn writes(&self, channel: &str) -> bool {
        self.writes.contains(channel)
    }

    /// Every operation `document` declares, as (method, path).
    pub fn operations_of(document: &Value) -> Vec<(String, String)> {
        let mut out = Vec::new();
        if let Some(paths) = document["paths"].as_object() {
            for (path, item) in paths {
                let Some(item) = item.as_object() else {
                    continue;
                };
                for method in item.keys().filter(|m| HTTP_METHODS.contains(&m.as_str())) {
                    out.push((method.to_uppercase(), path.clone()));
                }
            }
        }
        out
    }
}

/// Every problem `instance` has against `schema`, a component or a part of one
/// as `Spec::validator` takes it, as one line: what the 400 says. Each is given
/// by its place, and names a member where one is missing or not allowed; none
/// repeats a value `instance` holds.
pub fn problems(schema: &str, instance: &Value) -> Option<String> {
    let spec = spec();
    let validator = spec.validator(schema);
    let errors: Vec<ValidationError<'_>> = validator.iter_errors(instance).collect();
    if errors.is_empty() {
        return None;
    }
    let faults: Vec<String> = spec.faults(&errors).iter().map(Fault::to_string).collect();
    Some(faults.join("; "))
}

/// What is wrong at a place in a payload. It is shown as a refusal says it.
struct Fault {
    place: Location,
    wrong: String,
}

impl Fault {
    fn at(place: &Location, wrong: impl Display) -> Fault {
        Fault {
            place: place.clone(),
            wrong: wrong.to_string(),
        }
    }
}

impl Display for Fault {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let at = if self.place.is_empty() {
            "root"
        } else {
            self.place.as_str()
        };
        write!(f, "{at}: {}", self.wrong)
    }
}

/// What one error of a value tells.
enum Told<'e> {
    Faults(Vec<Fault>),
    /// The value has none of the shapes it may have, and does not say which it
    /// is to have. `refusals` are each shape's of it.
    NoShape {
        fault: Fault,
        refusals: &'e [Vec<ValidationError<'static>>],
    },
}

/// `refusals`, one shape's of the value at `place`, refuse its JSON type: that
/// of the shape, or of each shape the shape may itself have.
fn is_of_another_type(refusals: &[ValidationError<'_>], place: &Location) -> bool {
    refusals.iter().any(|refusal| {
        refusal.instance_path() == place
            && match refusal.kind() {
                ValidationErrorKind::Type { .. } => true,
                ValidationErrorKind::AnyOf { context }
                | ValidationErrorKind::OneOfNotValid { context } => context
                    .iter()
                    .all(|refusals| is_of_another_type(refusals, place)),
                _ => false,
            }
    })
}

/// One of `refusals` is of what is at `place`, or of something within it.
fn refuses_at(refusals: &[ValidationError<'_>], place: &Location) -> bool {
    refusals.iter().any(|refusal| {
        refusal
            .instance_path()
            .as_str()
            .strip_prefix(place.as_str())
            .is_some_and(|within| within.is_empty() || within.starts_with('/'))
    })
}

/// A path's shape, parameter names aside.
fn shape(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let mut in_parameter = false;
    for c in path.chars() {
        match c {
            '{' => {
                in_parameter = true;
                out.push_str("{}");
            }
            '}' => in_parameter = false,
            _ if in_parameter => {}
            _ => out.push(c),
        }
    }
    out
}

/// Every difference between the routes a service serves and the operations
/// `document` declares: a route the spec does not declare, or a declared
/// operation nothing serves. A service compares its route table before it
/// listens, and refuses to serve on any difference.
pub fn route_mismatches<'a>(
    document: &Value,
    served: impl IntoIterator<Item = (&'a str, &'a str)>,
) -> Vec<String> {
    let declared: BTreeSet<String> = Spec::operations_of(document)
        .into_iter()
        .map(|(m, p)| format!("{m} {}", shape(&p)))
        .collect();
    let served: BTreeSet<String> = served
        .into_iter()
        .map(|(m, p)| format!("{m} {}", shape(p)))
        .collect();
    let mut problems: Vec<String> = served
        .difference(&declared)
        .map(|op| format!("{op} is served, and the spec does not declare it"))
        .collect();
    problems.extend(
        declared
            .difference(&served)
            .map(|op| format!("{op} is declared, and nothing serves it")),
    );
    problems
}

#[cfg(test)]
mod tests {
    use super::*;

    // Every component schema compiles, with every schema a $ref from it
    // follows: one that cannot fails here, never at boot or on a request.
    #[test]
    fn every_component_schema_compiles() {
        let spec = spec();
        if let Err(error) = jsonschema::draft7::meta::validate(&spec.schemas) {
            panic!("the spec's schemas are not JSON Schema draft 7: {error}");
        }
        let components = spec
            .schema_at("/definitions")
            .as_object()
            .expect("the components are an object's members");
        assert!(
            !components.is_empty(),
            "the spec declares no component schemas"
        );
        for name in components.keys() {
            if let Err(error) = spec.compile(name) {
                panic!(
                    "the spec's schema {name} does not compile (a $ref it follows may be at fault): {error}"
                );
            }
        }
    }

    // A service reads the spec before it listens, and compiling every schema
    // in it is most of what a start would take.
    #[test]
    fn a_schema_is_compiled_when_it_is_first_asked_for() {
        let spec = Spec::parse().expect("the embedded spec is read");
        assert_eq!(spec.compiled().len(), 0, "reading the spec compiles some");
        let first = spec.validator(INSTRUMENT);
        let again = spec.validator(INSTRUMENT);
        assert!(Arc::ptr_eq(&first, &again), "it is compiled once");
        assert_eq!(spec.compiled().len(), 1, "no other schema is compiled");
    }

    #[test]
    fn every_channel_is_validated_against_a_schema_the_spec_declares() {
        let spec = spec();
        for (channel, declared) in &spec.channels {
            if let Some(schema) = declared.schema {
                assert!(
                    spec.schemas
                        .pointer(&format!("/definitions/{schema}"))
                        .is_some(),
                    "the bus registry validates {channel} against {schema}, which the spec does not declare"
                );
            }
        }
    }

    /// The schema a payload sent on `channel` is held to.
    fn sent_on(channel: &str) -> &'static str {
        spec()
            .channel(channel)
            .and_then(|declared| declared.schema)
            .unwrap_or_else(|| panic!("the bus registry validates nothing sent on {channel}"))
    }

    /// Each fault `problems` gives of `instance`, as its place and its words.
    fn told(schema: &str, instance: &Value) -> Vec<(String, String)> {
        problems(schema, instance)
            .unwrap_or_else(|| panic!("{schema} finds nothing wrong"))
            .split("; ")
            .map(|fault| {
                let (place, words) = fault
                    .split_once(": ")
                    .unwrap_or_else(|| panic!("a fault with no place: {fault}"));
                (place.to_owned(), words.to_owned())
            })
            .collect()
    }

    /// The one fault `problems` gives of `instance`.
    fn told_once(why: &str, schema: &str, instance: &Value) -> (String, String) {
        let mut told = told(schema, instance);
        assert_eq!(told.len(), 1, "{why}: one fault, and not {told:?}");
        told.remove(0)
    }

    /// `members` over `under`'s.
    fn with(under: Value, members: Value) -> Value {
        let (Value::Object(mut all), Value::Object(members)) = (under, members) else {
            panic!("members are laid over an object's");
        };
        all.extend(members);
        Value::Object(all)
    }

    /// The end of an attempt, as `outcome` says it went.
    fn settled(outcome: &str) -> Value {
        json!({ "jobId": "job-1", "attempt": 1, "outcome": outcome })
    }

    /// A job on `res-1` asked for, with `params`.
    fn asked_for(job_type: &str, params: Value) -> Value {
        let job = json!({ "jobType": job_type, "resourceId": "res-1", "params": params });
        json!({ "key": "a-key", "job": job })
    }

    /// A comment asked for on what `selector` selects, with `body`.
    fn commented(selector: Value, body: Value) -> Value {
        json!({
            "resourceId": "res-1",
            "request": {
                "motivation": "commenting",
                "target": { "source": "res-1", "selector": selector },
                "body": body,
            },
        })
    }

    fn quotation() -> Value {
        json!({ "type": "TextQuoteSelector", "exact": "a" })
    }

    fn words() -> Value {
        json!({ "type": "TextualBody", "value": "Words." })
    }

    /// A gathered context with `focus`, and nothing gathered around it.
    fn gathered(focus: Value) -> Value {
        json!({ "focus": focus, "graph": { "nodes": [], "edges": [] }, "metadata": {} })
    }

    /// A resource asked for from `annotation`, which its context holds whole.
    fn made_from(annotation: Value) -> Value {
        let context = gathered(json!({
            "kind": "annotation",
            "annotation": annotation,
            "sourceResource": {
                "@context": "https://schema.org",
                "@id": "res-1",
                "name": "The source",
                "representations": [{ "mediaType": "text/plain", "rel": "display", "checksum": "ab12" }],
            },
        }));
        let params = json!({
            "yields": "resource",
            "title": "A generated resource",
            "storageUri": "file://generated/a.md",
            "context": context,
        });
        json!({ "key": "a-key", "job": { "jobType": "yield", "params": params } })
    }

    /// A payload with one mistake in it, in a part that is one of several
    /// shapes and says which.
    struct Mistaken {
        why: &'static str,
        schema: &'static str,
        /// The payload, around the part.
        payload: fn(Value) -> Value,
        /// The part's place in the payload: empty, the payload itself.
        at: &'static str,
        part: Value,
        /// The shape the part says it is.
        shape: &'static str,
        /// The mistake's place in the part: empty, the part itself.
        fault: &'static str,
        /// The member the fault names, where its place does not.
        names: Option<&'static str>,
    }

    fn mistaken() -> Vec<Mistaken> {
        vec![
            Mistaken {
                why: "an attempt completed that was none",
                schema: sent_on("job:settle"),
                payload: |end| end,
                at: "",
                part: with(settled("completed"), json!({ "attempt": 0 })),
                shape: "CompletedJobSettleCommand",
                fault: "/attempt",
                names: None,
            },
            Mistaken {
                why: "an attempt that failed having finished a number",
                schema: sent_on("job:settle"),
                payload: |end| end,
                at: "",
                part: with(
                    settled("failed"),
                    json!({ "error": "why", "completedUnits": [5] }),
                ),
                shape: "FailedJobSettleCommand",
                fault: "/completedUnits/0",
                names: None,
            },
            Mistaken {
                why: "a linking job asked for with no entity type",
                schema: sent_on("job:create"),
                payload: |params| asked_for("mark", params),
                at: "/job/params",
                part: json!({ "motivation": "linking", "entityTypes": [] }),
                shape: "LinkingJobParams",
                fault: "/entityTypes",
                names: None,
            },
            Mistaken {
                why: "a text asked for of a picture, which has none",
                schema: sent_on("job:create"),
                payload: |params| asked_for("yield", params),
                at: "/job/params",
                part: json!({ "yields": "anchored-text", "mediaType": "image/png" }),
                shape: "AnchoredTextJobParams",
                fault: "/mediaType",
                names: None,
            },
            Mistaken {
                why: "a comment on a quotation that is a number",
                schema: sent_on("mark:create-request"),
                payload: |selector| commented(selector, words()),
                at: "/request/target/selector",
                part: json!({ "type": "TextQuoteSelector", "exact": 5 }),
                shape: "TextQuoteSelector",
                fault: "/exact",
                names: None,
            },
            Mistaken {
                why: "a comment whose second body links to nothing",
                schema: sent_on("mark:create-request"),
                payload: |second| commented(quotation(), json!([words(), second])),
                at: "/request/body/1",
                part: json!({ "type": "SpecificResource" }),
                shape: "SpecificResource",
                fault: "",
                names: Some("source"),
            },
            Mistaken {
                why: "a completion that found less than nothing",
                schema: sent_on("job:settle"),
                payload: |result| with(settled("completed"), json!({ "result": result })),
                at: "/result",
                part: json!({ "found": -1 }),
                shape: "MarkJobDone",
                fault: "/found",
                names: None,
            },
            Mistaken {
                why: "a resource asked for from an annotation whose maker names a model",
                schema: sent_on("job:create"),
                payload: made_from,
                at: "/job/params/context/focus/annotation",
                part: json!({
                    "@context": "http://www.w3.org/ns/anno.jsonld",
                    "type": "Annotation",
                    "id": "ann-1",
                    "motivation": "highlighting",
                    "target": { "source": "res-1" },
                    "created": "2026-01-01T00:00:00.000Z",
                    "generator": {
                        "@type": "Software",
                        "@id": "did:web:example.org:agents:a-worker",
                        "model": "a-model",
                    },
                }),
                shape: "Annotation",
                fault: "/generator",
                names: Some("model"),
            },
            // Both shapes of a focus have the one member it holds, and only
            // what it holds there says which it is.
            Mistaken {
                why: "a context gathered around a resource it does not hold",
                schema: "GatheredContext",
                payload: gathered,
                at: "/focus",
                part: json!({ "kind": "resource" }),
                shape: "GatheredContext/properties/focus/oneOf/1",
                fault: "",
                names: Some("resource"),
            },
            // The shape it says it has is one of the several that one of the
            // two shapes of what a comment may say itself has.
            Mistaken {
                why: "a comment whose one body links to nothing",
                schema: sent_on("mark:create-request"),
                payload: |body| commented(quotation(), body),
                at: "/request/body",
                part: json!({ "type": "SpecificResource" }),
                shape: "SpecificResource",
                fault: "",
                names: Some("source"),
            },
        ]
    }

    /// The place `below` the place `at`, as a refusal gives it.
    fn place(at: &str, below: &str) -> String {
        match format!("{at}{below}") {
            root if root.is_empty() => "root".to_owned(),
            place => place,
        }
    }

    // TRANSPORT-HTTP.md, "A payload that may have several shapes is told what
    // is wrong with the one it says it has": in the words, and at the place,
    // the shape itself refuses it by.
    #[test]
    fn a_payload_is_told_what_is_wrong_with_the_shape_it_says_it_is() {
        for case in mistaken() {
            let why = case.why;
            let (alone_at, alone) = told_once(why, case.shape, &case.part);
            assert_eq!(alone_at, place("", case.fault), "{why}, by its own shape");
            let (at, words) = told_once(why, case.schema, &(case.payload)(case.part));
            assert_eq!(at, place(case.at, case.fault), "{why}: {words}");
            assert_eq!(words, alone, "{why}");
            if let Some(member) = case.names {
                assert!(
                    words.contains(&format!("\"{member}\""))
                        || words.contains(&format!("'{member}'")),
                    "{why}: {member} is named: {words}"
                );
            }
        }
    }

    // A payload that says it is none of the shapes, or more than one, has one
    // fault: at the member that says it, or that it has none of them.
    #[test]
    fn a_payload_that_says_it_is_no_shape_is_told_so_once() {
        let mut unsaid = settled("completed");
        unsaid
            .as_object_mut()
            .expect("an end is an object")
            .remove("outcome");
        let both = json!({
            "found": -1,
            "declined": true,
            "reason": "no reason there is",
        });
        for (why, schema, payload, place) in [
            (
                "an attempt that ended as none does",
                sent_on("job:settle"),
                settled("abandoned"),
                "/outcome",
            ),
            (
                "an attempt that ended as a number",
                sent_on("job:settle"),
                with(settled("completed"), json!({ "outcome": 5 })),
                "/outcome",
            ),
            (
                "an end that says nothing of how it went",
                sent_on("job:settle"),
                unsaid,
                "root",
            ),
            (
                "a mark job asked for with a motivation no job has",
                sent_on("job:create"),
                asked_for("mark", json!({ "motivation": "bookmarking" })),
                "/job/params/motivation",
            ),
            (
                "a yield job asked for with what no job yields",
                sent_on("job:create"),
                asked_for("yield", json!({ "yields": "thumbnail" })),
                "/job/params/yields",
            ),
            (
                "a text asked for of no resource",
                sent_on("job:create"),
                json!({
                    "key": "a-key",
                    "job": {
                        "jobType": "yield",
                        "params": { "yields": "anchored-text", "mediaType": "application/pdf" },
                    },
                }),
                "/job",
            ),
            (
                "a completion that is counts and a decline at once",
                sent_on("job:settle"),
                with(settled("completed"), json!({ "result": both })),
                "/result",
            ),
            (
                "a comment whose body is a number",
                sent_on("mark:create-request"),
                commented(quotation(), json!(5)),
                "/request/body",
            ),
            (
                "an operation on a body that may be an addition or a removal",
                "BodyOperation",
                json!({ "op": "swap", "item": words() }),
                "root",
            ),
        ] {
            let (at, words) = told_once(why, schema, &payload);
            assert_eq!(at, place, "{why}: {words}");
        }
    }

    // The member that says which shape a payload is, is missed as any other is.
    #[test]
    fn the_member_that_says_the_shape_is_named_where_it_is_missing() {
        let schema = sent_on("job:settle");
        let without = |member: &str| {
            let mut end = settled("completed");
            end.as_object_mut()
                .expect("an end is an object")
                .remove(member)
                .expect("a member of an end");
            told_once(member, schema, &end)
        };
        let (at, words) = without("jobId");
        assert!(words.contains("\"jobId\""), "{words}");
        assert_eq!(
            without("outcome"),
            (at, words.replace("\"jobId\"", "\"outcome\""))
        );
    }

    #[test]
    fn two_mistakes_in_one_payload_are_both_told() {
        let twice = with(settled("completed"), json!({ "jobId": "", "attempt": 0 }));
        let places: BTreeSet<String> = told(sent_on("job:settle"), &twice)
            .into_iter()
            .map(|(place, _)| place)
            .collect();
        assert_eq!(
            places,
            BTreeSet::from(["/attempt".to_owned(), "/jobId".to_owned()])
        );
    }

    const INSTRUMENT: &str = "Annotation/properties/instrument";

    // A member no shape has rules out none, nor does one whose value none
    // takes, and a fault within a member is not one of the whole value's type.
    #[test]
    fn a_result_is_told_as_the_shape_it_is_nearest() {
        for (why, result) in [
            (
                "a member no shape has",
                json!({ "found": 1, "extra": true }),
            ),
            ("no shape takes what it has", json!({ "found": -1 })),
            ("a fault inside a member", json!({ "found": "three" })),
        ] {
            let told = problems("MarkJobResult", &result);
            assert!(told.is_some(), "{why}: nothing is refused");
            assert_eq!(told, problems("MarkJobDone", &result), "{why}");
        }
    }

    // An upload's form states its instrument as text, so what an annotation's
    // may be is asked for by itself.
    #[test]
    fn a_part_of_a_schema_is_asked_for_by_its_pointer() {
        assert_eq!(problems(INSTRUMENT, &json!([{ "name": "A pencil" }])), None);
        for (why, refused, place) in [
            ("an empty list", json!([]), "root"),
            (
                "one thing, and no list of them",
                json!({ "name": "A pencil" }),
                "root",
            ),
            ("a thing that is only its name", json!(["A pencil"]), "/0"),
            (
                "a thing with no name",
                json!([{ "provider": "ollama" }]),
                "/0",
            ),
            (
                "settings that set nothing",
                json!([{ "name": "gemma2:27b", "settings": {} }]),
                "/0/settings",
            ),
        ] {
            let (at, words) = told_once(why, INSTRUMENT, &refused);
            assert_eq!(at, place, "{why}: {words}");
        }
    }

    /// The names no setting may have, as an Instrument's schema refuses them.
    fn refused_names() -> Vec<String> {
        let names: Vec<String> = spec()
            .schema_at("/definitions/Instrument/properties/settings/allOf")
            .as_array()
            .expect("an Instrument's settings are held to a list of schemas")
            .iter()
            .flat_map(|refused| {
                refused["not"]["required"]
                    .as_array()
                    .unwrap_or_else(|| panic!("{refused} refuses no name"))
            })
            .map(|name| name.as_str().expect("a name is text").to_owned())
            .collect();
        assert!(!names.is_empty(), "a setting may have any name");
        names
    }

    // Whatever carries the instrument: a list by itself, a write, and the end
    // of an attempt, which has several shapes.
    #[test]
    fn a_refused_setting_is_named_and_what_it_holds_is_never_repeated() {
        const HELD: &str = "never-in-a-refusal";
        let mut settings: Vec<(String, Value)> = refused_names()
            .into_iter()
            .map(|name| (name, json!(HELD)))
            .collect();
        settings.extend([
            ("sampler".to_owned(), json!({ "kind": HELD })),
            ("stop".to_owned(), json!([HELD])),
            ("style".to_owned(), json!(HELD.repeat(100))),
        ]);
        for (name, held) in settings {
            let mut set = json!({ "temperature": 0 });
            set[&name] = held;
            let instrument = json!([{ "name": "gemma2:27b", "settings": set }]);
            let using = json!({ "instrument": instrument });
            for (schema, payload) in [
                (INSTRUMENT, instrument),
                (
                    sent_on("frame:add-entity-type"),
                    with(json!({ "tag": "Person" }), using.clone()),
                ),
                (
                    sent_on("job:settle"),
                    with(settled("completed"), using.clone()),
                ),
                (sent_on("job:settle"), with(settled("released"), using)),
            ] {
                let (at, words) = told_once(&name, schema, &payload);
                assert!(
                    at.ends_with(&format!("/settings/{name}"))
                        || (at.ends_with("/settings") && words.contains(&format!("\"{name}\""))),
                    "{schema} does not name the setting {name} at {at}"
                );
                assert!(
                    !words.contains(HELD),
                    "{schema} repeats what the setting {name} holds"
                );
            }
        }
    }

    /// The pointer of `schema`, which is at `at`, and of every schema in it,
    /// where what it takes may have several shapes.
    fn of_several_shapes(schema: &Value, at: &str) -> Vec<String> {
        let parts: Vec<(String, &Value)> = match schema {
            Value::Array(parts) => parts
                .iter()
                .enumerate()
                .map(|(index, part)| (index.to_string(), part))
                .collect(),
            Value::Object(parts) => parts
                .iter()
                .map(|(name, part)| (name.clone(), part))
                .collect(),
            _ => Vec::new(),
        };
        let mut found: Vec<String> = parts
            .into_iter()
            .flat_map(|(name, part)| of_several_shapes(part, &format!("{at}/{name}")))
            .collect();
        if schema["anyOf"].is_array() || schema["oneOf"].is_array() {
            found.push(at.to_owned());
        }
        found
    }

    // `Spec::faults` looks up each schema an error names, and a payload is
    // anybody's: whatever a schema refuses, wherever it lists several shapes,
    // is told of.
    #[test]
    fn whatever_a_schema_of_several_shapes_refuses_is_told() {
        let spec = spec();
        let schemas: Vec<String> = spec
            .schema_at("/definitions")
            .as_object()
            .expect("the components are an object's members")
            .iter()
            .flat_map(|(name, schema)| of_several_shapes(schema, name))
            .collect();
        assert!(
            !schemas.is_empty(),
            "the spec has no schema of several shapes"
        );
        for schema in schemas {
            for payload in [
                json!(null),
                json!(true),
                json!(0),
                json!(""),
                json!([]),
                json!([null]),
                json!([{}]),
                json!({}),
                json!({ "a/b~c": 0 }),
            ] {
                assert_eq!(
                    problems(&schema, &payload).is_none(),
                    spec.validator(&schema).is_valid(&payload),
                    "{schema}, of {payload}"
                );
            }
        }
    }

    /// `schema` and every schema in it that a member of the value tells apart.
    fn told_apart(schema: &Value) -> Vec<&Value> {
        let mut found: Vec<&Value> = match schema {
            Value::Array(parts) => parts.iter().flat_map(told_apart).collect(),
            Value::Object(parts) => parts.values().flat_map(told_apart).collect(),
            _ => Vec::new(),
        };
        if schema.get("discriminator").is_some() {
            found.push(schema);
        }
        found
    }

    // What `Spec::faults` rests on where a schema's `discriminator` names a
    // member: each shape is a component the mapping gives a name, each name is
    // a shape's, and no shape does without the member.
    #[test]
    fn a_member_that_tells_shapes_apart_tells_every_one() {
        let spec = spec();
        let schemas = told_apart(&spec.schemas);
        assert!(!schemas.is_empty(), "the spec tells no shapes apart");
        for schema in schemas {
            let member = schema["discriminator"]["propertyName"]
                .as_str()
                .unwrap_or_else(|| panic!("no member tells the shapes apart: {schema}"));
            let mapped: HashSet<&str> = schema["discriminator"]["mapping"]
                .as_object()
                .unwrap_or_else(|| panic!("{member} names no shape: {schema}"))
                .values()
                .filter_map(Value::as_str)
                .collect();
            let shapes: HashSet<&str> = schema["oneOf"]
                .as_array()
                .unwrap_or_else(|| panic!("{member} tells no shapes apart: {schema}"))
                .iter()
                .filter_map(|shape| shape["$ref"].as_str())
                .collect();
            assert_eq!(mapped, shapes, "the shapes {member} tells apart");
            for shape in shapes {
                let component = shape
                    .strip_prefix("#/definitions/")
                    .unwrap_or_else(|| panic!("{shape} names no component"));
                let missed = format!("\"{member}\"");
                assert!(
                    told(component, &json!({}))
                        .iter()
                        .any(|(place, words)| place == "root" && words.contains(&missed)),
                    "{component} does without {member}"
                );
            }
        }
    }
}
