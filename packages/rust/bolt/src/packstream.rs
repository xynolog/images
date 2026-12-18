//! PackStream 1.0, the encoding of every value Bolt 5 carries. Each value is
//! led by a marker byte, and every number after one is big-endian. A value
//! is written in its smallest form; any form is read.

use std::collections::BTreeMap;

use crate::error::BoltError;
use crate::value::{
    Date, DateTime, DateTimeZoneId, Duration, LocalDateTime, LocalTime, Node, Path, Point2D,
    Point3D, Relationship, Step, Time, Value,
};

const NULL: u8 = 0xC0;
const FLOAT: u8 = 0xC1;
const FALSE: u8 = 0xC2;
const TRUE: u8 = 0xC3;
const INT_8: u8 = 0xC8;
const INT_16: u8 = 0xC9;
const INT_32: u8 = 0xCA;
const INT_64: u8 = 0xCB;
const BYTES_8: u8 = 0xCC;
const BYTES_16: u8 = 0xCD;
const BYTES_32: u8 = 0xCE;
const STRING_8: u8 = 0xD0;
const STRING_16: u8 = 0xD1;
const STRING_32: u8 = 0xD2;
const LIST_8: u8 = 0xD4;
const LIST_16: u8 = 0xD5;
const LIST_32: u8 = 0xD6;
const MAP_8: u8 = 0xD8;
const MAP_16: u8 = 0xD9;
const MAP_32: u8 = 0xDA;
const TINY_STRUCT: u8 = 0xB0;

/// The signatures of the structures read as values, Bolt 5's. Bolt 4's
/// DateTime (`F`, 0x46) and DateTimeZoneId (`f`, 0x66) are not among them:
/// Bolt 5 never sends them, and they are refused by their signature.
const NODE: u8 = 0x4E;
const RELATIONSHIP: u8 = 0x52;
const DATE: u8 = 0x44;
const TIME: u8 = 0x54;
const LOCAL_TIME: u8 = 0x74;
const DATE_TIME: u8 = 0x49;
const DATE_TIME_ZONE_ID: u8 = 0x69;
const LOCAL_DATE_TIME: u8 = 0x64;
const DURATION: u8 = 0x45;
const POINT_2D: u8 = 0x58;
const POINT_3D: u8 = 0x59;
const PATH: u8 = 0x50;
/// Read only as one of a path's relationships, the one place Bolt uses it.
const UNBOUND_RELATIONSHIP: u8 = 0x72;

/// How the size of bytes, a string, a list or a dictionary is written: in a
/// tiny form's low nibble up to 15 (bytes have none), then after the marker
/// of an 8-, 16- or 32-bit size, up to the most PackStream allows.
struct Sized {
    what: &'static str,
    tiny: Option<u8>,
    markers: [u8; 3],
    most: u32,
}

const BYTES: Sized = Sized {
    what: "bytes",
    tiny: None,
    markers: [BYTES_8, BYTES_16, BYTES_32],
    most: 2_147_483_647,
};
const STRING: Sized = Sized {
    what: "a string",
    tiny: Some(0x80),
    markers: [STRING_8, STRING_16, STRING_32],
    most: u32::MAX,
};
const LIST: Sized = Sized {
    what: "a list",
    tiny: Some(0x90),
    markers: [LIST_8, LIST_16, LIST_32],
    most: u32::MAX,
};
const DICTIONARY: Sized = Sized {
    what: "a dictionary",
    tiny: Some(0xA0),
    markers: [MAP_8, MAP_16, MAP_32],
    most: u32::MAX,
};

