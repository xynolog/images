//! The messages of Bolt 5 a store sends, and the answers it reads: each a
//! PackStream structure, its signature naming the message.

use std::collections::BTreeMap;

use crate::bookmark::Bookmark;
use crate::error::{BoltError, Failure};
use crate::packstream::{Unpacker, pack_dictionary, pack_string, pack_structure};
use crate::server::Server;
use crate::value::Value;
use crate::version::Version;

const HELLO: u8 = 0x01;
const GOODBYE: u8 = 0x02;
const RESET: u8 = 0x0F;
const RUN: u8 = 0x10;
const BEGIN: u8 = 0x11;
const COMMIT: u8 = 0x12;
const ROLLBACK: u8 = 0x13;
const PULL: u8 = 0x3F;
const LOGON: u8 = 0x6A;

const SUCCESS: u8 = 0x70;
const RECORD: u8 = 0x71;
const IGNORED: u8 = 0x7E;
const FAILURE: u8 = 0x7F;

/// How the client names itself, as `Name/Version`.
const AGENT: &str = concat!("xynolog-bolt/", env!("CARGO_PKG_VERSION"));

fn text(text: &str) -> Value {
    Value::String(text.to_owned())
}

fn dictionary<const N: usize>(entries: [(&str, Value); N]) -> BTreeMap<String, Value> {
    entries
        .into_iter()
        .map(|(key, value)| (key.to_owned(), value))
        .collect()
}

fn with_dictionary(signature: u8, entries: &BTreeMap<String, Value>) -> Result<Vec<u8>, BoltError> {
    let mut out = Vec::new();
    pack_structure(signature, 1, &mut out);
    pack_dictionary(entries, &mut out)?;
    Ok(out)
}

fn bare(signature: u8) -> Vec<u8> {
    let mut out = Vec::new();
    pack_structure(signature, 0, &mut out);
    out
}

/// HELLO: the client's name; from 5.3 its `bolt_agent`; in 5.0, which has no
/// LOGON, the credentials too. No `routing`: the connection is direct.
pub(crate) fn hello(version: Version, server: &Server) -> Result<Vec<u8>, BoltError> {
    let mut extra = dictionary([("user_agent", text(AGENT))]);
    if version.states_bolt_agent() {
        extra.insert(
            "bolt_agent".to_owned(),
            Value::Dictionary(dictionary([("product", text(AGENT))])),
        );
    }
    if !version.logs_on() {
        extra.append(&mut credentials(server));
    }
    with_dictionary(HELLO, &extra)
}

/// LOGON, with the `basic` scheme.
pub(crate) fn logon(server: &Server) -> Result<Vec<u8>, BoltError> {
    with_dictionary(LOGON, &credentials(server))
}

fn credentials(server: &Server) -> BTreeMap<String, Value> {
    dictionary([
        ("scheme", text("basic")),
        ("principal", text(&server.user)),
        ("credentials", text(&server.password)),
    ])
}

/// What starts a transaction: the database it runs in, and the bookmarks
/// it waits for. BEGIN carries it, and so does a RUN on its own, whose
/// transaction the server begins and commits.
pub(crate) struct Start<'a> {
    pub(crate) database: &'a str,
    pub(crate) bookmarks: &'a [Bookmark],
}

impl Start<'_> {
    /// `db`, and `bookmarks` when there are any: Neo4j reads a `bookmarks`
    /// left out as none, as Bolt states its default, `[]`.
    fn extra(&self) -> BTreeMap<String, Value> {
        let mut extra = dictionary([("db", text(self.database))]);
        if !self.bookmarks.is_empty() {
            let bookmarks = self
                .bookmarks
                .iter()
                .map(|bookmark| text(bookmark.as_str()))
                .collect();
            extra.insert("bookmarks".to_owned(), Value::List(bookmarks));
        }
        extra
    }
}

/// BEGIN, as `start` says.
pub(crate) fn begin(start: &Start) -> Result<Vec<u8>, BoltError> {
    with_dictionary(BEGIN, &start.extra())
}

