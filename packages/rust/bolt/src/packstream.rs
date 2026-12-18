//! PackStream 1.0, the encoding of every value Bolt 5 carries.

use crate::error::BoltError;
use crate::value::Value;

pub(crate) fn pack(_value: &Value, _out: &mut Vec<u8>) -> Result<(), BoltError> {
    todo!("PackStream written")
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

    pub(crate) fn value(&mut self) -> Result<Value, BoltError> {
        todo!("PackStream read")
    }
}

#[cfg(test)]
mod tests;
