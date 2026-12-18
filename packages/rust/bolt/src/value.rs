//! What a statement's parameters and its answer hold.

use std::collections::BTreeMap;

/// A value of PackStream, or a structure of Bolt's that this client reads.
///
/// A [`Node`], a [`Relationship`] or a [`Path`] is only ever answered: one in
/// a statement's parameters is refused before anything is sent. A temporal
/// or spatial value is answered and sent alike.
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
    Path(Path),
    Date(Date),
    Time(Time),
    LocalTime(LocalTime),
    DateTime(DateTime),
    DateTimeZoneId(DateTimeZoneId),
    LocalDateTime(LocalDateTime),
    Duration(Duration),
    Point2D(Point2D),
    Point3D(Point3D),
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

/// A path, in the order it walks: the node it starts at, then each
/// relationship it walks and the node it reaches by that. A path of no
/// relationship is its start alone.
#[derive(Clone, Debug, PartialEq)]
pub struct Path {
    pub start: Node,
    pub steps: Vec<Step>,
}

/// A relationship a path walks, and the node the path reaches by it. The
/// relationship keeps its own direction: one walked against it starts at
/// [`Step::node`] and ends at the node the path left.
#[derive(Clone, Debug, PartialEq)]
pub struct Step {
    pub relationship: Relationship,
    pub node: Node,
}

// The temporal and spatial values of Bolt 5, each a structure's fields as
// they are carried: no calendar, time zone or reference system of this
// client's is applied to them, and none is checked.

/// A date, `D`: `days` since the Unix epoch, 1970-01-01 (0), before it
/// negative.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Date {
    pub days: i64,
}

/// A time of day at an offset from UTC, `T`: `nanoseconds` since midnight
/// at that offset (not in UTC), and `tz_offset_seconds` east of UTC.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Time {
    pub nanoseconds: i64,
    pub tz_offset_seconds: i64,
}

/// A time of day with no offset or time zone, `t`: `nanoseconds` since
/// midnight.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalTime {
    pub nanoseconds: i64,
}

/// An instant and the offset from UTC it is told at, `I`: `seconds` since
/// the Unix epoch in UTC, `nanoseconds` within that second (0 to
/// 999,999,999), and `tz_offset_seconds` east of UTC. Bolt 5's, which no
/// longer adds the offset to `seconds` as Bolt 4's `F` did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DateTime {
    pub seconds: i64,
    pub nanoseconds: i64,
    pub tz_offset_seconds: i64,
}

/// An instant and the time zone it is told in, `i`: `seconds` since the
/// Unix epoch in UTC, `nanoseconds` within that second (0 to 999,999,999),
/// and `tz_id`, the zone's name in the time zone database
/// (`Europe/Paris`). Bolt 5's, which no longer adds the zone's offset to
/// `seconds` as Bolt 4's `f` did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DateTimeZoneId {
    pub seconds: i64,
    pub nanoseconds: i64,
    pub tz_id: String,
}

/// A date and time with no offset or time zone, `d`: `seconds` since the
/// Unix epoch, as if it were told in UTC, and `nanoseconds` within that
/// second.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct LocalDateTime {
    pub seconds: i64,
    pub nanoseconds: i64,
}

/// The time between two instants, `E`, which may be negative: `months`,
/// `days`, `seconds` and `nanoseconds`, each counted apart (a month is not
/// some number of days, nor a day some number of seconds). Neo4j answers
/// one with `nanoseconds` within a second, 0 to 999,999,999, so that a part
/// of a second below zero borrows from `seconds`: less one nanosecond is
/// `seconds` -1 and `nanoseconds` 999,999,999.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Duration {
    pub months: i64,
    pub days: i64,
    pub seconds: i64,
    pub nanoseconds: i64,
}

/// A point of two coordinates, `X`, in the coordinate reference system
/// `srid` names: in Neo4j, 7203 (Cartesian) or 4326 (WGS 84, where `x` is
/// the longitude and `y` the latitude).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point2D {
    pub srid: i64,
    pub x: f64,
    pub y: f64,
}

/// A point of three coordinates, `Y`, in the coordinate reference system
/// `srid` names: in Neo4j, 9157 (Cartesian) or 4979 (WGS 84, where `x` is
/// the longitude, `y` the latitude and `z` the height).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point3D {
    pub srid: i64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
}