pub(crate) fn pack(value: &Value, out: &mut Vec<u8>) -> Result<(), BoltError> {
    match value {
        Value::Null => out.push(NULL),
        Value::Boolean(false) => out.push(FALSE),
        Value::Boolean(true) => out.push(TRUE),
        Value::Integer(integer) => pack_integer(*integer, out),
        Value::Float(float) => pack_float(*float, out),
        Value::Bytes(bytes) => {
            pack_size(bytes.len(), &BYTES, out)?;
            out.extend_from_slice(bytes);
        }
        Value::String(string) => pack_string(string, out)?,
        Value::List(items) => {
            pack_size(items.len(), &LIST, out)?;
            for item in items {
                pack(item, out)?;
            }
        }
        Value::Dictionary(entries) => pack_dictionary(entries, out)?,
        Value::Node(_) => {
            return Err(BoltError::Unsendable(
                "a node, which only Neo4j answers,".to_owned(),
            ));
        }
        Value::Relationship(_) => {
            return Err(BoltError::Unsendable(
                "a relationship, which only Neo4j answers,".to_owned(),
            ));
        }
        Value::Path(_) => {
            return Err(BoltError::Unsendable(
                "a path, which only Neo4j answers,".to_owned(),
            ));
        }
        Value::Date(date) => {
            pack_structure(DATE, 1, out);
            pack_integer(date.days, out);
        }
        Value::Time(time) => {
            pack_structure(TIME, 2, out);
            pack_integer(time.nanoseconds, out);
            pack_integer(time.tz_offset_seconds, out);
        }
        Value::LocalTime(time) => {
            pack_structure(LOCAL_TIME, 1, out);
            pack_integer(time.nanoseconds, out);
        }
        Value::DateTime(date_time) => {
            pack_structure(DATE_TIME, 3, out);
            pack_integer(date_time.seconds, out);
            pack_integer(date_time.nanoseconds, out);
            pack_integer(date_time.tz_offset_seconds, out);
        }
        Value::DateTimeZoneId(date_time) => {
            pack_structure(DATE_TIME_ZONE_ID, 3, out);
            pack_integer(date_time.seconds, out);
            pack_integer(date_time.nanoseconds, out);
            pack_string(&date_time.tz_id, out)?;
        }
        Value::LocalDateTime(date_time) => {
            pack_structure(LOCAL_DATE_TIME, 2, out);
            pack_integer(date_time.seconds, out);
            pack_integer(date_time.nanoseconds, out);
        }
        Value::Duration(duration) => {
            pack_structure(DURATION, 4, out);
            pack_integer(duration.months, out);
            pack_integer(duration.days, out);
            pack_integer(duration.seconds, out);
            pack_integer(duration.nanoseconds, out);
        }
        Value::Point2D(point) => {
            pack_structure(POINT_2D, 3, out);
            pack_integer(point.srid, out);
            pack_float(point.x, out);
            pack_float(point.y, out);
        }
        Value::Point3D(point) => {
            pack_structure(POINT_3D, 4, out);
            pack_integer(point.srid, out);
            pack_float(point.x, out);
            pack_float(point.y, out);
            pack_float(point.z, out);
        }
    }
    Ok(())
}

pub(crate) fn pack_string(string: &str, out: &mut Vec<u8>) -> Result<(), BoltError> {
    pack_size(string.len(), &STRING, out)?;
    out.extend_from_slice(string.as_bytes());
    Ok(())
}

pub(crate) fn pack_dictionary(
    entries: &BTreeMap<String, Value>,
    out: &mut Vec<u8>,
) -> Result<(), BoltError> {
    pack_size(entries.len(), &DICTIONARY, out)?;
    for (key, value) in entries {
        pack_string(key, out)?;
        pack(value, out)?;
    }
    Ok(())
}

/// A structure's marker, its count of fields in the low nibble, then its
/// signature. Its fields follow.
pub(crate) fn pack_structure(signature: u8, fields: u8, out: &mut Vec<u8>) {
    debug_assert!(fields < 16, "a structure has at most 15 fields");
    out.push(TINY_STRUCT | fields);
    out.push(signature);
}

fn pack_float(float: f64, out: &mut Vec<u8>) {
    out.push(FLOAT);
    out.extend_from_slice(&float.to_be_bytes());
}

/// -16 to 127 is the marker itself; then the smallest of 8, 16, 32 and 64 bits.
fn pack_integer(integer: i64, out: &mut Vec<u8>) {
    if let Ok(small) = i8::try_from(integer) {
        if small < -16 {
            out.push(INT_8);
        }
        out.extend_from_slice(&small.to_be_bytes());
    } else if let Ok(integer) = i16::try_from(integer) {
        out.push(INT_16);
        out.extend_from_slice(&integer.to_be_bytes());
    } else if let Ok(integer) = i32::try_from(integer) {
        out.push(INT_32);
        out.extend_from_slice(&integer.to_be_bytes());
    } else {
        out.push(INT_64);
        out.extend_from_slice(&integer.to_be_bytes());
    }
}

