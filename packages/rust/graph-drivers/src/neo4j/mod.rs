//! The graph in a Neo4j: the store the service that writes the graph is
//! handed, and the reader a service that only reads it is handed.
//!
//! Each statement is Cypher written once, and carried by the connection the
//! address's scheme picks: Bolt, through `xynolog-bolt`, or the Query API,
//! over HTTP (`connection`). Every answer is asked for as plain values (a
//! node as its `properties`), so it reads the same off either.
//!
//! What it stores, in the shape Protocol's graph schema table states:
//!
//! - a resource is a `(:Resource)` whose properties are exactly the codec's
//!   row, its entity types a list;
//! - an annotation is an `(:Annotation)` whose properties are exactly the
//!   codec's row; a `-[:BELONGS_TO]->` to the resource it is on; a
//!   `-[:REFERENCES]->` to the resource it links to; and a `-[:TAGGED_AS]->`
//!   to an `(:EntityType {name})` for each entity tag;
//! - a conversation is a `(:Conversation)` and a turn a `(:Turn)`, their
//!   properties the codec's rows; a turn has a `-[:PART_OF]->` to its
//!   conversation, a `-[:COMES_AFTER]->` to the turn it comes after and a
//!   `-[:HAS_MESSAGE]->` to its message; and a conversation has a
//!   `-[:WAS_GIVEN]->` to each text a model was given in it;
//! - a resource that a link, a turn or a conversation goes to and the graph
//!   has not been given yet is a stub, and so is one that was deleted: a `(:Resource)` of its id and `stub:
//!   true`, and nothing else. No read answers it, lists it, counts it or
//!   follows it. Storing the resource fills it in, and the mark goes.
//!
//! The live leg (`examples/neo4j_live.rs`) holds those names to the table,
//! by what the database holds once the store has written to it.
//!
//! The database's schema is the store's to make, and it makes it each time
//! it connects (`schema`). A reader makes none of it: connecting a reader
//! asks the database for an answer, which changes nothing there.
//!
//! A listing is filtered, ranked, ordered and paged in the database, by the
//! rules `xynolog_graph::listing` states; Protocol's store table holds both
//! to the same cases. A resource's date orders it by the instant it names,
//! whatever offset it is written at.
//!
//! Every write is one statement but an annotation's update, which is a read
//! and the write the codec computes from it, in one transaction. Neo4j reads
//! what is committed, so that transaction does not keep another writer from
//! changing the annotation between the two: the service that writes the
//! graph is its one writer.
//!
//! The store reads no clock, and stores every date as the text the codec
//! gives, never as one of Neo4j's own temporal values.

mod address;
mod connection;
mod query_api;
mod schema;

use std::borrow::Cow;
use std::collections::BTreeMap;

use serde_json::{Map, Value};
use xynolog::annotations::{body_source, entity_types, target_source};
use xynolog::types::{
    Annotation, AnnotationId, ConversationId, Motivation, Neo4jGraphConfig, ResourceDescriptor,
    ResourceId,
};
use xynolog_graph::codec::{
    HeldTurn, decode_annotation, decode_conversation, decode_held_conversation, decode_resource,
    encode_annotation, encode_conversation, encode_resource, encode_turn,
    intended_graph_annotation, turn_node_id, updated_annotation,
};
use xynolog_graph::listing::{references_newest_first, search_phrase, search_terms};
use xynolog_graph::store::{
    AddedTurn, EntityTypeCount, GraphConnection, GraphConversation, GraphDatabase, GraphError,
    GraphReader, GraphTurn, Reference, ResourceChange, ResourceListing, ResourceQuery,
};

use self::connection::{Connection, Row, Statement};

/// A statement of `text`, with `parameters`.
fn statement<const N: usize>(text: &'static str, parameters: [(&str, Value); N]) -> Statement {
    Statement {
        text: Cow::Borrowed(text),
        parameters: parameters
            .into_iter()
            .map(|(name, value)| (name.to_owned(), value))
            .collect(),
    }
}

