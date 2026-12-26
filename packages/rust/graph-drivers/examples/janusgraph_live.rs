//! The JanusGraph store and reader, held against a real JanusGraph: to the
//! table every store is held to, and to what only a JanusGraph shows.
//!
//! `make test-janusgraph-live` (scripts/test-janusgraph-live.sh) runs it
//! against two JanusGraphs of the run's own, each serving Gremlin over
//! HTTP, and CI's `janusgraph-live` job runs that target. The example takes
//! the address of each as `host:port`: the first, which every check but one
//! writes to; and the second, which holds nothing when the run starts and
//! which only the check of a JanusGraph that holds data without the store's
//! indexes writes to:
//!
//! ```text
//! cargo run --example janusgraph_live -- 127.0.0.1:8182 127.0.0.1:8183
//! ```
//!
//! Every vertex the first holds is dropped before each check: point it at
//! no JanusGraph that holds anything to keep.
//!
//! What is held: every case of Protocol's `graph/store-cases.json`, through
//! the runner `tests/memory.rs` runs too, with the store and a reader; and,
//! read back by Groovy scripts of this file's own, each answering JSON text,
//! and never through the store: that a reader makes nothing; that a
//! JanusGraph that holds data without the store's indexes is refused when
//! the store connects, naming them, and that nothing is made in it; that
//! the store makes its indexes when it connects, makes them once, and is
//! connected only when the server has taken them in; that what the store
//! writes is the table's labels, edge labels and stub, each vertex exactly
//! its codec's row; that writers at once leave one vertex of each key; that
//! a resource rebuilt as it is linked to keeps the link; that every key,
//! and each lookup a read finds by, is served by its index; that any
//! text is written into a statement and read back as itself; and that no
//! transaction is left open.

#[cfg(feature = "janusgraph")]
#[path = "../tests/store_cases/mod.rs"]
mod store_cases;

#[cfg(feature = "janusgraph")]
mod live {
    use std::collections::{BTreeMap, BTreeSet};
    use std::future::Future;
    use std::pin::Pin;
    use std::sync::Arc;

    use proptest::prelude::{Strategy, any};
    use proptest::test_runner::{Config, TestCaseError, TestRunner};
    use reqwest::header::ACCEPT;
    use serde::Deserialize;
    use serde_json::{Map, Value, json};
    use xynolog::read_as;
    use xynolog::types::{
        Annotation, AnnotationId, ConversationId, JanusGraphConfig, ResourceDescriptor, TurnId,
    };
    use xynolog_graph::codec::{
        encode_annotation, encode_conversation, encode_resource, encode_turn,
        intended_graph_annotation,
    };
    use xynolog_graph::schema::{nodes, schema};
    use xynolog_graph::store::{
        AddedTurn, GraphDatabase, GraphError, GraphReader, GraphTurn, Reference,
    };
    use xynolog_graph_drivers::gremlin::store::{JanusGraphDatabase, JanusGraphReader};

    use super::store_cases;

    /// How many times writes are made to race.
    const ROUNDS: usize = 50;

    /// The JanusGraphs, as this file asks them.
    struct Live {
        /// The one every check but one writes to.
        janusgraph: JanusGraphConfig,
        /// The one that holds nothing when the run starts.
        holding: JanusGraphConfig,
        http: reqwest::Client,
    }

    /// An index of the graph's, as JanusGraph's management shows it.
    #[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
    struct Index {
        name: String,
        label: Option<String>,
        keys: Vec<String>,
        unique: bool,
        composite: bool,
        consistency: String,
        statuses: Vec<String>,
    }

    /// The Groovy that answers every index of the graph's, as JSON text.
    const INDEXES: &str = "def m = graph.openManagement()
        try {
          groovy.json.JsonOutput.toJson(m.getGraphIndexes(Vertex.class).collect { i -> [
            name: i.name(), label: m.getIndexOnlyConstraint(i.name())?.name(),
            keys: i.getFieldKeys().collect { it.name() }, unique: i.isUnique(),
            composite: i.isCompositeIndex(), consistency: m.getConsistency(i).toString(),
            statuses: i.getFieldKeys().collect { k -> i.getIndexStatus(k).toString() }] })
        } finally { m.rollback() }";