fn pack_size(size: usize, sized: &Sized, out: &mut Vec<u8>) -> Result<(), BoltError> {
    let [marker_8, marker_16, marker_32] = sized.markers;
    if let Some(tiny) = sized.tiny
        && let Ok(small) = u8::try_from(size)
        && small < 16
    {
        out.push(tiny | small);
    } else if let Ok(size) = u8::try_from(size) {
        out.push(marker_8);
        out.push(size);
    } else if let Ok(size) = u16::try_from(size) {
        out.push(marker_16);
        out.extend_from_slice(&size.to_be_bytes());
    } else if let Ok(size) = u32::try_from(size)
        && size <= sized.most
    {
        out.push(marker_32);
        out.extend_from_slice(&size.to_be_bytes());
    } else {
        return Err(BoltError::Unsendable(format!(
            "{} of {size}, more than PackStream's {},",
            sized.what, sized.most
        )));
    }
    Ok(())
}

/// Reads values from the bytes of one message.
pub(crate) struct Unpacker<'a> {
    bytes: &'a [u8],
}

impl<'a> Unpacker<'a> {
    pub(crate) fn new(bytes: &'a [u8]) -> Unpacker<'a> {
        Unpacker { bytes }
    }

    pub(crate) fn finished(&self) -> bool {
        self.bytes.is_empty()
    }

    fn take(&mut self, count: usize) -> Result<&'a [u8], BoltError> {
        if count > self.bytes.len() {
            return Err(BoltError::Protocol(format!(
                "a value of {count} bytes where {} remain in its message",
                self.bytes.len()
            )));
        }
        let (taken, rest) = self.bytes.split_at(count);
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], BoltError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn byte(&mut self) -> Result<u8, BoltError> {
        let [byte] = self.array()?;
        Ok(byte)
    }

    fn size_8(&mut self) -> Result<usize, BoltError> {
        Ok(usize::from(self.byte()?))
    }

    fn size_16(&mut self) -> Result<usize, BoltError> {
        Ok(usize::from(u16::from_be_bytes(self.array()?)))
    }

    fn size_32(&mut self) -> Result<usize, BoltError> {
        let size = u32::from_be_bytes(self.array()?);
        usize::try_from(size).map_err(|_| {
            BoltError::Protocol(format!("a size of {size}, more than this machine holds"))
        })
    }

    /// A structure's count of fields and its signature.
    pub(crate) fn structure(&mut self) -> Result<(u8, u8), BoltError> {
        let marker = self.byte()?;
        if marker & 0xF0 != TINY_STRUCT {
            return Err(BoltError::Protocol(format!(
                "the marker 0x{marker:02X} where a structure is due"
            )));
        }
        Ok((marker & 0x0F, self.byte()?))
    }

