//! The anchored-text store, which the Archivist keeps: what was derived from
//! some bytes, kept under the checksum of those bytes.
//!
//! Deriving the text of a PDF costs seconds for each page that is read from
//! pixels, and the same text is asked for again and again. So what was
//! derived is kept: a text with where each of its words is and how it was
//! derived, or the decline that came of trying. Everything kept is derived
//! from the bytes, so an entry that is not taken costs deriving it again,
//! and nothing else.
//!
//! The Archivist keeps the store, and no other process mounts it
//! (protocol/contract/ARCHIVIST.md § The anchored-text store). The Smelter
//! reaches it on the Archivist's own surface
//! (protocol/specs/src/archivist/openapi.json, whose routes the SDK names in
//! `xynolog::archivist_http`), as its service account, at the address its
//! document names:
//!
//! - an entry is written for a resource's bytes by
//!   `PUT /resources/{id}/anchored-text`, with the checksum of the bytes it
//!   was derived from: the key it is kept under;
//! - it is read back by `GET /resources/{id}/anchored-text/stored`, with the
//!   checksum of the bytes that were read, and is answered at once;
//! - the keys kept under the stamp are listed by `GET /anchored-text/entries`;
//! - the stamp is stated by `PUT /anchored-text/stamp`, once, before the
//!   first write or listing.
//!
//! An entry is the protocol's `AnchoredTextEntry`, its members in the order
//! the SDK's type declares them, `v` and `stamp` first. It is its outcome's
//! members without `kind`, which the entry's own shape says, and with the
//! items packed as lines. Each member of the outcome and of the entry is
//! named where one is made of the other, so a member added to either fails
//! to compile here until it is carried.
//!
//! An entry is taken only under the stamp it was written with, which says
//! which reader of PDFs and which engine derived it (`stamp_of`). The
//! Archivist cannot work a stamp out, so the store states its own. Nothing
//! here deletes an entry.

use std::fmt;
use std::time::Duration;

use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use reqwest::StatusCode;
use reqwest::header::{AUTHORIZATION, CONTENT_TYPE};
use serde_json::{Value, json};
use tokio::sync::Mutex;
use xynolog::archivist_http::{
    ArchivistRoute, CONNECT_SECONDS, GET_STORED_RESOURCE_ANCHORED_TEXT, LIST_ANCHORED_TEXT_ENTRIES,
    PUT_ANCHORED_TEXT_STAMP, PUT_RESOURCE_ANCHORED_TEXT, READ_SECONDS,
};
use xynolog::read_as;
use xynolog::types::{
    AnchoredTextDeclinedEntry, AnchoredTextDeclinedEntryV, AnchoredTextEntries, AnchoredTextEntry,
    AnchoredTextExtractedEntry, AnchoredTextExtractedEntryLinesItem, AnchoredTextExtractedEntryV,
    AnchoredTextStamp, AnchoredTextWrite, ExtractedText, ExtractedTextKind, ExtractionDeclined,
    ExtractionDeclinedKind, ExtractionOutcome, PdfTextItem, ResourceId,
};
use xynolog_observability::logging;
use xynolog_service::archivist::Authorizes;
use xynolog_smelter_extraction::extraction::PdfExtractor;
use xynolog_smelter_extraction::ocr_engine::OcrEngine;
use xynolog_smelter_extraction::pdf_reader::PdfReader;

/// What is said of a read the Archivist did not answer.
const UNREAD: &str = "An anchored-text entry was not read back, and is derived again";

/// The stamp of the store an extractor's entries are kept in: its reader's
/// stamp and its engine's, which together say what derived an entry
/// (protocol/contract/SMELTER.md § The anchored-text store).
pub fn stamp_of<R: PdfReader, E: OcrEngine>(extractor: &PdfExtractor<R, E>) -> String {
    format!(
        "{}+{}",
        extractor.reader().stamp(),
        extractor.engine().stamp()
    )
}

/// The Archivist did not do what the store asked of it: it was not reached,
/// the account could not sign in, or it refused; or an outcome makes no
/// entry it could be sent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreFailed(pub String);

impl fmt::Display for StoreFailed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for StoreFailed {}

/// What the Smelter keeps of what it derived, and asks back: the store kept
/// by the Archivist is one.
pub trait AnchoredTexts: Send + Sync {
    /// The outcome kept under `key`, the checksum of the resource's bytes as
    /// they were read, or `None` for any miss.
    fn read(
        &self,
        resource_id: &ResourceId,
        key: &str,
    ) -> impl Future<Output = Option<ExtractionOutcome>> + Send;

