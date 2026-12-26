//! The Neo4j store and reader, held against a real Neo4j: to the table
//! every store is held to, and to what only a Neo4j shows.
//!
//! `make test-neo4j-live` (scripts/test-neo4j-live.sh) runs it against a
//! Neo4j of the run's own, and CI's `neo4j-live` job runs that target. The
//! Neo4j is the image the launcher runs. The example takes the server's
//! Bolt address and its Query API's as arguments, and the password of its
//! user `neo4j` on standard input:
//!
//! ```text
//! printf '%s\n' "$password" | cargo run --example neo4j_live -- bolt://127.0.0.1:7687 http://127.0.0.1:7474
//! ```
//!
//! Everything the database `neo4j` holds is deleted before each check, and
//! so is every constraint and every index but Neo4j's own: point it at no
//! Neo4j that holds anything to keep.
//!
//! What is held: every case of Protocol's `graph/store-cases.json`, through
//! the runner `tests/memory.rs` runs too, with the store over each
//! connection and readers over both; and, read back by requests of this
//! file's own and never through the store, that the writing store makes the
//! schema Protocol's graph schema table states when it connects, and makes
//! it once; that it takes a schema another store made under other names as
//! it is, and makes what that one lacks; that a reader makes nothing in its
//! database; that what the store writes is the table's labels, types and
//! stub, each node exactly its codec's row; that a listing orders resources,
//! and a read annotations and conversations, by the instant each date names,
//! whatever offset it is written at;
//! that an update of an annotation the codec refuses leaves no transaction
//! open; that of two deletes that each wait for a lock the other holds, both
//! are taken; and that deleting a resource fails neither a writer that stores
//! it again nor one that links to it, whose link is followed once the
//! resource is stored.

#[cfg(feature = "neo4j")]
#[path = "../tests/store_cases/mod.rs"]
mod store_cases;

#[cfg(feature = "neo4j")]
mod live {
    use std::collections::BTreeSet;
    use std::future::Future;
    use std::io::BufRead;
    use std::pin::Pin;
    use std::sync::Arc;

    use reqwest::Url;
    use reqwest::header::ACCEPT;
    use serde_json::{Map, Value, json};
    use xynolog::read_as;
    use xynolog::types::{
        Annotation, AnnotationId, ConversationId, Neo4jGraphConfig, ResourceDescriptor, ResourceId,
        TurnId,
    };
    use xynolog_graph::codec::{
        encode_annotation, encode_conversation, encode_resource, encode_turn,
        intended_graph_annotation,
    };
    use xynolog_graph::listing::query_resources;
    use xynolog_graph::schema::{nodes, schema};
    use xynolog_graph::store::{
        AddedTurn, GraphDatabase, GraphError, GraphReader, GraphTurn, Reference, ResourceQuery,
    };
    use xynolog_graph_drivers::neo4j::{Neo4jGraphDatabase, Neo4jGraphReader};

    use super::store_cases;

    /// The user the launcher's Neo4j is signed in to as.
    const USER: &str = "neo4j";
    /// The database a Neo4j makes when it first starts.
    const DATABASE: &str = "neo4j";

    /// What `SHOW CONSTRAINTS` names a constraint that keeps a property
    /// unique among its label's, and `SHOW INDEXES` an index of the kind
    /// `CREATE INDEX` makes.
    const UNIQUE: &str = "constraint UNIQUENESS";
    const INDEX: &str = "index RANGE";

    /// How many times writes are made to race, over each connection.
    const ROUNDS: usize = 50;

    /// The Neo4j, as this file asks it.
    struct Live {
        bolt: Neo4jGraphConfig,
        query_api: Neo4jGraphConfig,
        password: String,
        http: reqwest::Client,
        /// The Query API's statement endpoint, which this file's own requests go to.
        query: Url,
    }

    /// A constraint or an index, as Neo4j shows it.
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
    struct Made {
        kind: String,
        labels: Vec<String>,
        properties: Vec<String>,
    }

    fn texts(listed: &Value) -> Vec<String> {
        listed
            .as_array()
            .unwrap_or_else(|| panic!("{listed} is no list"))
            .iter()
            .map(|item| {
                item.as_str()
                    .unwrap_or_else(|| panic!("{item} is no text"))
                    .to_owned()
            })
            .collect()
    }