    pub(crate) fn value(&mut self) -> Result<Value, BoltError> {
        let marker = self.byte()?;
        match marker {
            0x00..=0x7F => Ok(Value::Integer(i64::from(marker))),
            0xF0..=0xFF => Ok(Value::Integer(i64::from(i8::from_be_bytes([marker])))),
            0x80..=0x8F => self.string(usize::from(marker & 0x0F)),
            0x90..=0x9F | LIST_8 | LIST_16 | LIST_32 => {
                let size = self.list_size(marker)?;
                self.list(size)
            }
            0xA0..=0xAF => self.dictionary(usize::from(marker & 0x0F)),
            0xB0..=0xBF => {
                let signature = self.byte()?;
                self.structure_value(marker & 0x0F, signature)
            }
            NULL => Ok(Value::Null),
            FLOAT => Ok(Value::Float(f64::from_be_bytes(self.array()?))),
            FALSE => Ok(Value::Boolean(false)),
            TRUE => Ok(Value::Boolean(true)),
            INT_8 => Ok(Value::Integer(i64::from(i8::from_be_bytes(self.array()?)))),
            INT_16 => Ok(Value::Integer(i64::from(i16::from_be_bytes(self.array()?)))),
            INT_32 => Ok(Value::Integer(i64::from(i32::from_be_bytes(self.array()?)))),
            INT_64 => Ok(Value::Integer(i64::from_be_bytes(self.array()?))),
            BYTES_8 => {
                let size = self.size_8()?;
                Ok(Value::Bytes(self.take(size)?.to_vec()))
            }
            BYTES_16 => {
                let size = self.size_16()?;
                Ok(Value::Bytes(self.take(size)?.to_vec()))
            }
            BYTES_32 => {
                let size = self.size_32()?;
                Ok(Value::Bytes(self.take(size)?.to_vec()))
            }
            STRING_8 => {
                let size = self.size_8()?;
                self.string(size)
            }
            STRING_16 => {
                let size = self.size_16()?;
                self.string(size)
            }
            STRING_32 => {
                let size = self.size_32()?;
                self.string(size)
            }
            MAP_8 => {
                let size = self.size_8()?;
                self.dictionary(size)
            }
            MAP_16 => {
                let size = self.size_16()?;
                self.dictionary(size)
            }
            MAP_32 => {
                let size = self.size_32()?;
                self.dictionary(size)
            }
            reserved => Err(BoltError::Protocol(format!(
                "the marker 0x{reserved:02X}, which PackStream reserves"
            ))),
        }
    }

    fn string(&mut self, size: usize) -> Result<Value, BoltError> {
        let bytes = self.take(size)?;
        let string = std::str::from_utf8(bytes)
            .map_err(|error| BoltError::Protocol(format!("a string that is not UTF-8: {error}")))?;
        Ok(Value::String(string.to_owned()))
    }

    /// The size of the list `marker` leads.
    fn list_size(&mut self, marker: u8) -> Result<usize, BoltError> {
        match marker {
            0x90..=0x9F => Ok(usize::from(marker & 0x0F)),
            LIST_8 => self.size_8(),
            LIST_16 => self.size_16(),
            LIST_32 => self.size_32(),
            other => Err(BoltError::Protocol(format!(
                "the marker 0x{other:02X} where a list is due"
            ))),
        }
    }

    fn list(&mut self, size: usize) -> Result<Value, BoltError> {
        // Every item is a byte at least, so no more than the bytes left are made room for.
        let mut items = Vec::with_capacity(size.min(self.bytes.len()));
        for _ in 0..size {
            items.push(self.value()?);
        }
        Ok(Value::List(items))
    }

    fn dictionary(&mut self, size: usize) -> Result<Value, BoltError> {
        let mut entries = BTreeMap::new();
        for _ in 0..size {
            let key = match self.value()? {
                Value::String(key) => key,
                other => {
                    return Err(BoltError::Protocol(format!(
                        "a dictionary key that is not a string: {other:?}"
                    )));
                }
            };
            entries.insert(key, self.value()?);
        }
        Ok(Value::Dictionary(entries))
    }