    /// Keep an outcome under `key`, the checksum of the resource's bytes it
    /// was derived from.
    fn write(
        &self,
        resource_id: &ResourceId,
        key: &str,
        outcome: &ExtractionOutcome,
    ) -> impl Future<Output = Result<(), StoreFailed>> + Send;

    /// Every key `read` would answer an outcome for, in order.
    fn list(&self) -> impl Future<Output = Result<Vec<String>, StoreFailed>> + Send;
}

/// The items packed as lines: each run of items that share a page, a y and a
/// height is one line, its words in the items' order. Only items that follow
/// one another are put together, and none is moved. So the items are read
/// back as they were given, in whatever order they came: how many lines they
/// make depends on their order, and nothing else does. A word keeps its own
/// x and width.
fn lines_of(items: &[PdfTextItem]) -> Vec<AnchoredTextExtractedEntryLinesItem> {
    let mut lines: Vec<AnchoredTextExtractedEntryLinesItem> = Vec::new();
    for item in items {
        // Offsets are whole numbers of code points; a word holds them as numbers beside its place.
        let word = vec![item.x, item.width, item.start as f64, item.end as f64];
        match lines.last_mut() {
            Some(line) if (line.p, line.y, line.h) == (item.page, item.y, item.height) => {
                line.words.push(word);
            }
            _ => lines.push(AnchoredTextExtractedEntryLinesItem {
                p: item.page,
                y: item.y,
                h: item.height,
                words: vec![word],
            }),
        }
    }
    lines
}

/// The entry that records an outcome under a stamp.
pub fn entry_of(outcome: &ExtractionOutcome, stamp: &str) -> AnchoredTextEntry {
    match outcome {
        ExtractionOutcome::ExtractedText(ExtractedText {
            text,
            items,
            kind: ExtractedTextKind::Extracted,
            method,
            pdf_class,
            ocr_confidence,
            unread_pages,
        }) => AnchoredTextEntry::AnchoredTextExtractedEntry(AnchoredTextExtractedEntry {
            v: AnchoredTextExtractedEntryV,
            stamp: stamp.to_owned(),
            text: text.clone(),
            lines: lines_of(items),
            method: *method,
            pdf_class: *pdf_class,
            ocr_confidence: ocr_confidence.clone(),
            unread_pages: unread_pages.clone(),
        }),
        ExtractionOutcome::ExtractionDeclined(ExtractionDeclined {
            kind: ExtractionDeclinedKind::Declined,
            declined,
        }) => AnchoredTextEntry::AnchoredTextDeclinedEntry(AnchoredTextDeclinedEntry {
            v: AnchoredTextDeclinedEntryV,
            stamp: stamp.to_owned(),
            declined: *declined,
        }),
    }
}

/// A number of a word that is an offset: a whole number of code points, at
/// least 0. `None` for any other.
fn offset_of(number: f64) -> Option<u64> {
    (number.fract() == 0.0 && (0.0..=u64::MAX as f64).contains(&number)).then_some(number as u64)
}

/// The outcome an entry records: the `kind` its shape says, and its lines as
/// items. `None` for an entry whose words are no items: one that is not four
/// numbers, or whose offsets are no whole numbers at least 0.
pub fn outcome_of(entry: AnchoredTextEntry) -> Option<ExtractionOutcome> {
    match entry {
        AnchoredTextEntry::AnchoredTextDeclinedEntry(AnchoredTextDeclinedEntry {
            v: AnchoredTextDeclinedEntryV,
            stamp: _,
            declined,
        }) => Some(ExtractionOutcome::ExtractionDeclined(ExtractionDeclined {
            kind: ExtractionDeclinedKind::Declined,
            declined,
        })),
        AnchoredTextEntry::AnchoredTextExtractedEntry(AnchoredTextExtractedEntry {
            v: AnchoredTextExtractedEntryV,
            stamp: _,
            text,
            lines,
            method,
            pdf_class,
            ocr_confidence,
            unread_pages,
        }) => {
            let mut items = Vec::new();
            for line in lines {
                for word in line.words {
                    let [x, width, start, end] = word[..] else {
                        return None;
                    };
                    items.push(PdfTextItem {
                        start: offset_of(start)?,
                        end: offset_of(end)?,
                        page: line.p,
                        x,
                        y: line.y,
                        width,
                        height: line.h,
                    });
                }
            }
            Some(ExtractionOutcome::ExtractedText(ExtractedText {
                text,
                items,
                kind: ExtractedTextKind::Extracted,
                method,
                pdf_class,
                ocr_confidence,
                unread_pages,
            }))
        }
    }
}

