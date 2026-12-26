//! Each statement a Gremlin store sends, once: a function of typed values
//! that answers the script, every value written into it by `literal`. A
//! statement is made nowhere else, so the connection sends nothing of its
//! own.
//!
//! Each answers plain values, a vertex as its `valueMap()` and a write as
//! nothing or a count, never an element (`answers`). Each does the same
//! thing twice: a vertex is found by its kind's key, and made only where the
//! graph has none (`fold().coalesce(unfold(), addV(…))`), so a statement
//! that lost a race is sent again safely. Where a statement has more than
//! one traversal, separated by `;`, the server runs them in one transaction.
//!
//! Every statement is `gremlin-lang` but the two that read and make the
//! indexes, which are Groovy: JanusGraph's management is not Gremlin. Each
//! of those answers its JSON text.

use std::collections::BTreeMap;

use serde_json::{Map, Value};
use xynolog::types::{AnnotationId, ConversationId, Motivation, ResourceId, TurnId};
use xynolog_graph::codec::{encode_conversation, encode_turn, turn_node_id};
use xynolog_graph::store::{AddedTurn, GraphTurn, ResourceChange};

use super::indexes::Index;
use super::literal::{boolean, string};
use super::spelled;

/// A script, and the language it is written in.
pub(crate) struct Statement {
    language: &'static str,
    script: String,
}

impl Statement {
    pub(crate) fn language(&self) -> &'static str {
        self.language
    }

    pub(crate) fn script(&self) -> &str {
        &self.script
    }

    /// Whether the server commits what this writes, after the whole script
    /// has run, so that a script its storage cancelled wrote nothing. Groovy
    /// commits its own management transaction, and has more to do then: it
    /// can be cancelled after what it wrote is there.
    pub(crate) fn committed_by_the_server(&self) -> bool {
        self.language == TRAVERSAL
    }
}

/// The grammar Neptune takes, and JanusGraph takes when a request names it.
const TRAVERSAL: &str = "gremlin-lang";

/// `script`, in `gremlin-lang`.
fn traversal(script: String) -> Statement {
    Statement {
        language: TRAVERSAL,
        script,
    }
}

/// `script`, in Groovy, which JanusGraph's management is asked in.
fn groovy(script: String) -> Statement {
    Statement {
        language: "gremlin-groovy",
        script,
    }
}

/// A property's value, as a literal: text and a boolean as themselves, and
/// anything else, such as a list, as its JSON text, which is how a Gremlin
/// store keeps one.
fn value(held: &Value) -> String {
    match held {
        Value::String(text) => string(text),
        Value::Bool(flag) => boolean(*flag).to_owned(),
        other => string(&other.to_string()),
    }
}

/// The steps that set each property of a row, each `single`.
fn setting<'r>(row: impl IntoIterator<Item = (&'r str, String)>) -> String {
    row.into_iter()
        .map(|(name, written)| format!(".property(single,{},{written})", string(spelled(name))))
        .collect()
}

/// The vertex of `label` whose `key` holds `held`.
fn keyed(label: &str, key: &str, held: &str) -> String {
    format!(
        "has({},{},{})",
        string(label),
        string(spelled(key)),
        string(held)
    )
}

/// A resource's vertex, by its id.
fn resource_vertex(resource_id: &ResourceId) -> String {
    format!("g.V().{}", keyed("Resource", "id", resource_id.as_str()))
}

/// An annotation's vertex, by its id.
fn annotation_vertex(annotation_id: &AnnotationId) -> String {
    format!(
        "g.V().{}",
        keyed("Annotation", "id", annotation_id.as_str())
    )
}

/// An answer of the server, which changes nothing there.
pub(crate) fn reached() -> Statement {
    traversal("g.inject(0)".to_owned())
}

/// Every index of the graph's, as JSON text: each one's name, the label it
/// is scoped to, its keys, whether it keeps them unique, whether it is
/// composite, its consistency, and the status of each key in it.
pub(crate) fn indexes() -> Statement {
    groovy(
        "def m = graph.openManagement()
         try {
           groovy.json.JsonOutput.toJson(m.getGraphIndexes(Vertex.class).collect { i -> [
             name: i.name(), label: m.getIndexOnlyConstraint(i.name())?.name(),
             keys: i.getFieldKeys().collect { it.name() }, unique: i.isUnique(),
             composite: i.isCompositeIndex(), consistency: m.getConsistency(i).toString(),
             statuses: i.getFieldKeys().collect { k -> i.getIndexStatus(k).toString() }] })
         } finally { m.rollback() }"
            .to_owned(),
    )
}