    /// The Groovy that answers every property key, vertex label and edge
    /// label of the graph's schema, as JSON text.
    const SCHEMA: &str = "def m = graph.openManagement()
        try {
          groovy.json.JsonOutput.toJson([
            keys: m.getRelationTypes(PropertyKey.class).collect { it.name() },
            vertices: m.getVertexLabels().collect { it.name() },
            edges: m.getRelationTypes(EdgeLabel.class).collect { it.name() }])
        } finally { m.rollback() }";

    fn config(address: &str) -> JanusGraphConfig {
        let (host, port) = address
            .rsplit_once(':')
            .unwrap_or_else(|| panic!("{address} is no host:port"));
        serde_json::from_value(json!({
            "type": "janusgraph",
            "host": host,
            "port": port.parse::<u16>().unwrap_or_else(|_| panic!("{port} is no port")),
        }))
        .expect("a JanusGraph configuration")
    }

    impl Live {
        async fn store(&self) -> JanusGraphDatabase {
            let store = JanusGraphDatabase::new(&self.janusgraph).expect("a store");
            store.connect().await.expect("the store is connected");
            store
        }

        async fn reader(&self) -> JanusGraphReader {
            let reader = JanusGraphReader::new(&self.janusgraph).expect("a reader");
            reader.connect().await.expect("the reader is connected");
            reader
        }

        /// A Groovy script of this file's own, which answers JSON text, sent
        /// to `janusgraph`, and the JSON it answers.
        async fn ask_of(&self, janusgraph: &JanusGraphConfig, script: &str) -> Value {
            let answer = self
                .http
                .post(format!(
                    "http://{}:{}/gremlin",
                    janusgraph.host, janusgraph.port
                ))
                .header(ACCEPT, "application/vnd.gremlin-v3.0+json")
                .json(&json!({"gremlin": script, "language": "gremlin-groovy"}))
                .send()
                .await
                .expect("JanusGraph is reached");
            let status = answer.status();
            let answered: Value = answer.json().await.expect("JanusGraph answers JSON");
            assert!(status.is_success(), "{script}: {status} {answered}");
            let Some(Value::String(text)) = answered.pointer("/result/data/@value/0") else {
                panic!("{script}: answered {answered}, where it answers JSON text");
            };
            serde_json::from_str(text).unwrap_or_else(|_| panic!("{script}: {text} is no JSON"))
        }

        async fn ask(&self, script: &str) -> Value {
            self.ask_of(&self.janusgraph, script).await
        }

        /// Drop every vertex, and with them every edge. The schema stays.
        async fn wipe(&self) {
            self.ask("g.V().drop().iterate(); groovy.json.JsonOutput.toJson(g.V().count().next())")
                .await;
        }

        async fn indexes_of(&self, janusgraph: &JanusGraphConfig) -> BTreeSet<Index> {
            serde_json::from_value(self.ask_of(janusgraph, INDEXES).await).expect("indexes")
        }

        /// A vertex's properties, each as its one value, by the name it is
        /// kept under.
        async fn vertex(&self, label: &str, key: &str, held: &str) -> Map<String, Value> {
            let answered = self
                .ask(&format!(
                    "groovy.json.JsonOutput.toJson(g.V().has('{label}','{key}','{held}').valueMap().toList())"
                ))
                .await;
            let [Value::Object(vertex)] = answered.as_array().expect("a list").as_slice() else {
                panic!("{label} {held}: answered {answered}, where it is one vertex");
            };
            vertex
                .iter()
                .map(|(name, values)| {
                    let [value] = values.as_array().expect("a property's values").as_slice() else {
                        panic!("{label} {held}: {name} holds {values}, where it holds one value");
                    };
                    (name.clone(), value.clone())
                })
                .collect()
        }

        /// What a vertex's edges lead to, each by the label of its kind of
        /// node and its key, by the edges' labels.
        async fn edges(&self, label: &str, held: &str) -> BTreeMap<String, Vec<Value>> {
            serde_json::from_value(
                self.ask(&format!(
                    "groovy.json.JsonOutput.toJson(g.V().has('{label}','identifier','{held}').outE().group().by(label()).by(inV().project('label','key').by(label()).by(values('identifier','name')).fold()).next())"
                ))
                .await,
            )
            .expect("edges")
        }

        async fn counted(&self, traversal: &str) -> u64 {
            self.ask(&format!(
                "groovy.json.JsonOutput.toJson({traversal}.count().next())"
            ))
            .await
            .as_u64()
            .expect("a count")
        }