    /// A structure's fields, in the order its signature states them.
    fn structure_value(&mut self, fields: u8, signature: u8) -> Result<Value, BoltError> {
        let stated = |count: u8| {
            if fields == count {
                Ok(())
            } else {
                Err(BoltError::Protocol(format!(
                    "a structure of signature 0x{signature:02X} with {fields} fields, where Bolt 5 states {count}"
                )))
            }
        };
        match signature {
            NODE => {
                stated(4)?;
                Ok(Value::Node(Node {
                    id: self.integer()?,
                    labels: self.strings()?,
                    properties: self.entries()?,
                    element_id: self.text()?,
                }))
            }
            RELATIONSHIP => {
                stated(8)?;
                Ok(Value::Relationship(Relationship {
                    id: self.integer()?,
                    start_node_id: self.integer()?,
                    end_node_id: self.integer()?,
                    r#type: self.text()?,
                    properties: self.entries()?,
                    element_id: self.text()?,
                    start_node_element_id: self.text()?,
                    end_node_element_id: self.text()?,
                }))
            }
            PATH => {
                stated(3)?;
                Ok(Value::Path(self.path()?))
            }
            DATE => {
                stated(1)?;
                Ok(Value::Date(Date {
                    days: self.integer()?,
                }))
            }
            TIME => {
                stated(2)?;
                Ok(Value::Time(Time {
                    nanoseconds: self.integer()?,
                    tz_offset_seconds: self.integer()?,
                }))
            }
            LOCAL_TIME => {
                stated(1)?;
                Ok(Value::LocalTime(LocalTime {
                    nanoseconds: self.integer()?,
                }))
            }
            DATE_TIME => {
                stated(3)?;
                Ok(Value::DateTime(DateTime {
                    seconds: self.integer()?,
                    nanoseconds: self.integer()?,
                    tz_offset_seconds: self.integer()?,
                }))
            }
            DATE_TIME_ZONE_ID => {
                stated(3)?;
                Ok(Value::DateTimeZoneId(DateTimeZoneId {
                    seconds: self.integer()?,
                    nanoseconds: self.integer()?,
                    tz_id: self.text()?,
                }))
            }
            LOCAL_DATE_TIME => {
                stated(2)?;
                Ok(Value::LocalDateTime(LocalDateTime {
                    seconds: self.integer()?,
                    nanoseconds: self.integer()?,
                }))
            }
            DURATION => {
                stated(4)?;
                Ok(Value::Duration(Duration {
                    months: self.integer()?,
                    days: self.integer()?,
                    seconds: self.integer()?,
                    nanoseconds: self.integer()?,
                }))
            }
            POINT_2D => {
                stated(3)?;
                Ok(Value::Point2D(Point2D {
                    srid: self.integer()?,
                    x: self.float()?,
                    y: self.float()?,
                }))
            }
            POINT_3D => {
                stated(4)?;
                Ok(Value::Point3D(Point3D {
                    srid: self.integer()?,
                    x: self.float()?,
                    y: self.float()?,
                    z: self.float()?,
                }))
            }
            signature => Err(BoltError::UnsupportedStructure(signature)),
        }
    }

    /// Path, `B3 50`: its nodes, its relationships unbound from their nodes,
    /// and the indices that walk them.
    fn path(&mut self) -> Result<Path, BoltError> {
        let nodes = self
            .items()?
            .into_iter()
            .map(|item| match item {
                Value::Node(node) => Ok(node),
                other => Err(unexpected("a path's node", &other)),
            })
            .collect::<Result<Vec<Node>, BoltError>>()?;
        let relationships = self.unbound_relationships()?;
        let indices = self
            .items()?
            .into_iter()
            .map(|item| match item {
                Value::Integer(index) => Ok(index),
                other => Err(unexpected("a path's index", &other)),
            })
            .collect::<Result<Vec<i64>, BoltError>>()?;
        walk(&nodes, &relationships, &indices)
    }

    /// A path's relationships, each an UnboundRelationship, `B4 72`: id,
    /// type, properties, element_id (Bolt 5's).
    fn unbound_relationships(&mut self) -> Result<Vec<Unbound>, BoltError> {
        let marker = self.byte()?;
        let size = self.list_size(marker)?;
        // Every relationship is a byte at least, as in `list`.
        let mut relationships = Vec::with_capacity(size.min(self.bytes.len()));
        for _ in 0..size {
            match self.structure()? {
                (4, UNBOUND_RELATIONSHIP) => relationships.push(Unbound {
                    id: self.integer()?,
                    r#type: self.text()?,
                    properties: self.entries()?,
                    element_id: self.text()?,
                }),
                (fields, signature) => {
                    return Err(BoltError::Protocol(format!(
                        "a path's relationship of signature 0x{signature:02X} with {fields} fields, where Bolt 5 states an UnboundRelationship of 4"
                    )));
                }
            }
        }
        Ok(relationships)
    }

    fn integer(&mut self) -> Result<i64, BoltError> {
        match self.value()? {
            Value::Integer(integer) => Ok(integer),
            other => Err(unexpected("an integer", &other)),
        }
    }

    fn float(&mut self) -> Result<f64, BoltError> {
        match self.value()? {
            Value::Float(float) => Ok(float),
            other => Err(unexpected("a float", &other)),
        }
    }

    fn text(&mut self) -> Result<String, BoltError> {
        match self.value()? {
            Value::String(string) => Ok(string),
            other => Err(unexpected("a string", &other)),
        }
    }