/// Each of `indexes` the graph does not hold, made in one management
/// transaction, with the property key and the vertex label it needs; and
/// the number made, as JSON text. A key is text and `single`; a unique
/// index takes a lock.
///
/// It answers once the server has taken in what it made (`indexes`): once
/// the server has read its management log past the commit. The server's own
/// settings say how often it reads that log and how old a message is by
/// then: it waits twice the two together at most, and then fails, saying so.
pub(crate) fn indexes_made(indexes: &[Index]) -> Statement {
    let made: String = indexes
        .iter()
        .map(|index| {
            let built = format!(
                "m.buildIndex({}, Vertex.class).addKey(key({})).indexOnly(label({})){}.buildCompositeIndex()",
                string(&index.name),
                string(&index.key),
                string(&index.label),
                if index.unique { ".unique()" } else { "" }
            );
            let built = if index.unique {
                format!("m.setConsistency({built}, ConsistencyModifier.LOCK)")
            } else {
                built
            };
            format!(
                "if (!m.containsGraphIndex({})) {{ {built}; made++ }}\n",
                string(&index.name)
            )
        })
        .collect();
    groovy(format!(
        "def m = graph.openManagement()
         def made = 0
         def most
         try {{
           def key = {{ n -> m.containsPropertyKey(n) ? m.getPropertyKey(n) : m.makePropertyKey(n).dataType(String.class).cardinality(Cardinality.SINGLE).make() }}
           def label = {{ n -> m.containsVertexLabel(n) ? m.getVertexLabel(n) : m.makeVertexLabel(n).make() }}
           {made}
           def setting = {{ n -> java.time.Duration.parse(m.get('log.janusgraph.' + n)) }}
           most = setting('read-interval').plus(setting('read-lag-time')).multipliedBy(2)
           m.commit()
         }} catch (failed) {{ m.rollback(); throw failed }}
         def clock = graph.getConfiguration().getTimestampProvider()
         def committed = clock.getTime()
         while (!graph.getBackend().getSystemMgmtLog().getReadProgress().isAfter(committed)) {{
           if (clock.getTime().isAfter(committed.plus(most))) throw new IllegalStateException('the server made the indexes, and has not taken them in after ' + most)
           Thread.sleep(50)
         }}
         groovy.json.JsonOutput.toJson(made)"
    ))
}

/// Whether the graph holds any vertex: 1 where it does, 0 where not.
pub(crate) fn holds_anything() -> Statement {
    traversal("g.V().limit(1).count()".to_owned())
}

/// A resource, its vertex made exactly its row, and its properties. A stub
/// of its id is filled in, and its mark goes with the rest.
pub(crate) fn resource_stored(resource_id: &ResourceId, row: &Map<String, Value>) -> Statement {
    traversal(format!(
        "{}.fold().coalesce(__.unfold(),__.addV('Resource')).sideEffect(__.properties().drop()){}.valueMap()",
        resource_vertex(resource_id),
        setting(row.iter().map(|(name, held)| (name.as_str(), value(held))))
    ))
}

/// A resource's properties; none for a stub.
pub(crate) fn resource(resource_id: &ResourceId) -> Statement {
    traversal(format!(
        "{}.hasNot('stub').valueMap()",
        resource_vertex(resource_id)
    ))
}

/// What a change sets on a resource that is no stub, and its properties
/// then.
pub(crate) fn resource_changed(resource_id: &ResourceId, change: &ResourceChange) -> Statement {
    let archived = change
        .archived()
        .map(|archived| ("archived", boolean(archived).to_owned()));
    let entity_types = change
        .entity_types()
        .map(|entity_types| ("entityTypes", value(&Value::from(entity_types))));
    traversal(format!(
        "{}.hasNot('stub'){}.valueMap()",
        resource_vertex(resource_id),
        setting(archived.into_iter().chain(entity_types))
    ))
}