    fn config(uri: &str) -> Neo4jGraphConfig {
        serde_json::from_value(json!({
            "type": "neo4j",
            "uri": uri,
            "username": USER,
            "passwordEnv": "NEO4J_PASSWORD",
            "database": DATABASE,
        }))
        .expect("a Neo4j configuration")
    }

    impl Live {
        /// The store and each reader, by the connection they are over.
        fn over(&self) -> [(&'static str, &Neo4jGraphConfig); 2] {
            [("Bolt", &self.bolt), ("the Query API", &self.query_api)]
        }

        async fn store(&self, config: &Neo4jGraphConfig) -> Neo4jGraphDatabase {
            let store = Neo4jGraphDatabase::new(config, &self.password).expect("a store");
            store.connect().await.expect("the store is connected");
            store
        }

        async fn reader(&self, config: &Neo4jGraphConfig) -> Neo4jGraphReader {
            let reader = Neo4jGraphReader::new(config, &self.password).expect("a reader");
            reader.connect().await.expect("the reader is connected");
            reader
        }

        /// A statement of this file's own, over the Query API, and every
        /// record it answers.
        async fn ask(&self, statement: &str, parameters: Value) -> Vec<Map<String, Value>> {
            let answer = self
                .http
                .post(self.query.clone())
                .basic_auth(USER, Some(&self.password))
                .header(ACCEPT, "application/json")
                .json(&json!({"statement": statement, "parameters": parameters}))
                .send()
                .await
                .expect("the Query API is reached");
            let status = answer.status();
            let answered: Value = answer.json().await.expect("the Query API answers JSON");
            assert!(
                answered["errors"].as_array().is_none_or(Vec::is_empty),
                "{statement}: {status} {answered}"
            );
            let fields = texts(&answered["data"]["fields"]);
            answered["data"]["values"]
                .as_array()
                .expect("a list of records")
                .iter()
                .map(|record| {
                    let record = record.as_array().expect("a record");
                    fields.iter().cloned().zip(record.iter().cloned()).collect()
                })
                .collect()
        }

        /// Delete every node, every constraint, and every index but Neo4j's
        /// own lookups of labels and of types.
        async fn wipe(&self) {
            self.ask("MATCH (n) DETACH DELETE n", json!({})).await;
            for row in self.ask("SHOW CONSTRAINTS YIELD name", json!({})).await {
                let name = row["name"].as_str().expect("a constraint's name");
                self.ask(
                    &format!("DROP CONSTRAINT `{}`", name.replace('`', "``")),
                    json!({}),
                )
                .await;
            }
            for row in self
                .ask(
                    "SHOW INDEXES YIELD name, type WHERE type <> 'LOOKUP' RETURN name",
                    json!({}),
                )
                .await
            {
                let name = row["name"].as_str().expect("an index's name");
                self.ask(
                    &format!("DROP INDEX `{}`", name.replace('`', "``")),
                    json!({}),
                )
                .await;
            }
        }

        /// Every constraint, and every index no constraint owns but Neo4j's
        /// own lookups, as Neo4j shows them.
        async fn schema_made(&self) -> Vec<Made> {
            let mut made: Vec<Made> = Vec::new();
            for (prefix, statement) in [
                (
                    "constraint",
                    "SHOW CONSTRAINTS YIELD type, labelsOrTypes, properties",
                ),
                (
                    "index",
                    "SHOW INDEXES YIELD type, labelsOrTypes, properties, owningConstraint
                     WHERE owningConstraint IS NULL AND type <> 'LOOKUP'
                     RETURN type, labelsOrTypes, properties",
                ),
            ] {
                for row in self.ask(statement, json!({})).await {
                    made.push(Made {
                        kind: format!("{prefix} {}", row["type"].as_str().expect("a type")),
                        labels: texts(&row["labelsOrTypes"]),
                        properties: texts(&row["properties"]),
                    });
                }
            }
            made.sort();
            made
        }

        /// Everything a database holds that a reader could make or change:
        /// its constraints and indexes, Neo4j's own included, and how many
        /// nodes and relationships it holds.
        async fn everything(&self) -> Value {
            let constraints = self
                .ask(
                    "SHOW CONSTRAINTS YIELD name, type, labelsOrTypes, properties
                     RETURN name, type, labelsOrTypes, properties ORDER BY name",
                    json!({}),
                )
                .await;
            let indexes = self
                .ask(
                    "SHOW INDEXES YIELD name, type, labelsOrTypes, properties
                     RETURN name, type, labelsOrTypes, properties ORDER BY name",
                    json!({}),
                )
                .await;
            let counted = self
                .ask(
                    "OPTIONAL MATCH (n) WITH count(n) AS nodes
                     OPTIONAL MATCH ()-[r]->() RETURN nodes, count(r) AS relationships",
                    json!({}),
                )
                .await;
            json!({"constraints": constraints, "indexes": indexes, "counted": counted})
        }
    }