/// RUN: the query, its parameters, and its extra: what starts the
/// transaction of a statement on its own, nothing for one in a transaction.
pub(crate) fn run(
    query: &str,
    parameters: &BTreeMap<String, Value>,
    start: Option<&Start>,
) -> Result<Vec<u8>, BoltError> {
    let extra = match start {
        Some(start) => start.extra(),
        None => BTreeMap::new(),
    };
    let mut out = Vec::new();
    pack_structure(RUN, 3, &mut out);
    pack_string(query, &mut out)?;
    pack_dictionary(parameters, &mut out)?;
    pack_dictionary(&extra, &mut out)?;
    Ok(out)
}

/// PULL of every record (`n` of -1) of the statement run last.
pub(crate) fn pull() -> Result<Vec<u8>, BoltError> {
    with_dictionary(PULL, &dictionary([("n", Value::Integer(-1))]))
}

pub(crate) fn commit() -> Vec<u8> {
    bare(COMMIT)
}

pub(crate) fn rollback() -> Vec<u8> {
    bare(ROLLBACK)
}

pub(crate) fn reset() -> Vec<u8> {
    bare(RESET)
}

pub(crate) fn goodbye() -> Vec<u8> {
    bare(GOODBYE)
}

/// An answer from the server.
#[derive(Debug)]
pub(crate) enum Response {
    Success(BTreeMap<String, Value>),
    Record(Vec<Value>),
    Ignored,
    Failure(BTreeMap<String, Value>),
}

impl Response {
    pub(crate) fn name(&self) -> &'static str {
        match self {
            Response::Success(_) => "SUCCESS",
            Response::Record(_) => "RECORD",
            Response::Ignored => "IGNORED",
            Response::Failure(_) => "FAILURE",
        }
    }
}

pub(crate) fn response(message: &[u8]) -> Result<Response, BoltError> {
    let mut unpacker = Unpacker::new(message);
    let response = match unpacker.structure()? {
        (1, SUCCESS) => Response::Success(unpacker.entries()?),
        (1, RECORD) => Response::Record(unpacker.items()?),
        (0, IGNORED) => Response::Ignored,
        (1, FAILURE) => Response::Failure(unpacker.entries()?),
        (fields, signature) => {
            return Err(BoltError::Protocol(format!(
                "a message of signature 0x{signature:02X} with {fields} fields, which is no answer Bolt 5 states"
            )));
        }
    };
    if !unpacker.finished() {
        return Err(BoltError::Protocol(format!(
            "bytes after the end of a {}",
            response.name()
        )));
    }
    Ok(response)
}

/// A FAILURE's code and message, under the keys `version` gives them.
pub(crate) fn failure(
    version: Version,
    metadata: &BTreeMap<String, Value>,
) -> Result<Failure, BoltError> {
    Ok(Failure {
        code: string(metadata, version.failure_code_key(), "FAILURE")?,
        message: string(metadata, "message", "FAILURE")?,
    })
}

/// The bookmark the SUCCESS that ended a transaction carries: COMMIT's, or
/// the last PULL's of a statement run on its own. Neo4j writes one for
/// every transaction it commits, one that only read or ran no statement
/// included, so one missing breaks Bolt.
pub(crate) fn bookmark(
    metadata: &BTreeMap<String, Value>,
    answer: &str,
) -> Result<Bookmark, BoltError> {
    string(metadata, "bookmark", answer).map(Bookmark::new)
}

/// The string `metadata` holds under `key`, which `answer` must hold.
pub(crate) fn string(
    metadata: &BTreeMap<String, Value>,
    key: &str,
    answer: &str,
) -> Result<String, BoltError> {
    match metadata.get(key) {
        Some(Value::String(string)) => Ok(string.clone()),
        other => Err(BoltError::Protocol(format!(
            "{answer} held {other:?} under `{key}`, where Bolt states a string"
        ))),
    }
}

#[cfg(test)]
mod tests;
