//! Anchored text: which media types have any, the store the Smelter keeps
//! here (its stamp, its entries, their keys), read under the stamp last
//! stated, and the wait for the Smelter to settle content not yet in it.

use crate::archivist::{Archivist, Refusal, locked, primary_representation};
use serde_json::Value;
use std::collections::HashMap;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};
use tokio::sync::oneshot;
use xynolog::media_types::yields_geometry_of;
use xynolog::types::{
    AnchoredTextAbsent, AnchoredTextAbsentKind, AnchoredTextAnswer, AnchoredTextDeclinedEntry,
    AnchoredTextExtractedEntry, ExtractedText, ExtractedTextKind, ExtractionDeclined,
    ExtractionDeclinedKind, PdfTextItem,
};
use xynolog_archivist_record::{Object, RecordError, anchored_text};

/// How long the last settlement of a resource is remembered.
const REMEMBERED: Duration = Duration::from_secs(5 * 60);

struct Settled {
    checksum: String,
    at: Instant,
}

struct Waiter {
    resource_id: String,
    checksum: String,
    tell: oneshot::Sender<()>,
}

/// The latest `smelt:settled` of each resource, and who is waiting for one.
#[derive(Default)]
pub struct SmeltProgress {
    settled: Mutex<HashMap<String, Settled>>,
    waiting: Mutex<Vec<Waiter>>,
    stopping: AtomicBool,
}

impl SmeltProgress {
    /// The process is stopping. Every read waiting for the Smelter is
    /// answered now, as one whose wait ran out, and none waits after: a read
    /// is an HTTP request, and a held one would hold the stop for as long.
    pub fn stop_waiting(&self) {
        self.stopping.store(true, Ordering::SeqCst);
        locked(&self.waiting).clear();
    }

    /// The Smelter settled this content of this resource.
    pub fn settle(&self, resource_id: &str, checksum: &str) {
        {
            let mut settled = locked(&self.settled);
            settled.retain(|_, held| held.at.elapsed() < REMEMBERED);
            settled.insert(
                resource_id.to_owned(),
                Settled {
                    checksum: checksum.to_owned(),
                    at: Instant::now(),
                },
            );
        }
        let mut waiting = locked(&self.waiting);
        let (told, kept): (Vec<Waiter>, Vec<Waiter>) = waiting
            .drain(..)
            .partition(|w| w.resource_id == resource_id && w.checksum == checksum);
        *waiting = kept.into_iter().filter(|w| !w.tell.is_closed()).collect();
        for waiter in told {
            let _ = waiter.tell.send(());
        }
    }

    /// Whether the Smelter has settled this content, waiting up to `wait` for
    /// it to if it has not. False when the wait runs out.
    async fn when_settled(&self, resource_id: &str, checksum: &str, wait: Duration) -> bool {
        let told = {
            let settled = locked(&self.settled);
            let held = settled.get(resource_id);
            if held.is_some_and(|h| h.checksum == checksum) {
                return true;
            }
            let (tell, told) = oneshot::channel();
            let mut waiting = locked(&self.waiting);
            if self.stopping.load(Ordering::SeqCst) {
                return false;
            }
            waiting.push(Waiter {
                resource_id: resource_id.to_owned(),
                checksum: checksum.to_owned(),
                tell,
            });
            told
        };
        matches!(tokio::time::timeout(wait, told).await, Ok(Ok(())))
    }
}

/// A word's offset into the text, as its entry stores it: a whole number,
/// not below zero.
fn offset(stored: f64) -> Option<u64> {
    (stored.fract() == 0.0 && (0.0..=u64::MAX as f64).contains(&stored)).then_some(stored as u64)
}