/// A resource gone, with the annotations on it and their edges. Its vertex
/// is left a stub, its id and the mark, whether or not an annotation on
/// another resource links to it: a link that another transaction has
/// written and not committed is not seen, and its edge would go to a vertex
/// that is gone.
pub(crate) fn resource_deleted(resource_id: &ResourceId) -> Statement {
    let resource = resource_vertex(resource_id);
    traversal(format!(
        "{resource}.in('BELONGS_TO').hasLabel('Annotation').drop().iterate();\
         {resource}.sideEffect(__.properties().drop()){}.iterate()",
        setting([
            ("id", string(resource_id.as_str())),
            ("stub", boolean(true).to_owned()),
        ])
    ))
}

/// Every resource's properties, but a stub's.
pub(crate) fn resources() -> Statement {
    traversal("g.V().hasLabel('Resource').hasNot('stub').valueMap()".to_owned())
}

/// A resource's vertex, from inside another traversal: a stub made of its id
/// where the graph has not been given it.
fn resource_or_stub(resource_id: &ResourceId) -> String {
    format!(
        "{}.fold().coalesce(__.unfold(),__.addV('Resource'){})",
        anonymous(&resource_vertex(resource_id)),
        setting([
            ("id", string(resource_id.as_str())),
            ("stub", boolean(true).to_owned()),
        ])
    )
}

/// A codec's row of text, as the steps that set it.
fn row_of(row: &BTreeMap<String, String>) -> String {
    setting(row.iter().map(|(name, text)| (name.as_str(), string(text))))
}

/// The steps that make an annotation's tag edges and its reference edge,
/// from the annotation's vertex, and come back to it. An entity type's
/// vertex is made where the graph has none of its name; a link's target
/// the graph has not been given is made a stub.
fn edges(tags: &[&str], linked: Option<&ResourceId>) -> String {
    let reference = linked.map(|linked| {
        format!(
            ".addE('REFERENCES').to({}).outV()",
            resource_or_stub(linked)
        )
    });
    let tagged = tags.iter().map(|tag| {
        format!(
            ".addE('TAGGED_AS').to(__.V().{}.fold().coalesce(__.unfold(),__.addV('EntityType'){})).outV()",
            keyed("EntityType", "name", tag),
            setting([("name", string(tag))])
        )
    });
    reference.into_iter().chain(tagged).collect()
}

/// A traversal from the graph, as one started inside another.
fn anonymous(traversal: &str) -> String {
    format!("__.{}", traversal.trim_start_matches("g."))
}

/// An annotation on a resource that is no stub: its vertex made exactly its
/// row, with an edge to that resource, and its tag and reference edges
/// exactly what it has. Answers 1, or 0 where the graph holds no such
/// resource, and then writes nothing.
pub(crate) fn annotation_stored(
    annotation_id: &AnnotationId,
    on: &ResourceId,
    row: &BTreeMap<String, String>,
    tags: &[&str],
    linked: Option<&ResourceId>,
) -> Statement {
    traversal(format!(
        "{}.hasNot('stub').map({}.fold().coalesce(__.unfold(),__.addV('Annotation'))).sideEffect(__.properties().drop()).sideEffect(__.outE().drop()){}.addE('BELONGS_TO').to({}).outV(){}.count()",
        resource_vertex(on),
        anonymous(&annotation_vertex(annotation_id)),
        row_of(row),
        anonymous(&resource_vertex(on)),
        edges(tags, linked)
    ))
}

/// An annotation the graph holds, its row made exactly `row`, and its tag
/// and reference edges exactly what it has; its edge to the resource it is
/// on stays. Answers 1, or 0 where the graph holds no such annotation.
pub(crate) fn annotation_rewritten(
    annotation_id: &AnnotationId,
    row: &BTreeMap<String, String>,
    tags: &[&str],
    linked: Option<&ResourceId>,
) -> Statement {
    traversal(format!(
        "{}.sideEffect(__.properties().drop()).sideEffect(__.outE('TAGGED_AS','REFERENCES').drop()){}{}.count()",
        annotation_vertex(annotation_id),
        row_of(row),
        edges(tags, linked)
    ))
}