/// Why a store was not made.
#[derive(Debug)]
pub enum Unmade {
    /// A stamp that is empty or has white space in it: the Archivist keeps
    /// a stamp as a file of one line.
    Stamp(String),
    /// No client to ask the Archivist with.
    Client(reqwest::Error),
}

impl fmt::Display for Unmade {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Unmade::Stamp(stamp) => write!(
                f,
                "an anchored-text store's stamp is text with no white space, and {stamp:?} is not"
            ),
            Unmade::Client(failed) => write!(
                f,
                "no client was made to ask the Archivist: {}",
                logging::chain(failed)
            ),
        }
    }
}

impl std::error::Error for Unmade {}

/// The store the Archivist at an address keeps, under one stamp, asked as a
/// service's account is.
pub struct AnchoredTextStore<A> {
    service: String,
    origin: String,
    account: A,
    stamp: String,
    http: reqwest::Client,
    /// Whether the stamp has been stated: held while it is being stated.
    stated: Mutex<bool>,
}

/// What an answer that is not the one asked for says: its status, and its
/// body's `error` where it states one.
async fn said(answer: reqwest::Response) -> String {
    let status = answer.status().as_u16();
    let error = answer
        .bytes()
        .await
        .ok()
        .and_then(|body| serde_json::from_slice::<Value>(&body).ok())
        .and_then(|body| body.get("error").and_then(Value::as_str).map(str::to_owned));
    match error {
        Some(error) => format!("{status}: {error}"),
        None => status.to_string(),
    }
}

impl<A: Authorizes> AnchoredTextStore<A> {
    /// The store the Archivist at `host` and `port` keeps under `stamp`,
    /// asked as `account` for the service whose word is `service`. It is
    /// waited for as the Archivist's document's `x-xynolog-limits` say, and
    /// no request follows a proxy of the environment.
    pub fn new(
        service: &str,
        host: &str,
        port: u16,
        account: A,
        stamp: String,
    ) -> Result<AnchoredTextStore<A>, Unmade> {
        if stamp.is_empty() || stamp.chars().any(char::is_whitespace) {
            return Err(Unmade::Stamp(stamp));
        }
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(CONNECT_SECONDS))
            .read_timeout(Duration::from_secs(READ_SECONDS))
            .no_proxy()
            .build()
            .map_err(Unmade::Client)?;
        Ok(AnchoredTextStore {
            service: service.to_owned(),
            origin: format!("http://{host}:{port}"),
            account,
            stamp,
            http,
            stated: Mutex::new(false),
        })
    }

    /// One request of the Archivist, as the account: `route` at `path`, with
    /// `body` as JSON where there is one.
    async fn asked(
        &self,
        route: ArchivistRoute,
        path: &str,
        body: Option<Vec<u8>>,
    ) -> Result<reqwest::Response, StoreFailed> {
        let method = match route.method {
            xynolog::archivist_http::ArchivistMethod::Get => reqwest::Method::GET,
            xynolog::archivist_http::ArchivistMethod::Post => reqwest::Method::POST,
            xynolog::archivist_http::ArchivistMethod::Put => reqwest::Method::PUT,
        };
        let authorization = self.account.authorization().await.map_err(|failure| {
            StoreFailed(format!(
                "{method} {path} was not asked: the {} could not sign in ({failure})",
                self.service
            ))
        })?;
        let mut request = self
            .http
            .request(method.clone(), format!("{}{path}", self.origin))
            .header(AUTHORIZATION, authorization);
        if let Some(body) = body {
            request = request.header(CONTENT_TYPE, "application/json").body(body);
        }
        request.send().await.map_err(|failure| {
            StoreFailed(format!(
                "the Archivist did not answer {method} {path}: {}",
                logging::chain(&failure)
            ))
        })
    }

    /// State this store's stamp to the Archivist, the first time it is
    /// needed.
    async fn state_stamp(&self) -> Result<(), StoreFailed> {
        let mut stated = self.stated.lock().await;
        if *stated {
            return Ok(());
        }
        let body = serde_json::to_vec(&AnchoredTextStamp {
            stamp: self.stamp.clone(),
        })
        .map_err(|failure| StoreFailed(format!("the stamp is no JSON: {failure}")))?;
        let route = PUT_ANCHORED_TEXT_STAMP;
        let answer = self.asked(route, route.path, Some(body)).await?;
        if answer.status() != StatusCode::NO_CONTENT {
            return Err(StoreFailed(format!(
                "the Archivist did not take the stamp {}: {}",
                self.stamp,
                said(answer).await
            )));
        }
        *stated = true;
        Ok(())
    }
}