/// The store's entry for content of this checksum, as an answer: a hit only
/// for an entry of the store's version under the stamp last stated. Every
/// miss is none. A word's offsets are the entry's, carried as they are stored.
async fn read_entry(dir: &Path, checksum: &str) -> Option<AnchoredTextAnswer> {
    let entry = tokio::task::block_in_place(|| anchored_text::entry(dir, checksum))
        .ok()
        .flatten()?;
    if entry.contains_key("declined") {
        let entry: AnchoredTextDeclinedEntry = serde_json::from_value(Value::Object(entry)).ok()?;
        return Some(AnchoredTextAnswer::ExtractionDeclined(ExtractionDeclined {
            kind: ExtractionDeclinedKind::Declined,
            declined: entry.declined,
        }));
    }
    let entry: AnchoredTextExtractedEntry = serde_json::from_value(Value::Object(entry)).ok()?;
    let mut items = Vec::new();
    for line in entry.lines {
        for word in line.words {
            let [x, width, start, end] = word[..] else {
                return None;
            };
            items.push(PdfTextItem {
                start: offset(start)?,
                end: offset(end)?,
                page: line.p,
                x,
                y: line.y,
                width,
                height: line.h,
            });
        }
    }
    Some(AnchoredTextAnswer::ExtractedText(ExtractedText {
        text: entry.text,
        items,
        kind: ExtractedTextKind::Extracted,
        method: entry.method,
        pdf_class: entry.pdf_class,
        ocr_confidence: entry.ocr_confidence,
        unread_pages: entry.unread_pages,
    }))
}

fn absent(kind: AnchoredTextAbsentKind) -> AnchoredTextAnswer {
    AnchoredTextAnswer::AnchoredTextAbsent(AnchoredTextAbsent { kind })
}

/// A resource's anchored text: the stored entry for its content, or why
/// there is none to give. Only a media type whose text has places on a page
/// has any (`media_types::yields_geometry_of`): a type whose text is decoded
/// from its bytes has none, nor has a type with no text, and one the
/// registry does not have is one or the other. `no-map` is decided here, by
/// the media type alone, before the store is read.
///
/// Content the Smelter has settled and the store has no entry of is
/// `not-yet`, however it was settled. Every outcome of deriving a text is
/// stored, a decline too, so the entry was lost, and the Smelter derives it
/// again when it next starts. Content not yet settled is waited for up to
/// `settle_wait` (the operation's `x-xynolog-limits.settleWaitSeconds`).
pub async fn anchored_text(
    archivist: &Archivist,
    resource_id: &str,
    settle_wait: Duration,
) -> Result<AnchoredTextAnswer, Refusal> {
    let view = archivist.held_view(resource_id)?;
    let representation = view.as_ref().and_then(primary_representation);
    let checksum = representation
        .and_then(|r| r.get("checksum"))
        .and_then(Value::as_str);
    let Some(checksum) = checksum else {
        return Ok(absent(AnchoredTextAbsentKind::Unknown));
    };
    let has_anchored_text = representation
        .and_then(|r| r.get("mediaType"))
        .and_then(Value::as_str)
        .is_some_and(yields_geometry_of);
    if !has_anchored_text {
        return Ok(absent(AnchoredTextAbsentKind::NoMap));
    }
    let dir = Path::new(&archivist.config.anchored_text_dir);
    if let Some(entry) = read_entry(dir, checksum).await {
        return Ok(entry);
    }
    if archivist
        .smelt
        .when_settled(resource_id, checksum, settle_wait)
        .await
        && let Some(entry) = read_entry(dir, checksum).await
    {
        return Ok(entry);
    }
    Ok(absent(AnchoredTextAbsentKind::NotYet))
}

/// What became of a call that names a resource and the content it read.
pub enum Checked<T> {
    /// The resource's first representation is that content: what was done.
    Done(T),
    /// The record holds no such resource.
    Unheld,
    /// The resource's first representation has other content, or none: the
    /// checksum it has, when it has one.
    Stale(Option<String>),
}

/// Do `work` on the store when the resource's first representation is the
/// content of `checksum`.
fn checked<T>(
    archivist: &Archivist,
    resource_id: &str,
    checksum: &str,
    work: impl FnOnce(&Path) -> Result<T, RecordError>,
) -> Result<Checked<T>, Refusal> {
    let Some(view) = archivist.held_view(resource_id)? else {
        return Ok(Checked::Unheld);
    };
    let has = primary_representation(&view)
        .and_then(|r| r.get("checksum"))
        .and_then(Value::as_str)
        .map(str::to_owned);
    if has.as_deref() != Some(checksum) {
        return Ok(Checked::Stale(has));
    }
    let dir = Path::new(&archivist.config.anchored_text_dir);
    Ok(Checked::Done(tokio::task::block_in_place(|| work(dir))?))
}