    /// The schema Protocol's graph schema table states: each kind of node
    /// kept one of its key, and indexed by each of its lookups.
    fn stated() -> Vec<Made> {
        let mut stated: Vec<Made> = nodes()
            .into_iter()
            .flat_map(|node| {
                let label = vec![node.label.clone()];
                std::iter::once(Made {
                    kind: UNIQUE.to_owned(),
                    labels: label.clone(),
                    properties: vec![node.key.clone()],
                })
                .chain(node.lookups.iter().map(move |lookup| Made {
                    kind: INDEX.to_owned(),
                    labels: label.clone(),
                    properties: vec![lookup.clone()],
                }))
            })
            .collect();
        stated.sort();
        stated
    }

    fn resource(id: &str, name: &str, created: &str) -> ResourceDescriptor {
        read_as(json!({
            "@context": "https://schema.org/",
            "@id": id,
            "name": name,
            "entityTypes": ["Place"],
            "representations": [{"mediaType": "text/plain", "checksum": "sha256:test-content", "rel": "display", "storageUri": format!("file:///kb/{id}.md")}],
            "archived": false,
            "dateCreated": created,
            "wasAttributedTo": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
        }))
        .expect("a resource")
    }

    fn linking(id: &str, on: &str, to: &str) -> Annotation {
        read_as(json!({
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": id,
            "motivation": "linking",
            "target": {"source": on, "selector": {"type": "TextQuoteSelector", "exact": "some words"}},
            "creator": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
            "created": "2020-03-04T05:06:07.000Z",
            "body": [
                {"type": "TextualBody", "value": "Person", "purpose": "tagging"},
                {"type": "SpecificResource", "source": to, "purpose": "linking"},
            ],
        }))
        .expect("an annotation")
    }

    /// A turn of the conversation `c-1`, whose message is the resource.
    fn turn_of(id: &str, after: Option<&str>, message: &str, created: &str) -> AddedTurn {
        let turn = |id: &str| TurnId::new(id).expect("an id");
        AddedTurn {
            conversation_id: ConversationId::new("c-1").expect("an id"),
            turn_id: turn(id),
            turn: GraphTurn {
                prior_turn_id: after.map(turn),
                resource_id: ResourceId::new(message).expect("an id"),
            },
            created: created.to_owned(),
        }
    }

    /// A codec's row, as a node's properties.
    fn row_of(row: impl IntoIterator<Item = (String, String)>) -> Value {
        Value::Object(
            row.into_iter()
                .map(|(name, text)| (name, Value::from(text)))
                .collect(),
        )
    }

    async fn every_case_with_the_store_over_bolt(live: Arc<Live>) {
        let store = live.store(&live.bolt).await;
        let readers = [
            live.reader(&live.bolt).await,
            live.reader(&live.query_api).await,
        ];
        store_cases::hold_every_case(&store, &readers).await;
    }

    async fn every_case_with_the_store_over_the_query_api(live: Arc<Live>) {
        let store = live.store(&live.query_api).await;
        let readers = [
            live.reader(&live.query_api).await,
            live.reader(&live.bolt).await,
        ];
        store_cases::hold_every_case(&store, &readers).await;
    }

    async fn the_store_makes_the_tables_schema_when_it_connects_and_makes_it_once(live: Arc<Live>) {
        for (over, config) in live.over() {
            live.wipe().await;
            let store = live.store(config).await;
            assert_eq!(live.schema_made().await, stated(), "over {over}");
            store.connect().await.expect("connected again");
            assert_eq!(
                live.schema_made().await,
                stated(),
                "over {over}, connected again"
            );
        }
    }