/// What a record holds under `field`, which the statement names: refused
/// where it holds nothing there.
fn field<'r>(row: &'r Row, field: &str) -> Result<&'r Value, GraphError> {
    row.get(field)
        .ok_or_else(|| GraphError::Answered(format!("a record holds no `{field}`")))
}

/// The resource a node's properties are.
fn resource(properties: &Value) -> Result<ResourceDescriptor, GraphError> {
    let Value::Object(properties) = properties else {
        return Err(GraphError::Answered(format!(
            "a resource's properties were answered as {properties}"
        )));
    };
    Ok(decode_resource(properties)?)
}

/// The annotation a node's properties and the names of its tags are.
fn annotation(properties: &Value, tags: &Value) -> Result<Annotation, GraphError> {
    Ok(decode_annotation(&texts(properties)?, &names(tags)?)?)
}

/// The properties of a node whose row is text alone: one that is not text is
/// refused.
fn texts(properties: &Value) -> Result<BTreeMap<String, String>, GraphError> {
    members(properties)?
        .iter()
        .map(|(name, value)| match value {
            Value::String(text) => Ok((name.clone(), text.clone())),
            other => Err(GraphError::Answered(format!(
                "a node's {name} is {other}, where the codec writes text"
            ))),
        })
        .collect()
}

/// The items of a list a statement answers under `name`.
fn listed<'r>(row: &'r Row, name: &str) -> Result<&'r [Value], GraphError> {
    match field(row, name)? {
        Value::Array(items) => Ok(items),
        other => Err(GraphError::Answered(format!(
            "`{name}` was answered as {other}, where it is a list"
        ))),
    }
}

/// The members of a map a statement answers.
fn members(answered: &Value) -> Result<&Map<String, Value>, GraphError> {
    answered
        .as_object()
        .ok_or_else(|| GraphError::Answered(format!("a map was answered as {answered}")))
}

/// The text a value is.
fn text(answered: &Value) -> Result<String, GraphError> {
    answered
        .as_str()
        .map(str::to_owned)
        .ok_or_else(|| GraphError::Answered(format!("text was answered as {answered}")))
}

/// A codec's row of text, as a parameter.
fn row_of(properties: BTreeMap<String, String>) -> Value {
    properties
        .into_iter()
        .map(|(name, text)| (name, Value::from(text)))
        .collect()
}

/// The annotations records hold, each as `a` and its `tags`.
fn annotations(rows: &[Row]) -> Result<Vec<Annotation>, GraphError> {
    rows.iter()
        .map(|row| annotation(field(row, "a")?, field(row, "tags")?))
        .collect()
}

/// A list of names, as a statement collects them.
fn names(listed: &Value) -> Result<Vec<String>, GraphError> {
    let Value::Array(items) = listed else {
        return Err(GraphError::Answered(format!(
            "a list of names was answered as {listed}"
        )));
    };
    items
        .iter()
        .map(|item| {
            item.as_str()
                .map(str::to_owned)
                .ok_or_else(|| GraphError::Answered(format!("a name was answered as {item}")))
        })
        .collect()
}

/// A count a statement answered.
fn count(counted: &Value) -> Result<u64, GraphError> {
    counted
        .as_u64()
        .ok_or_else(|| GraphError::Answered(format!("a count was answered as {counted}")))
}

/// An annotation's entity tags, and the resource it links to, as `edges!`
/// writes them.
fn edge_parameters(annotation: &Annotation) -> [(&'static str, Value); 2] {
    let linked: Vec<&str> = body_source(annotation.body.as_ref())
        .map(ResourceId::as_str)
        .into_iter()
        .collect();
    [
        ("tags", Value::from(entity_types(annotation))),
        ("linked", Value::from(linked)),
    ]
}

/// An annotation's tag edges and its reference edge, written after its row.
/// A link's target the graph has not been given yet is made a stub.
macro_rules! edges {
    () => {
        "FOREACH (tag IN $tags |
           MERGE (et:EntityType {name: tag})
           CREATE (a)-[:TAGGED_AS]->(et))
         FOREACH (target IN $linked |
           MERGE (to:Resource {id: target})
           ON CREATE SET to.stub = true
           CREATE (a)-[:REFERENCES]->(to))"
    };
}