/// Each annotation a traversal reaches, as its properties `a` and the
/// names of its `tags`.
const WITH_TAGS: &str =
    ".project('a','tags').by(__.valueMap()).by(__.out('TAGGED_AS').values('name').fold())";

/// An annotation, with its tags.
pub(crate) fn annotation(annotation_id: &AnnotationId) -> Statement {
    traversal(format!("{}{WITH_TAGS}", annotation_vertex(annotation_id)))
}

/// The annotations on a resource, with their tags.
pub(crate) fn annotations_on(resource_id: &ResourceId) -> Statement {
    traversal(format!(
        "g.V().{}{WITH_TAGS}",
        keyed("Annotation", "resourceId", resource_id.as_str())
    ))
}

/// The annotations that link to a resource, a stub's among them, of any
/// motivation or of one, with their tags.
pub(crate) fn annotations_linking(
    resource_id: &ResourceId,
    motivation: Option<Motivation>,
) -> Statement {
    let of = motivation
        .map(|motivation| format!(".has('motivation',{})", string(motivation.as_str())))
        .unwrap_or_default();
    traversal(format!(
        "{}.in('REFERENCES').hasLabel('Annotation'){of}{WITH_TAGS}",
        resource_vertex(resource_id)
    ))
}

/// Each reference on a resource to a resource that is no stub: the
/// reference `a` and its `tags`, the resource it links to `d`, and `back`,
/// how many references on that resource link back.
pub(crate) fn references(resource_id: &ResourceId) -> Statement {
    let linking = string(Motivation::Linking.as_str());
    traversal(format!(
        "{}.in('BELONGS_TO').has('Annotation','motivation',{linking}).where(__.out('REFERENCES').hasNot('stub')).project('a','tags','d','back').by(__.valueMap()).by(__.out('TAGGED_AS').values('name').fold()).by(__.out('REFERENCES').valueMap()).by(__.out('REFERENCES').in('BELONGS_TO').has('Annotation','motivation',{linking}).out('REFERENCES').{}.count())",
        resource_vertex(resource_id),
        keyed("Resource", "id", resource_id.as_str())
    ))
}

/// An annotation gone, with its edges.
pub(crate) fn annotation_deleted(annotation_id: &AnnotationId) -> Statement {
    traversal(format!(
        "{}.drop().iterate()",
        annotation_vertex(annotation_id)
    ))
}

/// A conversation's vertex, by its id.
fn conversation_vertex(conversation_id: &ConversationId) -> String {
    format!(
        "g.V().{}",
        keyed("Conversation", "id", conversation_id.as_str())
    )
}

/// A turn's vertex, by its conversation's id and its own.
fn turn_vertex(conversation_id: &ConversationId, turn_id: &TurnId) -> String {
    let id = turn_node_id(conversation_id, turn_id);
    format!("g.V().{}", keyed("Turn", "id", &id))
}

/// A turn, its vertex made exactly its row and its edges exactly what it has;
/// its conversation, where the graph has none of its id; and its message, a
/// stub where the graph has not been given it. The turns that come after it
/// keep their edges to it. Answers 1, or 0 where the turn it comes after is
/// not in the conversation, and then writes nothing.
pub(crate) fn turn_stored(added: &AddedTurn) -> Statement {
    let AddedTurn {
        conversation_id,
        turn_id,
        turn: GraphTurn {
            prior_turn_id,
            resource_id,
        },
        created,
    } = added;
    let vertex = turn_vertex(conversation_id, turn_id);
    let found_or_made = ".fold().coalesce(__.unfold(),__.addV('Turn'))";
    let prior = prior_turn_id
        .as_ref()
        .map(|prior| turn_vertex(conversation_id, prior));
    let (turn, after) = match prior {
        None => (format!("{vertex}{found_or_made}"), String::new()),
        Some(prior) => (
            format!("{prior}.map({}{found_or_made})", anonymous(&vertex)),
            format!(".addE('COMES_AFTER').to({}).outV()", anonymous(&prior)),
        ),
    };
    traversal(format!(
        "{turn}.sideEffect(__.properties().drop()).sideEffect(__.outE().drop()){}.addE('PART_OF').to({}.fold().coalesce(__.unfold(),__.addV('Conversation'){})).outV(){after}.addE('HAS_MESSAGE').to({}).outV().count()",
        row_of(&encode_turn(conversation_id, turn_id)),
        anonymous(&conversation_vertex(conversation_id)),
        row_of(&encode_conversation(conversation_id, created)),
        resource_or_stub(resource_id),
    ))
}