    async fn a_schema_another_store_made_under_other_names_is_taken_as_it_is(live: Arc<Live>) {
        for (over, config) in live.over() {
            live.wipe().await;
            // The names the Weaver gave them while it was written in Python, with none that keeps an entity type one of its name.
            for made in [
                "CREATE CONSTRAINT doc_id IF NOT EXISTS FOR (d:Resource) REQUIRE d.id IS UNIQUE",
                "CREATE CONSTRAINT sel_id IF NOT EXISTS FOR (s:Annotation) REQUIRE s.id IS UNIQUE",
                "CREATE INDEX doc_name IF NOT EXISTS FOR (d:Resource) ON (d.name)",
                "CREATE INDEX doc_entity_types IF NOT EXISTS FOR (d:Resource) ON (d.entityTypes)",
                "CREATE INDEX sel_doc_id IF NOT EXISTS FOR (s:Annotation) ON (s.resourceId)",
            ] {
                live.ask(made, json!({})).await;
            }
            live.store(config).await;
            assert_eq!(live.schema_made().await, stated(), "over {over}");
        }
    }

    async fn a_reader_makes_nothing_in_its_database(live: Arc<Live>) {
        for (over, config) in live.over() {
            live.wipe().await;
            let before = live.everything().await;
            let reader = live.reader(config).await;
            let on = ResourceId::new("res-on").expect("an id");
            assert_eq!(reader.get_resource(&on).await.expect("read"), None);
            let listing = reader
                .list_resources(&ResourceQuery {
                    entity_types: vec!["Person".to_owned()],
                    search: Some("cedar".to_owned()),
                    archived: Some(false),
                    offset: 0,
                    limit: 10,
                })
                .await
                .expect("listed");
            assert_eq!((listing.resources.len(), listing.total), (0, 0));
            assert!(
                reader
                    .get_resource_annotations(&on)
                    .await
                    .expect("read")
                    .is_empty()
            );
            assert!(
                reader
                    .get_resource_referenced_by(&on, None)
                    .await
                    .expect("read")
                    .is_empty()
            );
            assert!(
                reader
                    .get_resource_connections(&on)
                    .await
                    .expect("read")
                    .is_empty()
            );
            assert!(
                reader
                    .get_entity_type_stats()
                    .await
                    .expect("read")
                    .is_empty()
            );
            reader.disconnect().await.expect("let go");
            assert_eq!(live.everything().await, before, "over {over}");
        }
    }

    /// A node as this file reads it: its labels and its properties.
    fn node(labels: &str, properties: Value) -> Value {
        json!({"labels": [labels], "properties": properties})
    }