/// An annotation matched as `a`, with the names of its tags.
macro_rules! with_tags {
    () => {
        "OPTIONAL MATCH (a)-[:TAGGED_AS]->(et:EntityType)
         WITH a, collect(et.name) AS tags
         RETURN properties(a) AS a, tags"
    };
}

/// Newest first, by the moment the date names. It is not the `datetime`
/// itself that is ordered: Neo4j orders two of one moment by their offsets.
macro_rules! newest_first {
    ($date:literal) => {
        concat!(
            "datetime(",
            $date,
            ").epochSeconds DESC, datetime(",
            $date,
            ").nanosecond DESC"
        )
    };
}

/// What the reader and the store share: the way to the database, and the
/// reads asked over it.
struct Reads {
    connection: Connection,
}

impl Reads {
    fn new(config: &Neo4jGraphConfig, password: &str) -> Result<Reads, GraphError> {
        let address = address::address(&config.uri)?;
        Ok(Reads {
            connection: Connection::new(address, &config.username, password, &config.database)?,
        })
    }

    async fn run(&self, statement: Statement) -> Result<Vec<Row>, GraphError> {
        self.connection.run(statement).await
    }

    /// An answer of the database, which changes nothing there.
    async fn reached(&self) -> Result<(), GraphError> {
        self.run(statement("RETURN 1", [])).await.map(drop)
    }