/// A conversation with an edge to each text of `given`, one to each. Answers
/// 1, or 0 where the graph holds no such conversation, and then writes
/// nothing.
pub(crate) fn texts_given(conversation_id: &ConversationId, given: &[ResourceId]) -> Statement {
    let edges: String = given
        .iter()
        .map(|text| {
            format!(
                ".sideEffect(__.coalesce(__.out('WAS_GIVEN').{},__.addE('WAS_GIVEN').to({})))",
                keyed("Resource", "id", text.as_str()),
                resource_or_stub(text)
            )
        })
        .collect();
    traversal(format!(
        "{}{edges}.count()",
        conversation_vertex(conversation_id)
    ))
}

/// A conversation: its properties `c`; each of its `turns`, by its `id`, the
/// ids of what it comes `after` and of its `messages`; and the ids of the
/// texts `given` in it.
pub(crate) fn conversation(conversation_id: &ConversationId) -> Statement {
    let ids = format!("values({}).fold()", string(spelled("id")));
    traversal(format!(
        "{}.project('c','turns','given').by(__.valueMap()).by(__.in('PART_OF').hasLabel('Turn').project('id','after','messages').by(__.values('turnId')).by(__.out('COMES_AFTER').values('turnId').fold()).by(__.out('HAS_MESSAGE').{ids}).fold()).by(__.out('WAS_GIVEN').{ids})",
        conversation_vertex(conversation_id)
    ))
}

/// The properties of each conversation a resource, or a stub, is a message of
/// or was given in, once.
pub(crate) fn conversations_referring(resource_id: &ResourceId) -> Statement {
    traversal(format!(
        "{}.union(__.in('WAS_GIVEN'),__.in('HAS_MESSAGE').out('PART_OF')).hasLabel('Conversation').dedup().valueMap()",
        resource_vertex(resource_id)
    ))
}

/// A conversation and its turns gone, with their edges.
pub(crate) fn conversation_deleted(conversation_id: &ConversationId) -> Statement {
    traversal(format!(
        "g.V().{}.drop().iterate();{}.drop().iterate()",
        keyed("Turn", "conversationId", conversation_id.as_str()),
        conversation_vertex(conversation_id)
    ))
}

/// Every vertex, gone.
pub(crate) fn cleared() -> Statement {
    traversal("g.V().drop().iterate()".to_owned())
}

#[cfg(test)]
mod tests {
    use serde_json::{Map, Value, json};
    use xynolog::types::{AnnotationId, ConversationId, ResourceId, TurnId};
    use xynolog_graph::store::{AddedTurn, GraphTurn};

    use super::{
        annotation_stored, resource, resource_deleted, resource_stored, texts_given, turn_stored,
    };

    fn resource_id(id: &str) -> ResourceId {
        ResourceId::new(id).expect("an id")
    }

    #[test]
    fn a_resource_is_found_by_its_key_under_the_name_it_is_kept_as() {
        assert_eq!(
            resource(&resource_id("res-1")).script(),
            "g.V().has('Resource','identifier','res-1').hasNot('stub').valueMap()"
        );
    }

    #[test]
    fn a_resource_is_found_or_made_and_its_row_set_single_with_a_list_as_its_json_text() {
        // Alphabetical, since a map sorts its keys unless another crate in the build turns on
        // serde_json's `preserve_order`.
        let Value::Object(row) = json!({"archived": false, "entityTypes": ["Place"], "id": "r1"})
        else {
            unreachable!()
        };
        let row: Map<String, Value> = row;
        assert_eq!(
            resource_stored(&resource_id("r1"), &row).script(),
            r#"g.V().has('Resource','identifier','r1').fold().coalesce(__.unfold(),__.addV('Resource')).sideEffect(__.properties().drop()).property(single,'archived',false).property(single,'entityTypes','["Place"]').property(single,'identifier','r1').valueMap()"#
        );
    }