    fn strings(&mut self) -> Result<Vec<String>, BoltError> {
        match self.value()? {
            Value::List(items) => items
                .into_iter()
                .map(|item| match item {
                    Value::String(string) => Ok(string),
                    other => Err(unexpected("a string", &other)),
                })
                .collect(),
            other => Err(unexpected("a list of strings", &other)),
        }
    }

    pub(crate) fn entries(&mut self) -> Result<BTreeMap<String, Value>, BoltError> {
        match self.value()? {
            Value::Dictionary(entries) => Ok(entries),
            other => Err(unexpected("a dictionary", &other)),
        }
    }

    pub(crate) fn items(&mut self) -> Result<Vec<Value>, BoltError> {
        match self.value()? {
            Value::List(items) => Ok(items),
            other => Err(unexpected("a list", &other)),
        }
    }
}

/// A path's relationship, its nodes left for the path's indices to give.
struct Unbound {
    id: i64,
    r#type: String,
    properties: BTreeMap<String, Value>,
    element_id: String,
}

/// The path `indices` walk through `nodes` and `relationships`. It starts at
/// the first node; then each pair of indices is a relationship, counted
/// from 1 and negative when walked against its direction, and the node it
/// reaches, counted from 0. Indices that walk the lists otherwise are
/// refused: an odd number of them, one past either list or a relationship
/// index of 0, a relationship that joins its nodes otherwise when walked
/// again, or a node or a relationship listed and never walked.
fn walk(nodes: &[Node], relationships: &[Unbound], indices: &[i64]) -> Result<Path, BoltError> {
    let malformed = |what: String| BoltError::Protocol(format!("a path {what}"));
    let Some(first) = nodes.first() else {
        return Err(malformed("of no node".to_owned()));
    };
    let (pairs, []) = indices.as_chunks::<2>() else {
        return Err(malformed(format!(
            "of {} indices, where each relationship walked has its node",
            indices.len()
        )));
    };
    let mut reached = vec![false; nodes.len()];
    reached[0] = true;
    // Each relationship walked: the indices of its start and end nodes.
    let mut joins: Vec<Option<(usize, usize)>> = vec![None; relationships.len()];
    let mut at = 0;
    let mut steps = Vec::with_capacity(pairs.len());
    for &[walked, to] in pairs {
        let Some(relationship) = usize::try_from(walked.unsigned_abs())
            .ok()
            .and_then(|walked| walked.checked_sub(1))
            .filter(|walked| *walked < relationships.len())
        else {
            return Err(malformed(format!(
                "walking relationship {walked}, where it lists {}, counted from 1",
                relationships.len()
            )));
        };
        let Some(to) = usize::try_from(to).ok().filter(|to| *to < nodes.len()) else {
            return Err(malformed(format!(
                "reaching node {to}, where it lists {}, counted from 0",
                nodes.len()
            )));
        };
        let joined = if walked > 0 { (at, to) } else { (to, at) };
        match joins[relationship] {
            None => joins[relationship] = Some(joined),
            Some(before) if before == joined => {}
            Some(_) => {
                return Err(malformed(format!(
                    "walking relationship {walked} between other nodes, or the other way, than before"
                )));
            }
        }
        let unbound = &relationships[relationship];
        let (start, end) = (&nodes[joined.0], &nodes[joined.1]);
        steps.push(Step {
            relationship: Relationship {
                id: unbound.id,
                start_node_id: start.id,
                end_node_id: end.id,
                r#type: unbound.r#type.clone(),
                properties: unbound.properties.clone(),
                element_id: unbound.element_id.clone(),
                start_node_element_id: start.element_id.clone(),
                end_node_element_id: end.element_id.clone(),
            },
            node: nodes[to].clone(),
        });
        reached[to] = true;
        at = to;
    }
    if reached.contains(&false) || joins.contains(&None) {
        return Err(malformed(
            "listing a node or a relationship it never walks".to_owned(),
        ));
    }
    Ok(Path {
        start: first.clone(),
        steps,
    })
}

fn unexpected(wanted: &str, found: &Value) -> BoltError {
    BoltError::Protocol(format!("{wanted} where {found:?} was answered"))
}

#[cfg(test)]
mod tests;
