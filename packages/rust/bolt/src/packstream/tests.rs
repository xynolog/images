//! PackStream against the byte strings of Neo4j's documentation, and every
//! value and size class round trip.

use std::collections::BTreeMap;

use proptest::collection::{btree_map, vec};
use proptest::prelude::*;
use proptest::test_runner::Config;

use super::{Unpacker, pack};
use crate::error::BoltError;
use crate::value::{
    Date, DateTime, DateTimeZoneId, Duration, LocalDateTime, LocalTime, Node, Path, Point2D,
    Point3D, Relationship, Step, Time, Value,
};

fn hex(text: &str) -> Vec<u8> {
    text.split_whitespace()
        .map(|byte| u8::from_str_radix(byte, 16).expect("a byte in hex"))
        .collect()
}

fn packed(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    pack(value, &mut out).expect("a value PackStream states");
    out
}

fn unpacked(bytes: &[u8]) -> Result<Value, BoltError> {
    let mut unpacker = Unpacker::new(bytes);
    let value = unpacker.value()?;
    assert!(unpacker.finished(), "bytes left after {value:?}");
    Ok(value)
}

fn string(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn dictionary<const N: usize>(entries: [(&str, Value); N]) -> Value {
    Value::Dictionary(
        entries
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}

/// The value is written as `bytes`, and read back: the documentation's
/// bytes, or bytes written here from the markers it states.
fn documented(value: Value, bytes: &str) {
    let bytes = hex(bytes);
    assert_eq!(packed(&value), bytes, "{value:?}");
    assert_eq!(unpacked(&bytes).expect("a documented value"), value);
}

// The examples of Neo4j's documentation, "PackStream".

#[test]
fn integers_as_documented() {
    documented(Value::Integer(42), "2A");
    for wider in [
        "C8 2A",
        "C9 00 2A",
        "CA 00 00 00 2A",
        "CB 00 00 00 00 00 00 00 2A",
    ] {
        assert_eq!(
            unpacked(&hex(wider)).expect(wider),
            Value::Integer(42),
            "{wider}"
        );
    }
    documented(Value::Integer(i64::MIN), "CB 80 00 00 00 00 00 00 00");
    documented(Value::Integer(i64::MAX), "CB 7F FF FF FF FF FF FF FF");
}

#[test]
fn a_float_as_documented() {
    documented(Value::Float(1.23), "C1 3F F3 AE 14 7A E1 47 AE");
}

#[test]
fn bytes_as_documented() {
    documented(Value::Bytes(vec![]), "CC 00");
    documented(Value::Bytes(vec![1, 2, 3]), "CC 03 01 02 03");
}

#[test]
fn strings_as_documented() {
    documented(string(""), "80");
    documented(string("A"), "81 41");
    documented(
        string("ABCDEFGHIJKLMNOPQRSTUVWXYZ"),
        "D0 1A 41 42 43 44 45 46 47 48 49 4A 4B 4C 4D 4E 4F 50 51 52 53 54 55 56 57 58 59 5A",
    );
    documented(
        string("Größenmaßstäbe"),
        "D0 12 47 72 C3 B6 C3 9F 65 6E 6D 61 C3 9F 73 74 C3 A4 62 65",
    );
}

#[test]
fn lists_as_documented() {
    documented(Value::List(vec![]), "90");
    documented(
        Value::List(vec![
            Value::Integer(1),
            Value::Integer(2),
            Value::Integer(3),
        ]),
        "93 01 02 03",
    );
    documented(
        Value::List(vec![Value::Integer(1), Value::Float(2.0), string("three")]),
        "93 01 C1 40 00 00 00 00 00 00 00 85 74 68 72 65 65",
    );
    documented(
        Value::List((1..=40).map(Value::Integer).collect()),
        "D4 28 01 02 03 04 05 06 07 08 09 0A 0B 0C 0D 0E 0F 10 11 12 13 14 15 16 17 18 19 1A 1B 1C 1D 1E 1F 20 21 22 23 24 25 26 27 28",
    );
}

#[test]
fn dictionaries_as_documented() {
    documented(dictionary([]), "A0");
    documented(
        dictionary([("one", string("eins"))]),
        "A1 83 6F 6E 65 84 65 69 6E 73",
    );
    let alphabet = Value::Dictionary(
        (b'A'..=b'Z')
            .zip(1..)
            .map(|(letter, at)| (char::from(letter).to_string(), Value::Integer(at)))
            .collect(),
    );
    documented(
        alphabet,
        "D8 1A 81 41 01 81 42 02 81 43 03 81 44 04 81 45 05 81 46 06 81 47 07 81 48 08 81 49 09 81 4A 0A 81 4B 0B 81 4C 0C 81 4D 0D 81 4E 0E 81 4F 0F 81 50 10 81 51 11 81 52 12 81 53 13 81 54 14 81 55 15 81 56 16 81 57 17 81 58 18 81 59 19 81 5A 1A",
    );
}

/// The documentation's rule, `[("key_1", 1), ("key_2", 2), ("key_1", 3)]`
/// read as `{"key_1": 3, "key_2": 2}`, in bytes written here from its markers.
#[test]
fn a_key_named_twice_keeps_the_last_value() {
    let bytes = hex("A3 85 6B 65 79 5F 31 01 85 6B 65 79 5F 32 02 85 6B 65 79 5F 31 03");
    assert_eq!(
        unpacked(&bytes).expect("a dictionary"),
        dictionary([("key_1", Value::Integer(3)), ("key_2", Value::Integer(2))])
    );
}

/// Null, the booleans and the edges of the tiny integers, by the markers the
/// documentation lists.
#[test]
fn the_single_byte_markers() {
    documented(Value::Null, "C0");
    documented(Value::Boolean(false), "C2");
    documented(Value::Boolean(true), "C3");
    documented(Value::Integer(-16), "F0");
    documented(Value::Integer(-1), "FF");
    documented(Value::Integer(0), "00");
    documented(Value::Integer(127), "7F");
}

// Every integer in its smallest form, and any form read.

/// The documentation's table of which representation an integer takes.
fn smallest_form(integer: i64) -> u8 {
    match integer {
        -16..=127 => integer.to_be_bytes()[7],
        -128..=-17 => 0xC8,
        -32_768..=-129 | 128..=32_767 => 0xC9,
        -2_147_483_648..=-32_769 | 32_768..=2_147_483_647 => 0xCA,
        _ => 0xCB,
    }
}

const INTEGER_EDGES: [i64; 20] = [
    i64::MIN,
    -2_147_483_649,
    -2_147_483_648,
    -32_769,
    -32_768,
    -129,
    -128,
    -17,
    -16,
    -1,
    0,
    127,
    128,
    32_767,
    32_768,
    2_147_483_647,
    2_147_483_648,
    i64::MAX - 1,
    i64::MAX,
    i64::MIN + 1,
];

#[test]
fn integers_at_every_edge_take_their_smallest_form() {
    for integer in INTEGER_EDGES {
        let bytes = packed(&Value::Integer(integer));
        assert_eq!(bytes[0], smallest_form(integer), "{integer}");
        assert_eq!(
            unpacked(&bytes).expect("an integer"),
            Value::Integer(integer)
        );
    }
}

/// An integer written in a wider form than its smallest.
fn widened(integer: i64) -> Vec<Vec<u8>> {
    let mut forms = Vec::new();
    if let Ok(small) = i8::try_from(integer) {
        forms.push([&[0xC8][..], &small.to_be_bytes()].concat());
    }
    if let Ok(small) = i16::try_from(integer) {
        forms.push([&[0xC9][..], &small.to_be_bytes()].concat());
    }
    if let Ok(small) = i32::try_from(integer) {
        forms.push([&[0xCA][..], &small.to_be_bytes()].concat());
    }
    forms.push([&[0xCB][..], &integer.to_be_bytes()].concat());
    forms
}

// Every size at the edges of its forms: tiny, 8, 16 and 32 bits.

const SIZE_EDGES: [usize; 9] = [0, 1, 15, 16, 255, 256, 65_535, 65_536, 65_537];

/// The marker a size takes, among a tiny form's (if any) and the 8-, 16- and 32-bit markers.
fn size_marker(size: usize, tiny: Option<u8>, markers: [u8; 3]) -> u8 {
    match (size, tiny) {
        (0..=15, Some(tiny)) => tiny | u8::try_from(size).expect("a tiny size"),
        (0..=255, _) => markers[0],
        (256..=65_535, _) => markers[1],
        _ => markers[2],
    }
}

fn text_of(size: usize) -> String {
    (0..size)
        .map(|at| char::from(b'a' + u8::try_from(at % 26).expect("a letter")))
        .collect()
}

fn sized_string(size: usize) -> Value {
    Value::String(text_of(size))
}

fn sized_bytes(size: usize) -> Value {
    Value::Bytes(
        (0..size)
            .map(|at| u8::try_from(at % 256).expect("a byte"))
            .collect(),
    )
}

fn sized_list(size: usize) -> Value {
    Value::List(
        (0..size)
            .map(|at| Value::Integer(i64::try_from(at).expect("a small index")))
            .collect(),
    )
}

fn sized_dictionary(size: usize) -> Value {
    Value::Dictionary(
        (0..size)
            .map(|at| (format!("k{at}"), Value::Boolean(at % 2 == 0)))
            .collect(),
    )
}

fn holds_its_size(value: &Value, size: usize, tiny: Option<u8>, markers: [u8; 3]) {
    let bytes = packed(value);
    assert_eq!(bytes[0], size_marker(size, tiny, markers), "size {size}");
    assert_eq!(
        &unpacked(&bytes).expect("a sized value"),
        value,
        "size {size}"
    );
}

#[test]
fn every_size_edge_takes_its_form() {
    for size in SIZE_EDGES {
        holds_its_size(&sized_string(size), size, Some(0x80), [0xD0, 0xD1, 0xD2]);
        holds_its_size(&sized_bytes(size), size, None, [0xCC, 0xCD, 0xCE]);
        holds_its_size(&sized_list(size), size, Some(0x90), [0xD4, 0xD5, 0xD6]);
        holds_its_size(
            &sized_dictionary(size),
            size,
            Some(0xA0),
            [0xD8, 0xD9, 0xDA],
        );
    }
}

#[test]
fn a_string_is_sized_by_its_utf8_bytes() {
    // 15 two-byte characters: 30 bytes, so the 8-bit form, not the tiny one.
    let value = string(&"ß".repeat(15));
    let bytes = packed(&value);
    assert_eq!(bytes[..2], [0xD0, 30]);
    assert_eq!(unpacked(&bytes).expect("a string"), value);
}

// Every value round trips.

fn not_nan() -> impl Strategy<Value = f64> {
    any::<f64>().prop_filter("NaN is not equal to itself", |float| !float.is_nan())
}

/// Every temporal and spatial value, its fields any their types hold: none
/// is checked, so none is refused.
fn temporal_and_spatial() -> impl Strategy<Value = Value> {
    prop_oneof![
        any::<i64>().prop_map(|days| Value::Date(Date { days })),
        (any::<i64>(), any::<i64>()).prop_map(|(nanoseconds, tz_offset_seconds)| {
            Value::Time(Time {
                nanoseconds,
                tz_offset_seconds,
            })
        }),
        any::<i64>().prop_map(|nanoseconds| Value::LocalTime(LocalTime { nanoseconds })),
        (any::<i64>(), any::<i64>(), any::<i64>()).prop_map(
            |(seconds, nanoseconds, tz_offset_seconds)| {
                Value::DateTime(DateTime {
                    seconds,
                    nanoseconds,
                    tz_offset_seconds,
                })
            }
        ),
        (any::<i64>(), any::<i64>(), any::<String>()).prop_map(|(seconds, nanoseconds, tz_id)| {
            Value::DateTimeZoneId(DateTimeZoneId {
                seconds,
                nanoseconds,
                tz_id,
            })
        }),
        (any::<i64>(), any::<i64>()).prop_map(|(seconds, nanoseconds)| {
            Value::LocalDateTime(LocalDateTime {
                seconds,
                nanoseconds,
            })
        }),
        (any::<i64>(), any::<i64>(), any::<i64>(), any::<i64>()).prop_map(
            |(months, days, seconds, nanoseconds)| {
                Value::Duration(Duration {
                    months,
                    days,
                    seconds,
                    nanoseconds,
                })
            }
        ),
        (any::<i64>(), not_nan(), not_nan()).prop_map(|(srid, x, y)| Value::Point2D(Point2D {
            srid,
            x,
            y
        })),
        (any::<i64>(), not_nan(), not_nan(), not_nan())
            .prop_map(|(srid, x, y, z)| Value::Point3D(Point3D { srid, x, y, z })),
    ]
}

/// Every value a statement's parameters can hold, within lists and
/// dictionaries.
fn sendable() -> impl Strategy<Value = Value> {
    let leaf = prop_oneof![
        Just(Value::Null),
        any::<bool>().prop_map(Value::Boolean),
        any::<i64>().prop_map(Value::Integer),
        not_nan().prop_map(Value::Float),
        vec(any::<u8>(), 0..300).prop_map(Value::Bytes),
        any::<String>().prop_map(Value::String),
        temporal_and_spatial(),
    ];
    leaf.prop_recursive(4, 128, 20, |inner| {
        prop_oneof![
            vec(inner.clone(), 0..20).prop_map(Value::List),
            btree_map(any::<String>(), inner, 0..20).prop_map(Value::Dictionary),
        ]
    })
}

/// A size in one of the forms, picked at random within it.
fn size() -> impl Strategy<Value = usize> {
    prop_oneof![
        0..=15_usize,
        16..=255_usize,
        256..=65_535_usize,
        65_536..=70_000_usize
    ]
}

proptest! {
    #![proptest_config(Config { cases: 256, failure_persistence: None, ..Config::default() })]

    #[test]
    fn every_sendable_value_round_trips(value in sendable()) {
        prop_assert_eq!(unpacked(&packed(&value)).expect("a packed value"), value);
    }

    #[test]
    fn every_temporal_and_spatial_value_round_trips(value in temporal_and_spatial()) {
        prop_assert_eq!(unpacked(&packed(&value)).expect("a packed value"), value);
    }

    #[test]
    fn every_integer_takes_its_smallest_form_and_reads_from_any(integer in any::<i64>()) {
        let bytes = packed(&Value::Integer(integer));
        prop_assert_eq!(bytes[0], smallest_form(integer));
        prop_assert_eq!(unpacked(&bytes).expect("an integer"), Value::Integer(integer));
        for form in widened(integer) {
            prop_assert_eq!(unpacked(&form).expect("a wider form"), Value::Integer(integer));
        }
    }

    #[test]
    fn every_float_keeps_its_bits(bits in any::<u64>()) {
        let bytes = packed(&Value::Float(f64::from_bits(bits)));
        prop_assert_eq!(bytes.len(), 9);
        match unpacked(&bytes).expect("a float") {
            Value::Float(float) => prop_assert_eq!(float.to_bits(), bits),
            other => prop_assert!(false, "{:?}", other),
        }
    }
}

proptest! {
    #![proptest_config(Config { cases: 32, failure_persistence: None, ..Config::default() })]

    #[test]
    fn every_size_takes_its_form(size in size()) {
        holds_its_size(&sized_string(size), size, Some(0x80), [0xD0, 0xD1, 0xD2]);
        holds_its_size(&sized_bytes(size), size, None, [0xCC, 0xCD, 0xCE]);
        holds_its_size(&sized_list(size), size, Some(0x90), [0xD4, 0xD5, 0xD6]);
        holds_its_size(&sized_dictionary(size), size, Some(0xA0), [0xD8, 0xD9, 0xDA]);
    }
}

// The structures read, and what is refused.

fn structure(signature: u8, fields: &[Value]) -> Vec<u8> {
    let mut bytes = vec![
        0xB0 | u8::try_from(fields.len()).expect("a few fields"),
        signature,
    ];
    for field in fields {
        bytes.extend(packed(field));
    }
    bytes
}

fn properties() -> BTreeMap<String, Value> {
    BTreeMap::from([("name".to_owned(), string("Ada"))])
}

/// Node, `B4 4E`: id, labels, properties, element_id (Bolt 5's).
#[test]
fn a_node_is_read() {
    let bytes = structure(
        0x4E,
        &[
            Value::Integer(7),
            Value::List(vec![string("Resource")]),
            Value::Dictionary(properties()),
            string("4:db:7"),
        ],
    );
    assert_eq!(
        unpacked(&bytes).expect("a node"),
        Value::Node(Node {
            id: 7,
            labels: vec!["Resource".to_owned()],
            properties: properties(),
            element_id: "4:db:7".to_owned(),
        })
    );
}

/// Relationship, `B8 52`: id, startNodeId, endNodeId, type, properties,
/// element_id, start_node_element_id, end_node_element_id (Bolt 5's).
#[test]
fn a_relationship_is_read() {
    let bytes = structure(
        0x52,
        &[
            Value::Integer(9),
            Value::Integer(7),
            Value::Integer(8),
            string("REFERENCES"),
            Value::Dictionary(properties()),
            string("5:db:9"),
            string("4:db:7"),
            string("4:db:8"),
        ],
    );
    assert_eq!(
        unpacked(&bytes).expect("a relationship"),
        Value::Relationship(Relationship {
            id: 9,
            start_node_id: 7,
            end_node_id: 8,
            r#type: "REFERENCES".to_owned(),
            properties: properties(),
            element_id: "5:db:9".to_owned(),
            start_node_element_id: "4:db:7".to_owned(),
            end_node_element_id: "4:db:8".to_owned(),
        })
    );
}

// Paths, from bytes built here: Neo4j's documentation shows a path's
// structure but no bytes of one.

fn node(id: i64) -> Node {
    Node {
        id,
        labels: vec!["Resource".to_owned()],
        properties: BTreeMap::from([("n".to_owned(), Value::Integer(id))]),
        element_id: format!("4:db:{id}"),
    }
}

/// The relationship `id`, from `start` to `end`.
fn relationship(id: i64, start: &Node, end: &Node) -> Relationship {
    Relationship {
        id,
        start_node_id: start.id,
        end_node_id: end.id,
        r#type: "REFERENCES".to_owned(),
        properties: BTreeMap::from([("n".to_owned(), Value::Integer(id))]),
        element_id: format!("5:db:{id}"),
        start_node_element_id: start.element_id.clone(),
        end_node_element_id: end.element_id.clone(),
    }
}

fn node_bytes(node: &Node) -> Vec<u8> {
    structure(
        0x4E,
        &[
            Value::Integer(node.id),
            Value::List(node.labels.iter().map(|label| string(label)).collect()),
            Value::Dictionary(node.properties.clone()),
            string(&node.element_id),
        ],
    )
}

/// UnboundRelationship, `B4 72`: id, type, properties, element_id (Bolt
/// 5's). Its nodes are left out, for the path's indices to give.
fn unbound_bytes(relationship: &Relationship) -> Vec<u8> {
    structure(
        0x72,
        &[
            Value::Integer(relationship.id),
            string(&relationship.r#type),
            Value::Dictionary(relationship.properties.clone()),
            string(&relationship.element_id),
        ],
    )
}

/// A list of a few items, each in bytes already.
fn listed(items: Vec<Vec<u8>>) -> Vec<u8> {
    let size = u8::try_from(items.len())
        .ok()
        .filter(|size| *size < 16)
        .expect("a few items");
    [vec![0x90 | size], items.concat()].concat()
}

fn indices(indices: &[i64]) -> Vec<u8> {
    packed(&Value::List(
        indices.iter().copied().map(Value::Integer).collect(),
    ))
}

/// A path's structure, `B_ 50`, of these fields, each in bytes already.
fn path_of(fields: &[&[u8]]) -> Vec<u8> {
    let count = u8::try_from(fields.len()).expect("a few fields");
    [&[0xB0 | count, 0x50][..], &fields.concat()].concat()
}

/// Path, `B3 50`: nodes, relationships unbound, indices.
fn path_bytes(nodes: &[Node], relationships: &[Relationship], walk: &[i64]) -> Vec<u8> {
    path_of(&[
        &listed(nodes.iter().map(node_bytes).collect()),
        &listed(relationships.iter().map(unbound_bytes).collect()),
        &indices(walk),
    ])
}

/// `named`'s bytes, refused as not what Bolt states.
fn refused(named: &str, bytes: &[u8]) {
    let read = unpacked(bytes);
    assert!(
        matches!(read, Err(BoltError::Protocol(_))),
        "{named}: {read:?}"
    );
}

fn step(relationship: &Relationship, node: &Node) -> Step {
    Step {
        relationship: relationship.clone(),
        node: node.clone(),
    }
}

/// `a -[10]-> b <-[11]- c` is `[1, 1, -2, 2]`: each relationship's index
/// from 1, negative when walked against its direction, then the index from 0
/// of the node it reaches. The first node is where the path starts.
#[test]
fn a_path_is_read_in_the_order_it_walks() {
    let [a, b, c] = [node(1), node(2), node(3)];
    let ab = relationship(10, &a, &b);
    let cb = relationship(11, &c, &b);
    let bytes = path_bytes(
        &[a.clone(), b.clone(), c.clone()],
        &[ab.clone(), cb.clone()],
        &[1, 1, -2, 2],
    );
    assert_eq!(
        unpacked(&bytes).expect("a path"),
        Value::Path(Path {
            start: a,
            steps: vec![step(&ab, &b), step(&cb, &c)],
        })
    );
}

#[test]
fn a_path_of_no_relationship_is_its_start() {
    let a = node(1);
    assert_eq!(
        unpacked(&path_bytes(std::slice::from_ref(&a), &[], &[])).expect("a path"),
        Value::Path(Path {
            start: a,
            steps: vec![],
        })
    );
}

/// The documentation's nodes and relationships, `(42)-[1000]->(69)`, back
/// along 1000 to 42, then `<-[1001]-(1)`: 42 is reached twice and 1000
/// walked twice, the second time against its direction.
#[test]
fn a_path_reaches_a_node_and_walks_a_relationship_twice() {
    let [n42, n69, n1] = [node(42), node(69), node(1)];
    let r1000 = relationship(1000, &n42, &n69);
    let r1001 = relationship(1001, &n1, &n42);
    let bytes = path_bytes(
        &[n42.clone(), n69.clone(), n1.clone()],
        &[r1000.clone(), r1001.clone()],
        &[1, 1, -1, 0, -2, 2],
    );
    assert_eq!(
        unpacked(&bytes).expect("a path"),
        Value::Path(Path {
            start: n42.clone(),
            steps: vec![step(&r1000, &n69), step(&r1000, &n42), step(&r1001, &n1),],
        })
    );
}

/// Indices that walk the path's lists otherwise than Bolt states are
/// refused, never read as some path they might have meant.
#[test]
fn a_path_its_indices_do_not_walk_is_refused() {
    let [a, b, c] = [node(1), node(2), node(3)];
    let ab = relationship(10, &a, &b);
    let bc = relationship(11, &b, &c);
    let two = [a.clone(), b.clone()];
    let three = [a.clone(), b.clone(), c.clone()];
    let one = std::slice::from_ref(&ab);
    refused("no node", &path_bytes(&[], &[], &[]));
    refused("[1]: odd in number", &path_bytes(&two, one, &[1]));
    refused(
        "[1, 1, -1]: odd in number",
        &path_bytes(&two, one, &[1, 1, -1]),
    );
    refused("[0, 1]: relationship 0", &path_bytes(&two, one, &[0, 1]));
    refused(
        "[2, 1]: past the relationships",
        &path_bytes(&two, one, &[2, 1]),
    );
    refused(
        "[-2, 1]: past the relationships",
        &path_bytes(&two, one, &[-2, 1]),
    );
    refused("the least integer", &path_bytes(&two, one, &[i64::MIN, 1]));
    refused("[1, 2]: past the nodes", &path_bytes(&two, one, &[1, 2]));
    refused("[1, -1]: a negative node", &path_bytes(&two, one, &[1, -1]));
    // The documentation's own indices, `[1, 1, 1, 0, -2, 2]`, do this: 1000
    // from 42 to 69, then from 69 to 42, both times in its direction.
    refused(
        "[1, 1, 1, 0]: a relationship walked in its direction both ways",
        &path_bytes(&two, one, &[1, 1, 1, 0]),
    );
    refused(
        "[1, 1]: a node never reached",
        &path_bytes(&three, one, &[1, 1]),
    );
    refused(
        "[1, 1]: a relationship never walked",
        &path_bytes(&two, &[ab.clone(), bc], &[1, 1]),
    );
    refused(
        "[]: a node and a relationship listed",
        &path_bytes(&two, one, &[]),
    );
}

/// A path's fields are a list of nodes, a list of unbound relationships and a
/// list of integers, or it is refused.
#[test]
fn a_path_of_other_fields_is_refused() {
    let [a, b] = [node(1), node(2)];
    let ab = relationship(10, &a, &b);
    let nodes = listed(vec![node_bytes(&a), node_bytes(&b)]);
    let relationships = listed(vec![unbound_bytes(&ab)]);
    let walk = indices(&[1, 1]);
    let bound = structure(
        0x52,
        &[
            Value::Integer(ab.id),
            Value::Integer(a.id),
            Value::Integer(b.id),
            string(&ab.r#type),
            Value::Dictionary(ab.properties.clone()),
            string(&ab.element_id),
            string(&a.element_id),
            string(&b.element_id),
        ],
    );
    let not_a_node = listed(vec![node_bytes(&a), packed(&Value::Integer(2))]);
    refused(
        "a node that is an integer",
        &path_of(&[&not_a_node, &relationships, &walk]),
    );
    let no_list = packed(&Value::Integer(1));
    refused(
        "nodes that are no list",
        &path_of(&[&no_list, &relationships, &walk]),
    );
    let bound = listed(vec![bound]);
    refused(
        "a relationship bound to its nodes",
        &path_of(&[&nodes, &bound, &walk]),
    );
    let not_a_structure = listed(vec![packed(&string("r"))]);
    refused(
        "a relationship that is a string",
        &path_of(&[&nodes, &not_a_structure, &walk]),
    );
    refused(
        "relationships that are no list",
        &path_of(&[&nodes, &no_list, &walk]),
    );
    let not_an_integer = packed(&Value::List(vec![Value::Integer(1), string("1")]));
    refused(
        "an index that is a string",
        &path_of(&[&nodes, &relationships, &not_an_integer]),
    );
}

/// Path has 3 fields and UnboundRelationship 4 in Bolt 5; Bolt 4's
/// UnboundRelationship had no element_id.
#[test]
fn a_path_or_its_relationship_of_other_field_counts_is_refused() {
    let [a, b] = [node(1), node(2)];
    let ab = relationship(10, &a, &b);
    let nodes = listed(vec![node_bytes(&a), node_bytes(&b)]);
    let relationships = listed(vec![unbound_bytes(&ab)]);
    let walk = indices(&[1, 1]);
    let bolt_4s = listed(vec![structure(
        0x72,
        &[
            Value::Integer(ab.id),
            string(&ab.r#type),
            Value::Dictionary(ab.properties.clone()),
        ],
    )]);
    refused("a path of 2 fields", &path_of(&[&nodes, &relationships]));
    refused(
        "a path of 4 fields",
        &path_of(&[&nodes, &relationships, &walk, &indices(&[])]),
    );
    refused(
        "an unbound relationship of Bolt 4's 3 fields",
        &path_of(&[&nodes, &bolt_4s, &walk]),
    );
}

#[test]
fn a_structure_not_read_is_refused_by_its_signature() {
    // UnboundRelationship (`r`) outside a path.
    let within = Value::List(vec![Value::Integer(1)]);
    let mut bytes = vec![0x92];
    bytes.extend(packed(&within));
    bytes.extend(structure(
        0x72,
        &[
            Value::Integer(1),
            string("R"),
            dictionary([]),
            string("5:db:1"),
        ],
    ));
    let refused = unpacked(&bytes);
    assert!(
        matches!(refused, Err(BoltError::UnsupportedStructure(0x72))),
        "{refused:?}"
    );
}

// The temporal and spatial structures, each as the documentation's structure
// semantics state its signature and fields. The documentation gives no bytes
// for them: these are written here from PackStream's markers.

/// Date, `B1 44`: days. 1969-07-20, 165 days before the epoch.
#[test]
fn a_date_as_stated() {
    documented(Value::Date(Date { days: -165 }), "B1 44 C9 FF 5B");
}

/// Time, `B2 54`: nanoseconds, tz_offset_seconds. 12:34:56.123456789-03:30.
#[test]
fn a_time_as_stated() {
    documented(
        Value::Time(Time {
            nanoseconds: 45_296_123_456_789,
            tz_offset_seconds: -12_600,
        }),
        "B2 54 CB 00 00 29 32 53 59 2D 15 C9 CE C8",
    );
}

/// LocalTime, `B1 74`: nanoseconds. 23:59:59.999999999.
#[test]
fn a_local_time_as_stated() {
    documented(
        Value::LocalTime(LocalTime {
            nanoseconds: 86_399_999_999_999,
        }),
        "B1 74 CB 00 00 4E 94 91 4E FF FF",
    );
}

/// DateTime, `B3 49`: seconds, nanoseconds, tz_offset_seconds. The
/// documentation's example: 1970-01-01T02:15:00.000000042+01:00 is
/// `{seconds: 4500, nanoseconds: 42, tz_offset_seconds: 3600}`.
#[test]
fn a_date_time_as_stated() {
    documented(
        Value::DateTime(DateTime {
            seconds: 4500,
            nanoseconds: 42,
            tz_offset_seconds: 3600,
        }),
        "B3 49 C9 11 94 2A C9 0E 10",
    );
}

/// DateTimeZoneId, `B3 69`: seconds, nanoseconds, tz_id. The documentation's
/// example: 1970-01-01T02:15:00.000000042+01:00[Europe/Paris] is
/// `{seconds: 4500, nanoseconds: 42, tz_id: "Europe/Paris"}`.
#[test]
fn a_date_time_zone_id_as_stated() {
    documented(
        Value::DateTimeZoneId(DateTimeZoneId {
            seconds: 4500,
            nanoseconds: 42,
            tz_id: "Europe/Paris".to_owned(),
        }),
        "B3 69 C9 11 94 2A 8C 45 75 72 6F 70 65 2F 50 61 72 69 73",
    );
}

/// LocalDateTime, `B2 64`: seconds, nanoseconds. 1969-12-31T23:59:59.999999999.
#[test]
fn a_local_date_time_as_stated() {
    documented(
        Value::LocalDateTime(LocalDateTime {
            seconds: -1,
            nanoseconds: 999_999_999,
        }),
        "B2 64 FF CA 3B 9A C9 FF",
    );
}

/// Duration, `B4 45`: months, days, seconds, nanoseconds. Less 14 months,
/// then 3 days, then less 4 hours and 5 seconds, then 7 nanoseconds.
#[test]
fn a_duration_as_stated() {
    documented(
        Value::Duration(Duration {
            months: -14,
            days: 3,
            seconds: -14_405,
            nanoseconds: 7,
        }),
        "B4 45 F2 03 C9 C7 BB 07",
    );
}

/// Point2D, `B3 58`: srid, x, y. A Cartesian point.
#[test]
fn a_point_2d_as_stated() {
    documented(
        Value::Point2D(Point2D {
            srid: 7203,
            x: 1.5,
            y: -2.25,
        }),
        "B3 58 C9 1C 23 C1 3F F8 00 00 00 00 00 00 C1 C0 02 00 00 00 00 00 00",
    );
}

/// Point3D, `B4 59`: srid, x, y, z. A point of WGS 84 with a height.
#[test]
fn a_point_3d_as_stated() {
    documented(
        Value::Point3D(Point3D {
            srid: 4979,
            x: 2.2945,
            y: 48.8584,
            z: 330.0,
        }),
        "B4 59 C9 13 73 C1 40 02 5B 22 D0 E5 60 42 C1 40 48 6D E0 0D 1B 71 76 C1 40 74 A0 00 00 00 00 00",
    );
}

/// Each with a field too few and one too many: a structure Bolt 5 states
/// with another count of fields is not what Bolt states.
#[test]
fn a_temporal_or_spatial_structure_of_another_count_is_refused() {
    for (signature, count) in [
        (0x44, 1),
        (0x54, 2),
        (0x74, 1),
        (0x49, 3),
        (0x69, 3),
        (0x64, 2),
        (0x45, 4),
        (0x58, 3),
        (0x59, 4),
    ] {
        for fields in [count - 1, count + 1] {
            let bytes = structure(signature, &vec![Value::Integer(1); fields]);
            assert!(
                matches!(unpacked(&bytes), Err(BoltError::Protocol(_))),
                "0x{signature:02X} of {fields} fields"
            );
        }
    }
}

/// A field of a type its structure does not state: a date of a float, a time
/// zone named by a number, a coordinate that is an integer.
#[test]
fn a_field_of_another_type_is_refused() {
    for bytes in [
        structure(0x44, &[Value::Float(1.0)]),
        structure(
            0x69,
            &[
                Value::Integer(4500),
                Value::Integer(42),
                Value::Integer(3600),
            ],
        ),
        structure(
            0x58,
            &[Value::Integer(7203), Value::Integer(1), Value::Float(2.0)],
        ),
    ] {
        assert!(
            matches!(unpacked(&bytes), Err(BoltError::Protocol(_))),
            "{bytes:02X?}"
        );
    }
}

/// Bolt 4's DateTime (`F`) and DateTimeZoneId (`f`), whose seconds add the
/// offset: Bolt 5 never sends them, so they are refused by their signature,
/// not read as Bolt 5's `I` and `i`.
#[test]
fn bolt_4s_date_times_are_refused_by_their_signature() {
    for (signature, zone) in [(0x46, Value::Integer(3600)), (0x66, string("Europe/Paris"))] {
        let bytes = structure(signature, &[Value::Integer(8100), Value::Integer(42), zone]);
        assert!(
            matches!(unpacked(&bytes), Err(BoltError::UnsupportedStructure(read)) if read == signature),
            "0x{signature:02X}"
        );
    }
}

#[test]
fn a_node_of_bolt_4s_shape_is_refused() {
    let bytes = structure(
        0x4E,
        &[Value::Integer(7), Value::List(vec![]), dictionary([])],
    );
    assert!(matches!(unpacked(&bytes), Err(BoltError::Protocol(_))));
}

#[test]
fn what_only_neo4j_answers_is_never_sent() {
    let [a, b] = [node(1), node(2)];
    let ab = relationship(10, &a, &b);
    for answered in [
        Value::Node(a.clone()),
        Value::Relationship(ab.clone()),
        Value::Path(Path {
            start: a,
            steps: vec![Step {
                relationship: ab,
                node: b,
            }],
        }),
    ] {
        let mut out = Vec::new();
        assert!(
            matches!(
                pack(&Value::List(vec![answered.clone()]), &mut out),
                Err(BoltError::Unsendable(_))
            ),
            "{answered:?}"
        );
    }
}

#[test]
fn what_is_not_packstream_is_refused() {
    for bytes in [
        // Reserved markers.
        "C4",
        "C7",
        "CF",
        "D3",
        "DB",
        "E0 55 0E 84 00 E2 9B 41 D4 A7 16 44 66 55 44 00 00",
        // Shorter than their sizes.
        "CB 00 00",
        "D0 05 41",
        "93 01 02",
        // A key that is not a string.
        "A1 01 02",
        // A string that is not UTF-8.
        "82 C3 28",
    ] {
        assert!(
            matches!(unpacked(&hex(bytes)), Err(BoltError::Protocol(_))),
            "{bytes}"
        );
    }
}