        /// The time, by the clock the server stamps its management log with.
        async fn server_time(&self) -> String {
            let time = self
                .ask("groovy.json.JsonOutput.toJson(graph.getConfiguration().getTimestampProvider().getTime().toString())")
                .await;
            time.as_str().expect("a time").to_owned()
        }

        /// Whether the server has taken in every change of its schema made
        /// before `time`.
        async fn has_taken_in_changes_before(&self, time: &str) -> bool {
            self.ask(&format!(
                "groovy.json.JsonOutput.toJson(graph.getBackend().getSystemMgmtLog().getReadProgress().isAfter(java.time.Instant.parse('{time}')))"
            ))
            .await
            .as_bool()
            .expect("a yes or no")
        }

        /// How many transactions the graph holds open.
        async fn open_transactions(&self) -> u64 {
            self.ask("groovy.json.JsonOutput.toJson(graph.getOpenTransactions().size())")
                .await
                .as_u64()
                .expect("a count")
        }
    }

    /// The name the store keeps a property of the codec's under: `id` as
    /// `identifier`, since a Gremlin server reads an `id` as its own.
    fn kept(property: &str) -> &str {
        if property == "id" {
            "identifier"
        } else {
            property
        }
    }

    /// The indexes the store makes: each kind of node kept one of its key,
    /// with locking; and annotations found by the resource they are on and
    /// turns by the conversation they are of, the lookups a read finds by a
    /// value equal to it. Every one enabled.
    fn stated() -> BTreeSet<Index> {
        let enabled = |name: String, label: &str, key: &str, unique: bool| Index {
            name,
            label: Some(label.to_owned()),
            keys: vec![kept(key).to_owned()],
            unique,
            composite: true,
            consistency: if unique { "LOCK" } else { "DEFAULT" }.to_owned(),
            statuses: vec!["ENABLED".to_owned()],
        };
        let kinds = &schema().nodes;
        let found = [
            (&kinds.annotation.label, "resourceId"),
            (&kinds.turn.label, "conversationId"),
        ];
        nodes()
            .into_iter()
            .map(|node| {
                enabled(
                    format!("{}_{}", node.label, node.key),
                    &node.label,
                    &node.key,
                    true,
                )
            })
            .chain(
                found.map(|(label, lookup)| {
                    enabled(format!("{label}_{lookup}"), label, lookup, false)
                }),
            )
            .collect()
    }

    fn resource(id: &str, name: &str) -> ResourceDescriptor {
        read_as(json!({
            "@context": "https://schema.org/",
            "@id": id,
            "name": name,
            "entityTypes": ["Place", "County"],
            "representations": [{"mediaType": "text/plain", "checksum": "sha256:test-content", "rel": "display", "storageUri": format!("file:///kb/{id}.md")}],
            "archived": false,
            "dateCreated": "2020-03-04T05:06:07.000Z",
            "wasAttributedTo": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
        }))
        .expect("a resource")
    }

    fn linking(id: &str, on: &str, to: &str, tag: &str) -> Annotation {
        read_as(json!({
            "@context": "http://www.w3.org/ns/anno.jsonld",
            "type": "Annotation",
            "id": id,
            "motivation": "linking",
            "target": {"source": on, "selector": {"type": "TextQuoteSelector", "exact": "some words"}},
            "creator": {"@type": "Person", "@id": "did:web:example.org:users:ada"},
            "created": "2020-03-04T05:06:07.000Z",
            "body": [
                {"type": "TextualBody", "value": tag, "purpose": "tagging"},
                {"type": "SpecificResource", "source": to, "purpose": "linking"},
            ],
        }))
        .expect("an annotation")
    }

    fn conversation(id: &str) -> ConversationId {
        ConversationId::new(id).expect("an id")
    }

    fn turn(id: &str) -> TurnId {
        TurnId::new(id).expect("an id")
    }

    /// A turn of a conversation, whose message is the resource.
    fn turn_of(conversation_id: &str, id: &str, after: Option<&str>, message: &str) -> AddedTurn {
        AddedTurn {
            conversation_id: conversation(conversation_id),
            turn_id: turn(id),
            turn: GraphTurn {
                prior_turn_id: after.map(turn),
                resource_id: resource(message, message).id,
            },
            created: "2020-03-04T05:06:07.000Z".to_owned(),
        }
    }