    async fn get_resource(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Option<ResourceDescriptor>, GraphError> {
        let rows = self
            .run(statement(
                "MATCH (d:Resource {id: $id}) WHERE coalesce(d.stub, false) = false
                 RETURN properties(d) AS d",
                [("id", Value::from(resource_id.as_str()))],
            ))
            .await?;
        rows.first()
            .map(|row| resource(field(row, "d")?))
            .transpose()
    }

    async fn list_resources(&self, query: &ResourceQuery) -> Result<ResourceListing, GraphError> {
        let search = query.search.as_deref().unwrap_or_default();
        let rows = self
            .run(statement(
                // Every word must appear, each in the name, the storage
                // location or an entity type. The rank and the order are the
                // listing's: of every match, before the page is cut.
                concat!(
                    "MATCH (d:Resource) WHERE coalesce(d.stub, false) = false
                       AND ($archived IS NULL OR d.archived = $archived)
                       AND (size($entityTypes) = 0
                            OR ANY(wanted IN $entityTypes WHERE wanted IN d.entityTypes))
                       AND ALL(term IN $terms WHERE toLower(d.name) CONTAINS term
                            OR toLower(coalesce(d.storageUri, '')) CONTAINS term
                            OR ANY(held IN d.entityTypes WHERE toLower(held) CONTAINS term))
                     WITH d, CASE
                       WHEN size($terms) = 0 THEN 0
                       WHEN toLower(d.name) = $search THEN 0
                       WHEN toLower(d.name) STARTS WITH $search THEN 1
                       WHEN ALL(term IN $terms WHERE toLower(d.name) CONTAINS term) THEN 2
                       ELSE 3 END AS rank
                     ORDER BY rank, ",
                    newest_first!("d.created"),
                    ", d.id
                     WITH collect(properties(d)) AS matched
                     RETURN size(matched) AS total, matched[$skip..][..$limit] AS page"
                ),
                [
                    ("archived", Value::from(query.archived)),
                    ("entityTypes", Value::from(query.entity_types.clone())),
                    ("terms", Value::from(search_terms(search))),
                    ("search", Value::from(search_phrase(search))),
                    ("skip", Value::from(query.offset)),
                    ("limit", Value::from(query.limit)),
                ],
            ))
            .await?;
        let [row] = rows.as_slice() else {
            return Err(GraphError::Answered(format!(
                "a listing was answered with {} records, where it is one",
                rows.len()
            )));
        };
        Ok(ResourceListing {
            resources: listed(row, "page")?
                .iter()
                .map(resource)
                .collect::<Result<_, _>>()?,
            total: usize::try_from(count(field(row, "total")?)?)
                .map_err(|past| GraphError::Answered(past.to_string()))?,
        })
    }

    async fn get_resource_annotations(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<Annotation>, GraphError> {
        let rows = self
            .run(statement(
                concat!(
                    "MATCH (a:Annotation {resourceId: $id}) ",
                    with_tags!(),
                    " ORDER BY ",
                    newest_first!("a.created"),
                    ", a.id"
                ),
                [("id", Value::from(resource_id.as_str()))],
            ))
            .await?;
        annotations(&rows)
    }

    async fn get_resource_referenced_by(
        &self,
        resource_id: &ResourceId,
        motivation: Option<Motivation>,
    ) -> Result<Vec<Reference>, GraphError> {
        // A conversation has no motivation, and is not asked for by one.
        let rows = self
            .run(statement(
                "MATCH (r:Resource {id: $id})
                 RETURN
                   [(a:Annotation)-[:REFERENCES]->(r)
                     WHERE $motivation IS NULL OR a.motivation = $motivation |
                     {a: properties(a), tags: [(a)-[:TAGGED_AS]->(et:EntityType) | et.name]}]
                     AS annotations,
                   [(c:Conversation)-[:WAS_GIVEN]->(r) WHERE $motivation IS NULL |
                     properties(c)]
                   + [(r)<-[:HAS_MESSAGE]-(:Turn)-[:PART_OF]->(c:Conversation)
                     WHERE $motivation IS NULL | properties(c)]
                     AS conversations",
                [
                    ("id", Value::from(resource_id.as_str())),
                    (
                        "motivation",
                        Value::from(motivation.as_ref().map(Motivation::as_str)),
                    ),
                ],
            ))
            .await?;
        let Some(row) = rows.first() else {
            return Ok(Vec::new());
        };
        let linking = listed(row, "annotations")?.iter().map(|link| {
            let link = members(link)?;
            annotation(field(link, "a")?, field(link, "tags")?)
        });
        let conversations = listed(row, "conversations")?
            .iter()
            .map(|properties| Ok(decode_conversation(&texts(properties)?)?));
        references_newest_first(
            linking.collect::<Result<_, _>>()?,
            conversations.collect::<Result<_, GraphError>>()?,
        )
    }

    async fn get_resource_connections(
        &self,
        resource_id: &ResourceId,
    ) -> Result<Vec<GraphConnection>, GraphError> {
        let rows = self
            .run(statement(
                concat!(
                    "MATCH (:Resource {id: $id})<-[:BELONGS_TO]-(a:Annotation {motivation: $linking})
                           -[:REFERENCES]->(d:Resource)
                     WHERE coalesce(d.stub, false) = false
                     OPTIONAL MATCH (a)-[:TAGGED_AS]->(et:EntityType)
                     WITH d, a, collect(et.name) AS tags
                     ORDER BY ",
                    newest_first!("a.created"),
                    ", a.id
                     WITH d, collect({a: properties(a), tags: tags}) AS links
                     RETURN properties(d) AS d, links, EXISTS {
                       (d)<-[:BELONGS_TO]-(:Annotation {motivation: $linking})
                          -[:REFERENCES]->(:Resource {id: $id})
                     } AS back
                     ORDER BY d.id"
                ),
                [
                    ("id", Value::from(resource_id.as_str())),
                    ("linking", Value::from(Motivation::Linking.as_str())),
                ],
            ))
            .await?;
        rows.iter()
            .map(|row| {
                let links = listed(row, "links")?
                    .iter()
                    .map(|link| {
                        let link = members(link)?;
                        annotation(field(link, "a")?, field(link, "tags")?)
                    })
                    .collect::<Result<_, GraphError>>()?;
                let Value::Bool(back) = field(row, "back")? else {
                    return Err(GraphError::Answered(
                        "whether a connection links back is no boolean".to_owned(),
                    ));
                };
                Ok(GraphConnection {
                    target_resource: resource(field(row, "d")?)?,
                    annotations: links,
                    bidirectional: *back,
                })
            })
            .collect()
    }

    async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
        let rows = self
            .run(statement(
                "MATCH (d:Resource) WHERE coalesce(d.stub, false) = false
                 UNWIND d.entityTypes AS name
                 WITH name, count(*) AS count
                 ORDER BY count DESC, name
                 RETURN name, count",
                [],
            ))
            .await?;
        rows.iter()
            .map(|row| {
                let entity_type = field(row, "name")?.as_str().ok_or_else(|| {
                    GraphError::Answered("an entity type's name is no text".to_owned())
                })?;
                Ok(EntityTypeCount {
                    entity_type: entity_type.to_owned(),
                    count: count(field(row, "count")?)?,
                })
            })
            .collect()
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        let rows = self
            .run(statement(
                concat!("MATCH (a:Annotation {id: $id}) ", with_tags!()),
                [("id", Value::from(annotation_id.as_str()))],
            ))
            .await?;
        Ok(annotations(&rows)?.into_iter().next())
    }
}

/// A graph in a Neo4j, as a service that only reads it asks it: made of
/// what the store is made of, and asking the store's own reads. It makes
/// nothing in the database: connecting asks the database for an answer, and
/// a read of a database nothing has written to answers nothing.
pub struct Neo4jGraphReader(Reads);

impl Neo4jGraphReader {
    /// A reader of the Neo4j `config` names, signed in as its user with
    /// `password`. Nothing is dialled until it connects. An address that
    /// reaches no Neo4j is refused, naming its member.
    pub fn new(config: &Neo4jGraphConfig, password: &str) -> Result<Self, GraphError> {
        Reads::new(config, password).map(Neo4jGraphReader)
    }
}

/// A graph in a Neo4j, as the service that writes it asks it. See the
/// module's documentation.
pub struct Neo4jGraphDatabase(Reads);

impl Neo4jGraphDatabase {
    /// A store in the Neo4j `config` names, signed in as its user with
    /// `password`. Nothing is dialled until it connects, which makes the
    /// schema. An address that reaches no Neo4j is refused, naming its
    /// member.
    pub fn new(config: &Neo4jGraphConfig, password: &str) -> Result<Self, GraphError> {
        Reads::new(config, password).map(Neo4jGraphDatabase)
    }
}

/// The reads, as the reader's and the store's own.
macro_rules! reads {
    ($graph:ty) => {
        impl GraphReader for $graph {
            async fn connect(&self) -> Result<(), GraphError> {
                self.ready().await
            }

            /// Nothing to let go of: the connections close when the graph is
            /// dropped.
            async fn disconnect(&self) -> Result<(), GraphError> {
                Ok(())
            }

            async fn get_resource(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Option<ResourceDescriptor>, GraphError> {
                self.0.get_resource(resource_id).await
            }

            async fn list_resources(
                &self,
                query: &ResourceQuery,
            ) -> Result<ResourceListing, GraphError> {
                self.0.list_resources(query).await
            }

            async fn get_resource_annotations(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Vec<Annotation>, GraphError> {
                self.0.get_resource_annotations(resource_id).await
            }

            async fn get_resource_referenced_by(
                &self,
                resource_id: &ResourceId,
                motivation: Option<Motivation>,
            ) -> Result<Vec<Reference>, GraphError> {
                self.0
                    .get_resource_referenced_by(resource_id, motivation)
                    .await
            }

            async fn get_resource_connections(
                &self,
                resource_id: &ResourceId,
            ) -> Result<Vec<GraphConnection>, GraphError> {
                self.0.get_resource_connections(resource_id).await
            }

            async fn get_entity_type_stats(&self) -> Result<Vec<EntityTypeCount>, GraphError> {
                self.0.get_entity_type_stats().await
            }
        }
    };
}

reads!(Neo4jGraphReader);
reads!(Neo4jGraphDatabase);

impl Neo4jGraphReader {
    /// A reader needs nothing made, and makes nothing.
    async fn ready(&self) -> Result<(), GraphError> {
        self.0.reached().await
    }
}

impl Neo4jGraphDatabase {
    /// Reach the database, and make each part of the schema that is not
    /// there.
    async fn ready(&self) -> Result<(), GraphError> {
        self.0.reached().await?;
        for made in schema::made() {
            self.0
                .connection
                .run(Statement {
                    text: Cow::Owned(made),
                    parameters: Map::new(),
                })
                .await?;
        }
        Ok(())
    }
}

impl GraphDatabase for Neo4jGraphDatabase {
    async fn create_resource(
        &self,
        resource: &ResourceDescriptor,
    ) -> Result<ResourceDescriptor, GraphError> {
        let properties = encode_resource(resource)?;
        // MERGE, so that the write is the same twice, and fills in a stub a
        // link made before the resource arrived: the node becomes exactly
        // the codec's row, and the stub's mark goes with the rest.
        let rows = self
            .0
            .run(statement(
                "MERGE (d:Resource {id: $id}) SET d = $properties RETURN properties(d) AS d",
                [
                    ("id", Value::from(resource.id.as_str())),
                    ("properties", Value::Object(properties)),
                ],
            ))
            .await?;
        let [row] = rows.as_slice() else {
            return Err(GraphError::Answered(format!(
                "storing a resource was answered with {} records",
                rows.len()
            )));
        };
        self::resource(field(row, "d")?)
    }

    async fn update_resource(
        &self,
        resource_id: &ResourceId,
        change: &ResourceChange,
    ) -> Result<ResourceDescriptor, GraphError> {
        let rows = self
            .0
            .run(statement(
                "MATCH (d:Resource {id: $id}) WHERE coalesce(d.stub, false) = false
                 SET d.archived = coalesce($archived, d.archived),
                     d.entityTypes = coalesce($entityTypes, d.entityTypes)
                 RETURN properties(d) AS d",
                [
                    ("id", Value::from(resource_id.as_str())),
                    ("archived", Value::from(change.archived())),
                    ("entityTypes", Value::from(change.entity_types())),
                ],
            ))
            .await?;
        match rows.first() {
            Some(row) => resource(field(row, "d")?),
            None => Err(GraphError::ResourceAbsent(resource_id.clone())),
        }
    }

    async fn delete_resource(&self, resource_id: &ResourceId) -> Result<(), GraphError> {
        // The node is left a stub, whether or not another resource's
        // annotation links here: a link that another transaction has written
        // and not committed is not seen, and would be deleted with the node.
        self.0
            .run(statement(
                "MATCH (d:Resource {id: $id})
                 SET d = {id: $id, stub: true}
                 WITH d
                 OPTIONAL MATCH (own:Annotation)-[:BELONGS_TO]->(d)
                 DETACH DELETE own",
                [("id", Value::from(resource_id.as_str()))],
            ))
            .await
            .map(drop)
    }

    async fn create_annotation(&self, annotation: &Annotation) -> Result<Annotation, GraphError> {
        let stored = intended_graph_annotation(annotation)?;
        let properties = encode_annotation(&stored)?;
        let on = target_source(&stored.target);
        let [tags, linked] = edge_parameters(&stored);
        // MERGE, so that an annotation stored again under its id is the one
        // annotation: its row becomes exactly the codec's, and its edges
        // exactly what it has.
        let rows = self
            .0
            .run(statement(
                concat!(
                    "MATCH (on:Resource {id: $on}) WHERE coalesce(on.stub, false) = false
                     MERGE (a:Annotation {id: $id})
                     SET a = $properties
                     WITH a, on
                     OPTIONAL MATCH (a)-[stale]->()
                     DELETE stale
                     WITH DISTINCT a, on
                     CREATE (a)-[:BELONGS_TO]->(on) ",
                    edges!(),
                    " RETURN a.id AS id"
                ),
                [
                    ("on", Value::from(on.as_str())),
                    ("id", Value::from(stored.id.as_str())),
                    ("properties", row_of(properties)),
                    tags,
                    linked,
                ],
            ))
            .await?;
        if rows.is_empty() {
            return Err(GraphError::ResourceAbsent(on.clone()));
        }
        Ok(stored)
    }

    async fn get_annotation(
        &self,
        annotation_id: &AnnotationId,
    ) -> Result<Option<Annotation>, GraphError> {
        self.0.get_annotation(annotation_id).await
    }

    async fn update_annotation(
        &self,
        annotation_id: &AnnotationId,
        updates: &Map<String, Value>,
    ) -> Result<Annotation, GraphError> {
        // The row becomes what the codec says the update leaves of the row
        // read, and its tag and reference edges exactly what that annotation
        // has: one the update took away goes.
        self.0
            .connection
            .read_then_write(
                statement(
                    concat!("MATCH (a:Annotation {id: $id}) ", with_tags!()),
                    [("id", Value::from(annotation_id.as_str()))],
                ),
                |rows| {
                    let Some(current) = annotations(&rows)?.into_iter().next() else {
                        return Err(GraphError::AnnotationAbsent(annotation_id.clone()));
                    };
                    let updated = updated_annotation(&current, updates)?;
                    let properties = encode_annotation(&updated)?;
                    let [tags, linked] = edge_parameters(&updated);
                    let write = statement(
                        concat!(
                            "MATCH (a:Annotation {id: $id})
                             SET a = $properties
                             WITH a
                             OPTIONAL MATCH (a)-[stale:TAGGED_AS|REFERENCES]->()
                             DELETE stale
                             WITH DISTINCT a ",
                            edges!()
                        ),
                        [
                            ("id", Value::from(annotation_id.as_str())),
                            ("properties", row_of(properties)),
                            tags,
                            linked,
                        ],
                    );
                    Ok((write, updated))
                },
            )
            .await
    }

    async fn delete_annotation(&self, annotation_id: &AnnotationId) -> Result<(), GraphError> {
        self.0
            .run(statement(
                "MATCH (a:Annotation {id: $id}) DETACH DELETE a",
                [("id", Value::from(annotation_id.as_str()))],
            ))
            .await
            .map(drop)
    }

    async fn store_turn(&self, added: &AddedTurn) -> Result<(), GraphError> {
        let AddedTurn {
            conversation_id,
            turn_id,
            turn:
                GraphTurn {
                    prior_turn_id,
                    resource_id,
                },
            created,
        } = added;
        let prior = prior_turn_id
            .as_ref()
            .map(|prior| turn_node_id(conversation_id, prior));
        // MERGE, so that a turn stored again is the one turn, its edges
        // exactly what it has. The turns that come after it keep theirs.
        let rows = self
            .0
            .run(statement(
                "OPTIONAL MATCH (before:Turn {id: $prior})
                 WITH before WHERE $prior IS NULL OR before IS NOT NULL
                 MERGE (c:Conversation {id: $conversationId})
                 ON CREATE SET c = $conversation
                 MERGE (t:Turn {id: $id})
                 SET t = $turn
                 WITH before, c, t
                 OPTIONAL MATCH (t)-[stale]->()
                 DELETE stale
                 WITH DISTINCT before, c, t
                 MERGE (m:Resource {id: $message})
                 ON CREATE SET m.stub = true
                 CREATE (t)-[:PART_OF]->(c), (t)-[:HAS_MESSAGE]->(m)
                 FOREACH (prior IN CASE WHEN before IS NULL THEN [] ELSE [before] END |
                   CREATE (t)-[:COMES_AFTER]->(prior))
                 RETURN t.id AS id",
                [
                    ("prior", Value::from(prior)),
                    ("conversationId", Value::from(conversation_id.as_str())),
                    (
                        "conversation",
                        row_of(encode_conversation(conversation_id, created)),
                    ),
                    ("id", Value::from(turn_node_id(conversation_id, turn_id))),
                    ("turn", row_of(encode_turn(conversation_id, turn_id))),
                    ("message", Value::from(resource_id.as_str())),
                ],
            ))
            .await?;
        match prior_turn_id {
            Some(prior) if rows.is_empty() => Err(GraphError::TurnAbsent {
                conversation_id: conversation_id.clone(),
                turn_id: prior.clone(),
            }),
            _ => Ok(()),
        }
    }

    async fn give_texts(
        &self,
        conversation_id: &ConversationId,
        given: &[ResourceId],
    ) -> Result<(), GraphError> {
        let given: Vec<&str> = given.iter().map(ResourceId::as_str).collect();
        let rows = self
            .0
            .run(statement(
                "MATCH (c:Conversation {id: $id})
                 FOREACH (text IN $given |
                   MERGE (r:Resource {id: text})
                   ON CREATE SET r.stub = true
                   MERGE (c)-[:WAS_GIVEN]->(r))
                 RETURN c.id AS id",
                [
                    ("id", Value::from(conversation_id.as_str())),
                    ("given", Value::from(given)),
                ],
            ))
            .await?;
        if rows.is_empty() {
            return Err(GraphError::ConversationAbsent(conversation_id.clone()));
        }
        Ok(())
    }

    async fn get_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<Option<GraphConversation>, GraphError> {
        let rows = self
            .0
            .run(statement(
                "MATCH (c:Conversation {id: $id})
                 RETURN properties(c) AS conversation,
                   [(t:Turn)-[:PART_OF]->(c) | {
                     turnId: t.turnId,
                     after: [(t)-[:COMES_AFTER]->(before:Turn) | before.turnId],
                     messages: [(t)-[:HAS_MESSAGE]->(m:Resource) | m.id]}] AS turns,
                   [(c)-[:WAS_GIVEN]->(r:Resource) | r.id] AS given",
                [("id", Value::from(conversation_id.as_str()))],
            ))
            .await?;
        let Some(row) = rows.first() else {
            return Ok(None);
        };
        let turns = listed(row, "turns")?.iter().map(|turn| {
            let turn = members(turn)?;
            Ok(HeldTurn {
                turn_id: text(field(turn, "turnId")?)?,
                after: names(field(turn, "after")?)?,
                messages: names(field(turn, "messages")?)?,
            })
        });
        Ok(Some(decode_held_conversation(
            &texts(field(row, "conversation")?)?,
            turns.collect::<Result<_, GraphError>>()?,
            &names(field(row, "given")?)?,
        )?))
    }

    async fn delete_conversation(
        &self,
        conversation_id: &ConversationId,
    ) -> Result<(), GraphError> {
        self.0
            .run(statement(
                "MATCH (c:Conversation {id: $id})
                 OPTIONAL MATCH (t:Turn {conversationId: $id})
                 DETACH DELETE t, c",
                [("id", Value::from(conversation_id.as_str()))],
            ))
            .await
            .map(drop)
    }

    async fn clear_database(&self) -> Result<(), GraphError> {
        self.0
            .run(statement("MATCH (n) DETACH DELETE n", []))
            .await
            .map(drop)
    }
}
