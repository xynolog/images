//! What a statement's parameters and its answer hold.

use std::collections::BTreeMap;

/// A value of PackStream, or a structure of Bolt's that this client reads.
///
/// A [`Node`] or a [`Relationship`] is only ever answered: one in a
/// statement's parameters is refused before anything is sent.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Boolean(bool),
    Integer(i64),
    Float(f64),
    Bytes(Vec<u8>),
    String(String),
    List(Vec<Value>),
    /// A dictionary's keys are strings. Where an answer names a key twice,
    /// the last value named is kept, as PackStream states.
    Dictionary(BTreeMap<String, Value>),
    Node(Node),
    Relationship(Relationship),
}

/// A node, as Bolt 5 answers one.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    pub id: i64,
    pub labels: Vec<String>,
    pub properties: BTreeMap<String, Value>,
    pub element_id: String,
}

/// A relationship and the nodes it joins, as Bolt 5 answers one.
#[derive(Clone, Debug, PartialEq)]
pub struct Relationship {
    pub id: i64,
    pub start_node_id: i64,
    pub end_node_id: i64,
    pub r#type: String,
    pub properties: BTreeMap<String, Value>,
    pub element_id: String,
    pub start_node_element_id: String,
    pub end_node_element_id: String,
}