    #[test]
    fn a_deleted_resource_takes_its_annotations_and_is_left_a_stub() {
        assert_eq!(
            resource_deleted(&resource_id("r1")).script(),
            "g.V().has('Resource','identifier','r1').in('BELONGS_TO').hasLabel('Annotation').drop().iterate();\
             g.V().has('Resource','identifier','r1').sideEffect(__.properties().drop()).property(single,'identifier','r1').property(single,'stub',true).iterate()"
        );
    }

    #[test]
    fn a_turn_is_written_only_after_the_one_it_comes_after() {
        let turn = |id: &str| TurnId::new(id).expect("an id");
        let added = |prior: Option<&str>| AddedTurn {
            conversation_id: ConversationId::new("c").expect("an id"),
            turn_id: turn("t"),
            turn: GraphTurn {
                prior_turn_id: prior.map(turn),
                resource_id: resource_id("r1"),
            },
            created: "2020-03-04T05:06:07.000Z".to_owned(),
        };
        let written = "\
             .sideEffect(__.properties().drop()).sideEffect(__.outE().drop())\
             .property(single,'conversationId','c').property(single,'identifier','c/t').property(single,'turnId','t')\
             .addE('PART_OF').to(__.V().has('Conversation','identifier','c').fold().coalesce(__.unfold(),__.addV('Conversation').property(single,'created','2020-03-04T05:06:07.000Z').property(single,'identifier','c'))).outV()";
        let message = "\
             .addE('HAS_MESSAGE').to(__.V().has('Resource','identifier','r1').fold().coalesce(__.unfold(),__.addV('Resource').property(single,'identifier','r1').property(single,'stub',true))).outV()\
             .count()";
        assert_eq!(
            turn_stored(&added(None)).script(),
            format!(
                "g.V().has('Turn','identifier','c/t').fold().coalesce(__.unfold(),__.addV('Turn')){written}{message}"
            )
        );
        assert_eq!(
            turn_stored(&added(Some("p"))).script(),
            format!(
                "g.V().has('Turn','identifier','c/p').map(__.V().has('Turn','identifier','c/t').fold().coalesce(__.unfold(),__.addV('Turn'))){written}.addE('COMES_AFTER').to(__.V().has('Turn','identifier','c/p')).outV(){message}"
            )
        );
    }

    #[test]
    fn a_text_given_is_referred_to_once() {
        assert_eq!(
            texts_given(
                &ConversationId::new("c").expect("an id"),
                &[resource_id("r1")]
            )
            .script(),
            "g.V().has('Conversation','identifier','c')\
             .sideEffect(__.coalesce(__.out('WAS_GIVEN').has('Resource','identifier','r1'),\
             __.addE('WAS_GIVEN').to(__.V().has('Resource','identifier','r1').fold().coalesce(__.unfold(),__.addV('Resource').property(single,'identifier','r1').property(single,'stub',true)))))\
             .count()"
        );
    }

    #[test]
    fn an_annotation_is_written_only_on_a_resource_and_its_ends_are_found_or_made() {
        let row = [("id".to_owned(), "a1".to_owned())].into_iter().collect();
        assert_eq!(
            annotation_stored(
                &AnnotationId::new("a1").expect("an id"),
                &resource_id("r1"),
                &row,
                &["Place"],
                Some(&resource_id("r2")),
            )
            .script(),
            "g.V().has('Resource','identifier','r1').hasNot('stub')\
             .map(__.V().has('Annotation','identifier','a1').fold().coalesce(__.unfold(),__.addV('Annotation')))\
             .sideEffect(__.properties().drop()).sideEffect(__.outE().drop())\
             .property(single,'identifier','a1')\
             .addE('BELONGS_TO').to(__.V().has('Resource','identifier','r1')).outV()\
             .addE('REFERENCES').to(__.V().has('Resource','identifier','r2').fold().coalesce(__.unfold(),__.addV('Resource').property(single,'identifier','r2').property(single,'stub',true))).outV()\
             .addE('TAGGED_AS').to(__.V().has('EntityType','name','Place').fold().coalesce(__.unfold(),__.addV('EntityType').property(single,'name','Place'))).outV()\
             .count()"
        );
    }
}