/// Store an entry for the content of this resource, filed under its checksum.
pub fn store(
    archivist: &Archivist,
    resource_id: &str,
    checksum: &str,
    entry: &Object,
) -> Result<Checked<()>, Refusal> {
    checked(archivist, resource_id, checksum, |dir| {
        anchored_text::store(dir, checksum, entry)
    })
}

/// The entry stored for the content of this resource, as stored, without
/// waiting: none when there is no entry under the stamp last stated.
pub fn stored(
    archivist: &Archivist,
    resource_id: &str,
    checksum: &str,
) -> Result<Checked<Option<Object>>, Refusal> {
    checked(archivist, resource_id, checksum, |dir| {
        anchored_text::entry(dir, checksum)
    })
}

/// The checksums the store holds entries of, under the stamp last stated.
pub fn keys(archivist: &Archivist) -> Result<Vec<String>, Refusal> {
    let dir = Path::new(&archivist.config.anchored_text_dir);
    Ok(tokio::task::block_in_place(|| anchored_text::keys(dir))?)
}

/// State the stamp the store's entries are taken under.
pub fn state_stamp(archivist: &Archivist, stamp: &str) -> Result<(), Refusal> {
    let dir = Path::new(&archivist.config.anchored_text_dir);
    Ok(tokio::task::block_in_place(|| {
        anchored_text::state_stamp(dir, stamp)
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::path::PathBuf;
    use std::sync::atomic::{AtomicU64, Ordering};

    const STAMP: &str = "reader-1+engine-1";

    /// How many stores this process's tests have made, so no two share a
    /// directory, however close in time they are made.
    static STORES: AtomicU64 = AtomicU64::new(0);

    fn stored(entry: Value) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "archivist-anchored-{}-{}",
            std::process::id(),
            STORES.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).expect("a temporary directory");
        anchored_text::state_stamp(&dir, STAMP).expect("stated");
        let Value::Object(entry) = entry else {
            unreachable!("an entry is an object")
        };
        anchored_text::store(&dir, "ab12", &entry).expect("stored");
        dir
    }

    async fn answered(entry: Value) -> Option<Value> {
        let dir = stored(entry);
        read_entry(&dir, "ab12")
            .await
            .map(|answer| serde_json::to_value(answer).expect("an answer serializes"))
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_extracted_entry_is_answered_as_its_text_with_one_item_per_word() {
        let answer = answered(json!({
            "v": 3, "stamp": STAMP, "text": "Hello world",
            "lines": [{ "p": 1, "y": 700.5, "h": 12, "words": [[72, 30.25, 0, 5], [104, 33, 6, 11]] }],
            "method": "ocr", "pdfClass": "C",
            "ocrConfidence": { "mean": 0.92, "lowConfidenceWords": 1, "totalWords": 2 },
            "unreadPages": [2],
        }))
        .await;
        assert_eq!(
            answer,
            Some(json!({
                "text": "Hello world",
                "items": [
                    { "start": 0, "end": 5, "page": 1, "x": 72, "y": 700.5, "width": 30.25, "height": 12 },
                    { "start": 6, "end": 11, "page": 1, "x": 104, "y": 700.5, "width": 33, "height": 12 },
                ],
                "kind": "extracted", "method": "ocr", "pdfClass": "C",
                "ocrConfidence": { "mean": 0.92, "lowConfidenceWords": 1, "totalWords": 2 },
                "unreadPages": [2],
            }))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_declined_entry_is_answered_as_its_decline() {
        let answer = answered(json!({ "v": 3, "stamp": STAMP, "declined": "encrypted" })).await;
        assert_eq!(
            answer,
            Some(json!({ "kind": "declined", "declined": "encrypted" }))
        );
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn an_entry_whose_offset_is_no_whole_number_is_a_miss() {
        let answer = answered(json!({
            "v": 3, "stamp": STAMP, "text": "Hello",
            "lines": [{ "p": 1, "y": 700, "h": 12, "words": [[72, 30, 0.5, 5]] }],
            "method": "pdf-text-layer",
        }))
        .await;
        assert_eq!(answer, None);
    }
}