    async fn what_the_store_writes_is_the_tables_names_and_each_node_its_codecs_row(
        live: Arc<Live>,
    ) {
        let graph = schema();
        let by_name = serde_json::to_value(&graph.nodes).expect("the table's nodes");
        let label = |name: &str| by_name[name]["label"].as_str().expect("a label").to_owned();
        let [
            resource_label,
            annotation_label,
            entity_type_label,
            conversation_label,
            turn_label,
        ] = [
            "resource",
            "annotation",
            "entityType",
            "conversation",
            "turn",
        ]
        .map(label);
        let stub_label = label(&graph.stub.node);
        let stub_key = by_name[&graph.stub.node]["key"]
            .as_str()
            .expect("a key")
            .to_owned();
        for (over, config) in live.over() {
            live.wipe().await;
            let store = live.store(config).await;
            let on = store
                .create_resource(&resource("res-on", "On", "2020-03-04T05:06:07.000Z"))
                .await
                .expect("stored");
            let linked = store
                .create_annotation(&linking("ann-linked", "res-on", "res-unseen"))
                .await
                .expect("stored");
            let began = "2020-03-04T05:06:07.000Z";
            let first = turn_of("t-1", None, "res-on", began);
            let second = turn_of("t-2", Some("t-1"), "res-on", "2020-03-04T05:06:08.000Z");
            for turn in [&first, &second] {
                store.store_turn(turn).await.expect("stored");
            }
            store
                .give_texts(&first.conversation_id, std::slice::from_ref(&on.id))
                .await
                .expect("given");
            let row = Value::Object(encode_resource(&on).expect("a row"));
            let annotation_row = row_of(
                encode_annotation(&intended_graph_annotation(&linked).expect("as stored"))
                    .expect("a row"),
            );
            let conversation_row = row_of(encode_conversation(&first.conversation_id, began));
            let [first_row, second_row] = [&first, &second]
                .map(|added| row_of(encode_turn(&added.conversation_id, &added.turn_id)));
            let stub = json!({stub_key.clone(): "res-unseen", graph.stub.marker.clone(): true});
            let tag = json!({"name": "Person"});

            let mut held: Vec<String> = live
                .ask(
                    "MATCH (n) RETURN {labels: labels(n), properties: properties(n)} AS n",
                    json!({}),
                )
                .await
                .into_iter()
                .map(|row| row["n"].to_string())
                .collect();
            held.sort();
            let mut stated: Vec<String> = [
                node(&resource_label, row.clone()),
                node(&annotation_label, annotation_row.clone()),
                node(&entity_type_label, tag.clone()),
                node(&stub_label, stub.clone()),
                node(&conversation_label, conversation_row.clone()),
                node(&turn_label, first_row.clone()),
                node(&turn_label, second_row.clone()),
            ]
            .iter()
            .map(Value::to_string)
            .collect();
            stated.sort();
            assert_eq!(held, stated, "the nodes, over {over}");

            let mut joined: Vec<String> = live
                .ask(
                    "MATCH (from)-[r]->(to)
                     RETURN {from: properties(from), type: type(r), to: properties(to)} AS r",
                    json!({}),
                )
                .await
                .into_iter()
                .map(|row| row["r"].to_string())
                .collect();
            joined.sort();
            let relationships = &graph.relationships;
            let mut stated: Vec<String> = [
                (&annotation_row, &relationships.belongs_to, &row),
                (&annotation_row, &relationships.references, &stub),
                (&annotation_row, &relationships.tagged_as, &tag),
                (&first_row, &relationships.part_of, &conversation_row),
                (&second_row, &relationships.part_of, &conversation_row),
                (&second_row, &relationships.comes_after, &first_row),
                (&first_row, &relationships.has_message, &row),
                (&second_row, &relationships.has_message, &row),
                (&conversation_row, &relationships.was_given, &row),
            ]
            .into_iter()
            .map(|(from, relationship, to)| {
                json!({"from": from, "type": relationship.r#type, "to": to}).to_string()
            })
            .collect();
            stated.sort();
            assert_eq!(joined, stated, "the relationships, over {over}");

            // Storing the resource a link waits for fills the stub in: the
            // one node, its codec's row, and no mark.
            let unseen = store
                .create_resource(&resource(
                    "res-unseen",
                    "Unseen",
                    "2020-03-04T05:06:07.000Z",
                ))
                .await
                .expect("stored");
            let filled = live
                .ask(
                    "MATCH (n) WHERE n[$key] = $id RETURN properties(n) AS p",
                    json!({"key": stub_key, "id": "res-unseen"}),
                )
                .await;
            assert_eq!(
                filled
                    .iter()
                    .map(|row| row["p"].clone())
                    .collect::<Vec<_>>(),
                [Value::Object(encode_resource(&unseen).expect("a row"))],
                "the stub filled in, over {over}"
            );
        }
    }

    async fn a_listing_orders_by_the_instant_a_date_names_whatever_its_offset(live: Arc<Live>) {
        // By the text of their dates, newest first: c, a, d, b, e, f. By
        // the instants they name: f, e, then c and d at one moment and so by
        // id, b, a.
        let dated = [
            ("res-a", "2026-01-01T00:30:00.000+01:00"),
            ("res-b", "2025-12-31T23:45:00.000Z"),
            ("res-c", "2026-01-01T01:00:00.000+01:00"),
            ("res-d", "2026-01-01T00:00:00.000Z"),
            ("res-e", "2025-12-31T19:15:00.000-05:00"),
            ("res-f", "2026-01-01T05:15:00.250+05:00"),
        ];
        let store = live.store(&live.bolt).await;
        let mut held = Vec::new();
        for (id, created) in dated {
            held.push(
                store
                    .create_resource(&resource(id, "Dated", created))
                    .await
                    .expect("stored"),
            );
        }
        let reader = live.reader(&live.query_api).await;
        for (offset, limit) in [(0, 10), (1, 3)] {
            let query = ResourceQuery {
                entity_types: Vec::new(),
                search: None,
                archived: None,
                offset,
                limit,
            };
            let ids = |listed: &[ResourceDescriptor]| -> Vec<String> {
                listed
                    .iter()
                    .map(|resource| resource.id.to_string())
                    .collect()
            };
            let due = query_resources(held.clone(), &query).expect("the listing's own");
            for (by, listing) in [
                (
                    "the store",
                    store.list_resources(&query).await.expect("listed"),
                ),
                (
                    "a reader",
                    reader.list_resources(&query).await.expect("listed"),
                ),
            ] {
                assert_eq!(
                    (ids(&listing.resources), listing.total),
                    (ids(&due.resources), due.total),
                    "{by}, offset {offset}, limit {limit}"
                );
            }
        }
        assert_eq!(
            query_resources(
                held,
                &ResourceQuery {
                    entity_types: Vec::new(),
                    search: None,
                    archived: None,
                    offset: 0,
                    limit: 10,
                }
            )
            .expect("the listing's own")
            .resources
            .iter()
            .map(|resource| resource.id.to_string())
            .collect::<Vec<_>>(),
            ["res-f", "res-e", "res-c", "res-d", "res-b", "res-a"],
            "the listing's own order, which the store's is held to"
        );
    }

    async fn what_refers_to_a_resource_is_answered_by_the_instant_of_each_whatever_its_offset(
        live: Arc<Live>,
    ) {
        // By the text of their dates, newest first: c, a, d, b. By the
        // instants they name: c and d at one moment and so by id, b, a.
        let dated = [
            ("ann-a", "2026-01-01T00:30:00.000+01:00"),
            ("ann-b", "2025-12-31T23:45:00.000Z"),
            ("ann-c", "2026-01-01T01:00:00.000+01:00"),
            ("ann-d", "2026-01-01T00:00:00.000Z"),
        ];
        let store = live.store(&live.bolt).await;
        for id in ["res-on", "res-to"] {
            store
                .create_resource(&resource(id, "Dated", "2020-03-04T05:06:07.000Z"))
                .await
                .expect("stored");
        }
        for (id, created) in dated {
            let annotation = Annotation {
                created: created.to_owned(),
                ..linking(id, "res-on", "res-to")
            };
            store
                .create_annotation(&annotation)
                .await
                .expect("annotated");
        }
        // It begins after b was made and before d was, and by the text of its date after them all.
        let began = "2026-01-01T02:50:00.000+03:00";
        store
            .store_turn(&turn_of("t-1", None, "res-to", began))
            .await
            .expect("stored");
        let [on, to] = ["res-on", "res-to"].map(|id| ResourceId::new(id).expect("an id"));
        for (over, config) in live.over() {
            let reader = live.reader(config).await;
            let referring = reader
                .get_resource_referenced_by(&to, None)
                .await
                .expect("read");
            let referring: Vec<&str> = referring
                .iter()
                .map(|reference| match reference {
                    Reference::Annotation(annotation) => annotation.id.as_str(),
                    Reference::Conversation(conversation_id) => conversation_id.as_str(),
                })
                .collect();
            assert_eq!(
                referring,
                ["ann-c", "ann-d", "c-1", "ann-b", "ann-a"],
                "what refers to a resource, over {over}"
            );
            let connections = reader.get_resource_connections(&on).await.expect("read");
            let [connection] = connections.as_slice() else {
                panic!("{over}: one resource is linked to: {connections:?}");
            };
            for (read, answered) in [
                (
                    "the annotations on a resource",
                    reader.get_resource_annotations(&on).await.expect("read"),
                ),
                ("those of a connection", connection.annotations.clone()),
            ] {
                assert_eq!(
                    answered
                        .iter()
                        .map(|annotation| annotation.id.as_str())
                        .collect::<Vec<_>>(),
                    ["ann-c", "ann-d", "ann-b", "ann-a"],
                    "{read}, over {over}"
                );
            }
        }
    }

    async fn an_update_the_codec_refuses_leaves_no_transaction_open(live: Arc<Live>) {
        for (over, config) in live.over() {
            live.wipe().await;
            let store = live.store(config).await;
            store
                .create_resource(&resource("res-on", "On", "2020-03-04T05:06:07.000Z"))
                .await
                .expect("stored");
            let stored = store
                .create_annotation(&linking("ann-fixed", "res-on", "res-to"))
                .await
                .expect("stored");
            let moved: Map<String, Value> =
                serde_json::from_value(json!({"target": {"source": "res-other"}}))
                    .expect("an update");
            let refused = store
                .update_annotation(&stored.id, &moved)
                .await
                .expect_err("an annotation is not moved");
            assert!(
                matches!(refused, GraphError::Codec(_)),
                "over {over}: {refused:?}"
            );
            let absent = store
                .update_annotation(
                    &AnnotationId::new("ann-nobody").expect("an id"),
                    &Map::new(),
                )
                .await
                .expect_err("no such annotation");
            assert!(
                matches!(absent, GraphError::AnnotationAbsent(_)),
                "over {over}: {absent:?}"
            );
            let open = live
                .ask(
                    "SHOW TRANSACTIONS YIELD transactionId, currentQuery, status
                     WHERE NOT currentQuery STARTS WITH 'SHOW TRANSACTIONS'
                     RETURN transactionId, currentQuery, status",
                    json!({}),
                )
                .await;
            assert!(open.is_empty(), "over {over}: {open:?}");
            assert_eq!(
                store.get_annotation(&stored.id).await.expect("read"),
                Some(stored),
                "over {over}"
            );
        }
    }

    type Write = Pin<Box<dyn Future<Output = Result<(), GraphError>> + Send>>;

    /// Every write of `writes`, begun at once, and each taken.
    async fn all_take(over: &str, writes: Vec<Write>) {
        let begun: Vec<_> = writes.into_iter().map(tokio::spawn).collect();
        for write in begun {
            write
                .await
                .expect("the write ran")
                .unwrap_or_else(|failed| panic!("over {over}: {failed}"));
        }
    }

    async fn two_resources_that_link_to_each_other_and_are_deleted_at_once_are_both_deleted(
        live: Arc<Live>,
    ) {
        for (over, config) in live.over() {
            live.wipe().await;
            let store = Arc::new(live.store(config).await);
            for _ in 0..ROUNDS {
                let ends = [("res-one", "res-two"), ("res-two", "res-one")];
                for (id, _) in ends {
                    store
                        .create_resource(&resource(id, id, "2020-03-04T05:06:07.000Z"))
                        .await
                        .expect("stored");
                }
                for (on, to) in ends {
                    store
                        .create_annotation(&linking(&format!("ann-{on}"), on, to))
                        .await
                        .expect("stored");
                }
                // Each delete needs both resources, its own first: Neo4j cancels one of the two.
                let mut deletes: Vec<Write> = Vec::new();
                for (id, _) in ends {
                    let store = Arc::clone(&store);
                    deletes.push(Box::pin(async move {
                        store
                            .delete_resource(&ResourceId::new(id).expect("an id"))
                            .await
                    }));
                }
                all_take(over, deletes).await;
                let left = live
                    .ask(
                        "MATCH (n:Resource|Annotation) WHERE coalesce(n.stub, false) = false
                         RETURN n.id AS id",
                        json!({}),
                    )
                    .await;
                assert!(left.is_empty(), "over {over}: {left:?}");
            }
        }
    }

    async fn a_resource_deleted_as_it_is_stored_and_linked_to_fails_neither_and_keeps_the_link(
        live: Arc<Live>,
    ) {
        for (over, config) in live.over() {
            live.wipe().await;
            let store = Arc::new(live.store(config).await);
            let raced = resource("res-raced", "Raced", "2020-03-04T05:06:07.000Z");
            for _ in 0..ROUNDS {
                // A link that was there before the delete would hide that one of this round was lost.
                store.clear_database().await.expect("cleared");
                store
                    .create_resource(&resource("res-on", "On", "2020-03-04T05:06:07.000Z"))
                    .await
                    .expect("stored");
                store.create_resource(&raced).await.expect("stored");
                let deleted = Arc::clone(&store);
                let stored = Arc::clone(&store);
                let linked = Arc::clone(&store);
                let again = raced.clone();
                let link = linking("ann-raced", "res-on", "res-raced");
                all_take(
                    over,
                    vec![
                        Box::pin(async move {
                            deleted
                                .delete_resource(&ResourceId::new("res-raced").expect("an id"))
                                .await
                        }),
                        Box::pin(async move { stored.create_resource(&again).await.map(drop) }),
                        Box::pin(async move { linked.create_annotation(&link).await.map(drop) }),
                    ],
                )
                .await;
                store.create_resource(&raced).await.expect("stored again");
                let links = store
                    .get_resource_referenced_by(&raced.id, None)
                    .await
                    .expect("read");
                let [Reference::Annotation(link)] = links.as_slice() else {
                    panic!("{over}: {links:?} is one link");
                };
                assert_eq!(link.id.as_str(), "ann-raced", "over {over}");
            }
        }
    }

    type Check = fn(Arc<Live>) -> Pin<Box<dyn Future<Output = ()> + Send>>;

    pub(super) async fn run() -> bool {
        let _ = rustls::crypto::ring::default_provider().install_default();
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let [bolt, query_api] = arguments.as_slice() else {
            eprintln!(
                "usage: neo4j_live <bolt uri> <query api uri>, with the password of the user neo4j on standard input"
            );
            return false;
        };
        let mut password = String::new();
        std::io::stdin()
            .lock()
            .read_line(&mut password)
            .expect("the password on standard input");
        let mut query = Url::parse(query_api).expect("the Query API's address");
        query
            .path_segments_mut()
            .expect("a server's root")
            .clear()
            .extend(["db", DATABASE, "query", "v2"]);
        let live = Arc::new(Live {
            bolt: config(bolt),
            query_api: config(query_api),
            password: password.trim().to_owned(),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("a client"),
            query,
        });
        let checks: [(&str, Check); 11] = [
            (
                "every case of the store table, the store over Bolt and readers over both",
                |live| Box::pin(every_case_with_the_store_over_bolt(live)),
            ),
            (
                "every case of the store table, the store over the Query API and readers over both",
                |live| Box::pin(every_case_with_the_store_over_the_query_api(live)),
            ),
            (
                "the store makes the table's schema when it connects, and makes it once",
                |live| {
                    Box::pin(
                        the_store_makes_the_tables_schema_when_it_connects_and_makes_it_once(live),
                    )
                },
            ),
            (
                "a schema another store made under other names is taken as it is",
                |live| {
                    Box::pin(a_schema_another_store_made_under_other_names_is_taken_as_it_is(live))
                },
            ),
            ("a reader makes nothing in its database", |live| {
                Box::pin(a_reader_makes_nothing_in_its_database(live))
            }),
            (
                "what the store writes is the table's names, and each node its codec's row",
                |live| {
                    Box::pin(
                        what_the_store_writes_is_the_tables_names_and_each_node_its_codecs_row(
                            live,
                        ),
                    )
                },
            ),
            (
                "a listing orders by the instant a date names, whatever its offset",
                |live| {
                    Box::pin(a_listing_orders_by_the_instant_a_date_names_whatever_its_offset(live))
                },
            ),
            (
                "what refers to a resource is answered by the instant of each, whatever its offset",
                |live| {
                    Box::pin(
                        what_refers_to_a_resource_is_answered_by_the_instant_of_each_whatever_its_offset(
                            live,
                        ),
                    )
                },
            ),
            (
                "an update the codec refuses leaves no transaction open",
                |live| Box::pin(an_update_the_codec_refuses_leaves_no_transaction_open(live)),
            ),
            (
                "two resources that link to each other and are deleted at once are both deleted",
                |live| {
                    Box::pin(
                        two_resources_that_link_to_each_other_and_are_deleted_at_once_are_both_deleted(
                            live,
                        ),
                    )
                },
            ),
            (
                "a resource deleted as it is stored and linked to fails neither, and keeps the link",
                |live| {
                    Box::pin(a_resource_deleted_as_it_is_stored_and_linked_to_fails_neither_and_keeps_the_link(live))
                },
            ),
        ];
        let mut failed = BTreeSet::new();
        for (name, check) in checks {
            live.wipe().await;
            // Each in a task of its own, so that one that fails is reported and the others still run.
            match tokio::spawn(check(Arc::clone(&live))).await {
                Ok(()) => println!("ok      {name}"),
                Err(_) => {
                    println!("FAILED  {name}");
                    failed.insert(name);
                }
            }
        }
        live.wipe().await;
        failed.is_empty()
    }
}

#[cfg(feature = "neo4j")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    if live::run().await {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(not(feature = "neo4j"))]
fn main() -> std::process::ExitCode {
    eprintln!("the live leg asks a Neo4j: build it with the `neo4j` feature");
    std::process::ExitCode::FAILURE
}