impl<A: Authorizes> AnchoredTexts for AnchoredTextStore<A> {
    /// A miss is bytes with no entry, bytes the resource no longer has, an
    /// entry of another version or under another stamp, an answer that is
    /// no entry, and an Archivist that did not answer. Each costs deriving
    /// the text again; one the Archivist did not answer is said.
    async fn read(&self, resource_id: &ResourceId, key: &str) -> Option<ExtractionOutcome> {
        let route = GET_STORED_RESOURCE_ANCHORED_TEXT;
        let path = format!(
            "{}?contentChecksum={}",
            route.path.replace("{id}", resource_id.as_str()),
            utf8_percent_encode(key, NON_ALPHANUMERIC)
        );
        let unread = |error: String| {
            logging::warn(
                UNREAD,
                json!({"resourceId": resource_id.as_str(), "contentChecksum": key, "error": error}),
            );
        };
        let answer = match self.asked(route, &path, None).await {
            Ok(answer) => answer,
            Err(failure) => {
                unread(failure.to_string());
                return None;
            }
        };
        match answer.status() {
            StatusCode::OK => {}
            StatusCode::NOT_FOUND | StatusCode::CONFLICT => return None,
            _ => {
                unread(said(answer).await);
                return None;
            }
        }
        // No JSON, no entry, an entry under another stamp, or words that are no items: each is a miss.
        let body = answer.bytes().await.ok()?;
        let entry: AnchoredTextEntry = read_as(serde_json::from_slice(&body).ok()?).ok()?;
        let stamp = match &entry {
            AnchoredTextEntry::AnchoredTextExtractedEntry(entry) => &entry.stamp,
            AnchoredTextEntry::AnchoredTextDeclinedEntry(entry) => &entry.stamp,
        };
        if *stamp != self.stamp {
            return None;
        }
        outcome_of(entry)
    }

    /// A write that answers `Ok` has been kept. An outcome that makes no
    /// entry, a number that is not finite among it, fails before anything is
    /// sent; bytes the resource no longer has fail as the Archivist refuses
    /// them.
    async fn write(
        &self,
        resource_id: &ResourceId,
        key: &str,
        outcome: &ExtractionOutcome,
    ) -> Result<(), StoreFailed> {
        let write = AnchoredTextWrite {
            content_checksum: key.to_owned(),
            entry: entry_of(outcome, &self.stamp),
        };
        let unmade = |failure: String| {
            StoreFailed(format!(
                "the anchored text of {resource_id} for {key} makes no entry: {failure}"
            ))
        };
        let body = serde_json::to_vec(&write).map_err(|failure| unmade(failure.to_string()))?;
        // JSON has no number that is not finite, and serde_json writes one as `null`: a body that does not
        // read back as a write holds such a number, and is not sent.
        let value: Value =
            serde_json::from_slice(&body).map_err(|failure| unmade(failure.to_string()))?;
        read_as::<AnchoredTextWrite>(value).map_err(unmade)?;
        self.state_stamp().await?;
        let route = PUT_RESOURCE_ANCHORED_TEXT;
        let path = route.path.replace("{id}", resource_id.as_str());
        let answer = self
            .asked(route, &path, Some(body))
            .await
            .map_err(|failure| {
                StoreFailed(format!(
                    "the anchored text of {resource_id} for {key} was not kept: {failure}"
                ))
            })?;
        if answer.status() != StatusCode::NO_CONTENT {
            return Err(StoreFailed(format!(
                "the Archivist did not keep the anchored text of {resource_id} for {key}: {}",
                said(answer).await
            )));
        }
        Ok(())
    }

    async fn list(&self) -> Result<Vec<String>, StoreFailed> {
        self.state_stamp().await?;
        let route = LIST_ANCHORED_TEXT_ENTRIES;
        let answer = self.asked(route, route.path, None).await?;
        if answer.status() != StatusCode::OK {
            return Err(StoreFailed(format!(
                "the Archivist did not list the anchored-text store: {}",
                said(answer).await
            )));
        }
        let unlisted = |failure: String| {
            StoreFailed(format!(
                "the Archivist's listing of the anchored-text store is no listing: {failure}"
            ))
        };
        let body = answer
            .bytes()
            .await
            .map_err(|failure| unlisted(logging::chain(&failure)))?;
        let value: Value =
            serde_json::from_slice(&body).map_err(|failure| unlisted(failure.to_string()))?;
        let listed: AnchoredTextEntries = read_as(value).map_err(unlisted)?;
        let mut checksums = listed.checksums;
        checksums.sort();
        Ok(checksums)
    }
}