    async fn a_reader_makes_nothing_in_the_graph(live: Arc<Live>) {
        let before = live.ask(SCHEMA).await;
        let reader = live.reader().await;
        let resource_id = resource("res-none", "None").id;
        assert_eq!(reader.get_resource(&resource_id).await.expect("read"), None);
        assert_eq!(live.ask(SCHEMA).await, before);
        assert_eq!(
            before,
            json!({"keys": [], "vertices": [], "edges": []}),
            "a JanusGraph the run started holds no schema"
        );
        assert_eq!(live.counted("g.V()").await, 0);
    }

    async fn a_janusgraph_that_holds_data_without_the_stores_indexes_is_refused_naming_them(
        live: Arc<Live>,
    ) {
        live.ask_of(
            &live.holding,
            "g.addV('Resource').property('identifier','res-held').iterate(); groovy.json.JsonOutput.toJson(g.V().count().next())",
        )
        .await;
        let store = JanusGraphDatabase::new(&live.holding).expect("a store");
        let refused = store
            .connect()
            .await
            .expect_err("a JanusGraph that holds data without the store's indexes");
        let said = refused.to_string();
        for index in stated() {
            assert!(said.contains(&index.name), "{said} names no {}", index.name);
        }
        assert_eq!(live.indexes_of(&live.holding).await, BTreeSet::new());
    }

    async fn the_store_makes_its_indexes_when_it_connects_and_makes_them_once(live: Arc<Live>) {
        let before = live.server_time().await;
        live.store().await;
        assert!(
            live.has_taken_in_changes_before(&before).await,
            "the store is connected before the server has taken in the indexes it made: a transaction that closes while it does can leave another open for good"
        );
        assert_eq!(live.indexes_of(&live.janusgraph).await, stated());
        live.store().await;
        assert_eq!(
            live.indexes_of(&live.janusgraph).await,
            stated(),
            "connected again"
        );
    }

    async fn every_case_with_the_store_and_a_reader(live: Arc<Live>) {
        let store = live.store().await;
        let readers = [live.reader().await];
        store_cases::hold_every_case(&store, &readers).await;
    }

    async fn what_the_store_writes_is_the_tables_names_and_each_vertex_its_codecs_row(
        live: Arc<Live>,
    ) {
        let store = live.store().await;
        let on = resource("res-on", "On");
        store.create_resource(&on).await.expect("stored");
        let link = linking("ann-link", "res-on", "res-unstored", "Place");
        store.create_annotation(&link).await.expect("stored");
        let first = turn_of("c-1", "t-1", None, "res-on");
        store.store_turn(&first).await.expect("stored");
        let second = turn_of("c-1", "t-2", Some("t-1"), "res-on");
        store.store_turn(&second).await.expect("stored");
        store
            .give_texts(&second.conversation_id, std::slice::from_ref(&on.id))
            .await
            .expect("given");

        let graph = schema();
        let labels: BTreeSet<String> = nodes().into_iter().map(|node| node.label.clone()).collect();
        let held: BTreeSet<String> = serde_json::from_value(
            live.ask("groovy.json.JsonOutput.toJson(g.V().label().dedup().toList())")
                .await,
        )
        .expect("labels");
        assert_eq!(held, labels, "the table's labels");
        let relationships = &graph.relationships;
        let types: BTreeSet<String> = [
            &relationships.belongs_to,
            &relationships.references,
            &relationships.tagged_as,
            &relationships.part_of,
            &relationships.comes_after,
            &relationships.has_message,
            &relationships.was_given,
        ]
        .into_iter()
        .map(|relationship| relationship.r#type.clone())
        .collect();
        let held: BTreeSet<String> = serde_json::from_value(
            live.ask("groovy.json.JsonOutput.toJson(g.E().label().dedup().toList())")
                .await,
        )
        .expect("edge labels");
        assert_eq!(held, types, "the table's relationship types");

        let resource_label = &graph.nodes.resource.label;
        let annotation_label = &graph.nodes.annotation.label;
        let mut row = encode_resource(&on).expect("the codec's row");
        row.insert(
            "entityTypes".to_owned(),
            Value::from(row["entityTypes"].to_string()),
        );
        let row: Map<String, Value> = row
            .into_iter()
            .map(|(name, value)| (kept(&name).to_owned(), value))
            .collect();
        assert_eq!(
            live.vertex(resource_label, "identifier", "res-on").await,
            row,
            "a resource is its codec's row, its entity types as their JSON text"
        );
        let stored = intended_graph_annotation(&link).expect("the codec's annotation");
        let row: Map<String, Value> = encode_annotation(&stored)
            .expect("the codec's row")
            .into_iter()
            .map(|(name, text)| (kept(&name).to_owned(), Value::from(text)))
            .collect();
        assert_eq!(
            live.vertex(annotation_label, "identifier", "ann-link")
                .await,
            row,
            "an annotation is its codec's row"
        );
        assert_eq!(
            live.vertex(resource_label, "identifier", "res-unstored")
                .await,
            Map::from_iter([
                ("identifier".to_owned(), Value::from("res-unstored")),
                (graph.stub.marker.clone(), Value::Bool(true)),
            ]),
            "a link's target the graph has not been given is a stub: its key and the marker"
        );
        assert_eq!(
            live.edges(annotation_label, "ann-link").await,
            BTreeMap::from([
                (
                    relationships.belongs_to.r#type.clone(),
                    vec![json!({"label": resource_label, "key": "res-on"})]
                ),
                (
                    relationships.references.r#type.clone(),
                    vec![json!({"label": resource_label, "key": "res-unstored"})]
                ),
                (
                    relationships.tagged_as.r#type.clone(),
                    vec![json!({"label": graph.nodes.entity_type.label, "key": "Place"})]
                ),
            ]),
            "an annotation's edges, each to its kind of node"
        );

        let conversation_label = &graph.nodes.conversation.label;
        let turn_label = &graph.nodes.turn.label;
        let as_kept = |row: BTreeMap<String, String>| -> Map<String, Value> {
            row.into_iter()
                .map(|(name, text)| (kept(&name).to_owned(), Value::from(text)))
                .collect()
        };
        assert_eq!(
            live.vertex(conversation_label, "identifier", "c-1").await,
            as_kept(encode_conversation(
                &first.conversation_id,
                "2020-03-04T05:06:07.000Z"
            )),
            "a conversation is its codec's row"
        );
        assert_eq!(
            live.vertex(turn_label, "identifier", "c-1/t-2").await,
            as_kept(encode_turn(&second.conversation_id, &second.turn_id)),
            "a turn is its codec's row"
        );
        assert_eq!(
            live.edges(turn_label, "c-1/t-2").await,
            BTreeMap::from([
                (
                    relationships.part_of.r#type.clone(),
                    vec![json!({"label": conversation_label, "key": "c-1"})]
                ),
                (
                    relationships.comes_after.r#type.clone(),
                    vec![json!({"label": turn_label, "key": "c-1/t-1"})]
                ),
                (
                    relationships.has_message.r#type.clone(),
                    vec![json!({"label": resource_label, "key": "res-on"})]
                ),
            ]),
            "a turn's edges, each to its kind of node"
        );
        assert_eq!(
            live.edges(conversation_label, "c-1").await,
            BTreeMap::from([(
                relationships.was_given.r#type.clone(),
                vec![json!({"label": resource_label, "key": "res-on"})]
            )]),
            "a conversation's edges, each to a text given in it"
        );
    }

    async fn writers_at_once_leave_one_vertex_of_each_key(live: Arc<Live>) {
        let stores = [Arc::new(live.store().await), Arc::new(live.store().await)];
        stores[0]
            .create_resource(&resource("res-on", "On"))
            .await
            .expect("stored");
        let mut writes = Vec::new();
        for at in 0..8 {
            let store = Arc::clone(&stores[at % 2]);
            writes.push(tokio::spawn(async move {
                store
                    .create_resource(&resource("res-raced", "Raced"))
                    .await
                    .map(drop)
            }));
            let store = Arc::clone(&stores[at % 2]);
            writes.push(tokio::spawn(async move {
                store
                    .create_annotation(&linking(
                        &format!("ann-raced-{at}"),
                        "res-on",
                        "res-unstored",
                        "Raced",
                    ))
                    .await
                    .map(drop)
            }));
            let store = Arc::clone(&stores[at % 2]);
            writes.push(tokio::spawn(async move {
                store
                    .store_turn(&turn_of(&format!("c-{at}"), "t-1", None, "res-unstored"))
                    .await
            }));
        }
        for write in writes {
            write.await.expect("the write ran").expect("the write took");
        }
        for (traversal, one) in [
            ("g.V().has('Resource','identifier','res-raced')", 1),
            ("g.V().has('Resource','identifier','res-unstored')", 1),
            ("g.V().has('EntityType','name','Raced')", 1),
            ("g.V().hasLabel('Annotation')", 8),
            ("g.V().hasLabel('Conversation')", 8),
            ("g.V().hasLabel('Turn')", 8),
        ] {
            assert_eq!(live.counted(traversal).await, one, "{traversal}");
        }
        assert_eq!(
            live.open_transactions().await,
            0,
            "no transaction is left open"
        );
    }

    async fn a_resource_rebuilt_as_it_is_linked_to_keeps_the_link(live: Arc<Live>) {
        let store = Arc::new(live.store().await);
        let raced = resource("res-raced", "Raced");
        for _ in 0..ROUNDS {
            // A link that was there before the delete would hide that one of this round was lost.
            store.clear_database().await.expect("cleared");
            store
                .create_resource(&resource("res-on", "On"))
                .await
                .expect("stored");
            store.create_resource(&raced).await.expect("stored");
            let rebuilt = tokio::spawn({
                let (store, raced) = (Arc::clone(&store), raced.clone());
                async move {
                    store.delete_resource(&raced.id).await?;
                    store.create_resource(&raced).await.map(drop)
                }
            });
            let linked = tokio::spawn({
                let store = Arc::clone(&store);
                let link = linking("ann-raced", "res-on", "res-raced", "Place");
                async move { store.create_annotation(&link).await.map(drop) }
            });
            for write in [rebuilt, linked] {
                write.await.expect("the write ran").expect("the write took");
            }
            let links = store
                .get_resource_referenced_by(&raced.id, None)
                .await
                .expect("read");
            let [Reference::Annotation(link)] = links.as_slice() else {
                panic!("{links:?} is one link");
            };
            assert_eq!(link.id.as_str(), "ann-raced");
        }
    }

    async fn every_key_and_each_lookup_a_read_finds_by_is_served_by_its_index(live: Arc<Live>) {
        live.store().await;
        for index in stated() {
            let label = index
                .label
                .as_deref()
                .expect("an index scoped to its label");
            let [key] = index.keys.as_slice() else {
                panic!("{index:?} is of one key");
            };
            let served: Vec<String> = serde_json::from_value(
                live.ask(&format!(
                    "def walk
                     walk = {{ metrics -> metrics.collectMany {{ [it.getAnnotations()['index']] + walk(it.getNested()) }} }}
                     groovy.json.JsonOutput.toJson(walk(g.V().has('{label}','{key}','sought').count().profile().next().getMetrics()).findAll {{ it != null }}.collect {{ it.toString() }})"
                ))
                .await,
            )
            .expect("the indexes a profile names");
            assert_eq!(served, std::slice::from_ref(&index.name), "{label}.{key}");
        }
    }

    async fn any_text_is_written_into_a_statement_and_read_back_as_itself(live: Arc<Live>) {
        let store = Arc::new(live.store().await);
        let runtime = tokio::runtime::Handle::current();
        tokio::task::spawn_blocking(move || {
            let mut runner = TestRunner::new(Config {
                failure_persistence: None,
                ..Config::default()
            });
            let text = proptest::collection::vec(any::<char>(), 1..48)
                .prop_map(|characters| characters.into_iter().collect::<String>());
            runner
                .run(&text, |name| {
                    let stored = resource("res-named", &name);
                    let read = runtime.block_on(async {
                        store.create_resource(&stored).await.expect("stored");
                        store.get_resource(&stored.id).await.expect("read")
                    });
                    if read.as_ref().map(|read| read.name.as_str()) == Some(name.as_str()) {
                        Ok(())
                    } else {
                        Err(TestCaseError::fail(format!(
                            "{name:?} was read back as {read:?}"
                        )))
                    }
                })
                .unwrap_or_else(|failed| panic!("{failed}"));
        })
        .await
        .expect("the property held");
    }

    async fn no_transaction_is_left_open(live: Arc<Live>) {
        let store = live.store().await;
        store
            .create_resource(&resource("res-on", "On"))
            .await
            .expect("stored");
        let stored = store
            .create_annotation(&linking("ann-fixed", "res-on", "res-to", "Place"))
            .await
            .expect("stored");
        let moved: Map<String, Value> =
            serde_json::from_value(json!({"target": {"source": "res-other"}})).expect("an update");
        let refused = store
            .update_annotation(&stored.id, &moved)
            .await
            .expect_err("an annotation is not moved");
        assert!(matches!(refused, GraphError::Codec(_)), "{refused:?}");
        let absent = store
            .create_annotation(&linking("ann-nowhere", "res-nowhere", "res-to", "Place"))
            .await
            .expect_err("an annotation on no resource");
        assert!(
            matches!(absent, GraphError::ResourceAbsent(_)),
            "{absent:?}"
        );
        let nobody = store
            .update_annotation(
                &AnnotationId::new("ann-nobody").expect("an id"),
                &Map::new(),
            )
            .await
            .expect_err("no such annotation");
        assert!(
            matches!(nobody, GraphError::AnnotationAbsent(_)),
            "{nobody:?}"
        );
        store
            .list_resources(&xynolog_graph::store::ResourceQuery {
                entity_types: Vec::new(),
                search: None,
                archived: None,
                offset: 0,
                limit: 10,
            })
            .await
            .expect("listed");
        assert_eq!(live.open_transactions().await, 0);
        assert_eq!(
            store.get_annotation(&stored.id).await.expect("read"),
            Some(stored)
        );
    }

    type Check = fn(Arc<Live>) -> Pin<Box<dyn Future<Output = ()> + Send>>;

    pub(super) async fn run() -> bool {
        // reqwest's TLS, which the neo4j feature links, takes the process's
        // provider, which a binary installs.
        let _ = rustls::crypto::ring::default_provider().install_default();
        let arguments: Vec<String> = std::env::args().skip(1).collect();
        let [janusgraph, holding] = arguments.as_slice() else {
            eprintln!(
                "usage: janusgraph_live <host:port> <host:port>: the JanusGraph the checks write to, and one that holds nothing"
            );
            return false;
        };
        let live = Arc::new(Live {
            janusgraph: config(janusgraph),
            holding: config(holding),
            http: reqwest::Client::builder()
                .no_proxy()
                .build()
                .expect("a client"),
        });
        // In this order: the first two ask of a JanusGraph no store has
        // connected to, and the third is the first store's.
        let checks: [(&str, Check); 10] = [
            ("a reader makes nothing in the graph", |live| {
                Box::pin(a_reader_makes_nothing_in_the_graph(live))
            }),
            (
                "a JanusGraph that holds data without the store's indexes is refused, naming them",
                |live| {
                    Box::pin(
                        a_janusgraph_that_holds_data_without_the_stores_indexes_is_refused_naming_them(
                            live,
                        ),
                    )
                },
            ),
            (
                "the store makes its indexes when it connects, and makes them once",
                |live| {
                    Box::pin(the_store_makes_its_indexes_when_it_connects_and_makes_them_once(live))
                },
            ),
            (
                "every case of the store table, with the store and a reader",
                |live| Box::pin(every_case_with_the_store_and_a_reader(live)),
            ),
            (
                "what the store writes is the table's names, and each vertex its codec's row",
                |live| {
                    Box::pin(
                        what_the_store_writes_is_the_tables_names_and_each_vertex_its_codecs_row(
                            live,
                        ),
                    )
                },
            ),
            ("writers at once leave one vertex of each key", |live| {
                Box::pin(writers_at_once_leave_one_vertex_of_each_key(live))
            }),
            (
                "a resource rebuilt as it is linked to keeps the link",
                |live| Box::pin(a_resource_rebuilt_as_it_is_linked_to_keeps_the_link(live)),
            ),
            (
                "every key, and each lookup a read finds by, is served by its index",
                |live| {
                    Box::pin(every_key_and_each_lookup_a_read_finds_by_is_served_by_its_index(live))
                },
            ),
            (
                "any text is written into a statement and read back as itself",
                |live| Box::pin(any_text_is_written_into_a_statement_and_read_back_as_itself(live)),
            ),
            ("no transaction is left open", |live| {
                Box::pin(no_transaction_is_left_open(live))
            }),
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

#[cfg(feature = "janusgraph")]
#[tokio::main(flavor = "current_thread")]
async fn main() -> std::process::ExitCode {
    if live::run().await {
        std::process::ExitCode::SUCCESS
    } else {
        std::process::ExitCode::FAILURE
    }
}

#[cfg(not(feature = "janusgraph"))]
fn main() -> std::process::ExitCode {
    eprintln!("the live leg asks a JanusGraph: build it with the `janusgraph` feature");
    std::process::ExitCode::FAILURE
}
