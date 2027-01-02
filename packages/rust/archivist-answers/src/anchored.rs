//! The anchored texts of a resource. Each is the text of one content its display
//! has had, with the place of each word, or a decline that says why there is
//! none. Whoever may add a file may send one, for a job they hold or not, and it is
//! one of the resource's files, at a place the Archivist chooses.

use crate::archivist::{Archivist, Refusal, display, read_as, text};
use crate::content::{canonical, checksum};
use crate::jobs::{ForJob, NotWritten, Unfit, Writes, admitted};
use crate::representations::record_added;
use axum::body::Bytes;
use serde_json::{Value, json};
use xynolog::anchored_text::unpack_anchored_text;
use xynolog::media_types::derives_text_of;
use xynolog::service_texts::{
    archivist_layout_files_anchored_text_path,
    archivist_messages_http_representation_text_not_derived,
    archivist_messages_http_representation_text_of_other_content,
    archivist_messages_http_representation_text_replaced,
};
use xynolog::types::{
    AnchoredTextFieldsFormat, Instrument, OneOrMoreUris, Representation,
    RepresentationAddedPayload, RepresentationRel,
};
use xynolog_archivist_record::record::Record;
use xynolog_archivist_record::shard::shard_path;
use xynolog_archivist_record::view::{Contents, changes_files};
use xynolog_archivist_record::{Object, RecordError};

/// The media type of an anchored text, which no other file has.
pub const MEDIA_TYPE: AnchoredTextFieldsFormat =
    AnchoredTextFieldsFormat::ApplicationVndXynologAnchoredTextPlusJson;

/// The schema its bytes are of, by its id.
const SCHEMA: &str = "https://xynolog.org/protocol/PageAnchoredText.json";

/// Whether `base`, a media type without its parameters, is an anchored text's.
pub fn is_its_media_type(base: &str) -> bool {
    base == MEDIA_TYPE.as_str()
}

/// An anchored text somebody sent, and what they say of it.
pub struct SentText {
    pub bytes: Bytes,
    /// The checksum of the content it was read from.
    pub content_checksum: String,
    /// The checksum of the text it is to take the place of.
    pub replaces: Option<String>,
    /// The job it was read for.
    pub job: Option<ForJob>,
    pub language: Option<String>,
    /// What it was made with.
    pub instrument: Option<Vec<Instrument>>,
}

/// Why an anchored text is not added, each but the last in the words of its
/// refusal.
#[derive(Debug)]
pub enum NotAdded {
    /// The job it is for does not let its sender add it.
    ForItsJob(Unfit),
    /// It is no anchored text, or none of this resource.
    Unfit(String),
    /// Its content has another than the one it is to take the place of.
    Replaced(String),
    /// It could not be stored or recorded.
    Failed(Refusal),
}

impl From<NotWritten> for NotAdded {
    fn from(why: NotWritten) -> NotAdded {
        match why {
            NotWritten::ForItsJob(why) => NotAdded::ForItsJob(why),
            NotWritten::Refused(refusal) => NotAdded::Failed(refusal),
        }
    }
}

impl<E: Into<Refusal>> From<E> for NotAdded {
    fn from(error: E) -> NotAdded {
        NotAdded::Failed(error.into())
    }
}

impl SentText {
    /// Whether `held`, the text its content has, is this one, sent by `user`
    /// before.
    fn is(&self, held: &Object, checksum: &str, user: &str) -> bool {
        text(held, "checksum") == Some(checksum)
            && text(held, "language") == self.language.as_deref()
            && held.get("generator").and_then(|by| by.get("@id")) == Some(&json!(user))
            && canonical(json!(held.get("instrument"))) == canonical(json!(self.instrument))
    }
}

/// Refuse a text that `user` sent, unless it is for no job or for one that they
/// hold and that gives `resource_id` its text.
fn refuse_unfit(
    record: &mut Record,
    user: &str,
    resource_id: &str,
    job: Option<&ForJob>,
) -> Result<(), NotWritten> {
    match job {
        Some(job) => admitted(record, job, user, resource_id, Writes::AnchoredText).map(drop),
        None => Ok(()),
    }
}

/// The contents that the display of `resource_id` has had, by its log.
fn contents(record: &Record, resource_id: &str) -> Result<Contents, RecordError> {
    let changes = record
        .resource_events(resource_id)?
        .those(changes_files)
        .collect::<Result<Vec<_>, _>>()?;
    Ok(Contents::of(changes))
}

/// Give a content of `resource_id`, whose view is `view`, the text that `user`
/// sent, and answer it as a view shows it. Sent again, it is
/// stored where it is not there as it was, and nothing is recorded twice. The
/// caller holds the resource since before the view was read, and shares the
/// working tree's files.
pub async fn add(
    archivist: &Archivist,
    user: &str,
    resource_id: &str,
    view: Object,
    sent: SentText,
) -> Result<Representation, NotAdded> {
    let shown_as = display(&view).and_then(|shown| text(shown, "mediaType"));
    let shown_as = shown_as.map(str::to_owned);
    // The view may be large, and so may what is read next.
    drop(view);

    let contents = archivist.holding(|record| {
        refuse_unfit(record, user, resource_id, sent.job.as_ref())?;
        Ok::<_, NotAdded>(contents(record, resource_id)?)
    })?;
    let checksum = tokio::task::block_in_place(|| {
        unpack_anchored_text(&sent.bytes).map_err(|why| NotAdded::Unfit(why.message))?;
        Ok::<_, NotAdded>(checksum(&sent.bytes))
    })?;
    if !shown_as.as_deref().is_some_and(derives_text_of) {
        return Err(NotAdded::Unfit(
            archivist_messages_http_representation_text_not_derived(
                shown_as.as_deref().unwrap_or("no display"),
            ),
        ));
    }
    if !contents.had(&sent.content_checksum) {
        return Err(NotAdded::Unfit(
            archivist_messages_http_representation_text_of_other_content(),
        ));
    }

    let held = contents.text_of(&sent.content_checksum);
    if let Some(held) = held
        && sent.is(held, &checksum, user)
    {
        let uri = text(held, "storageUri").ok_or("a recorded anchored text is at no place")?;
        archivist.content.keep(uri, &sent.bytes, &checksum).await?;
        return Ok(read_as(
            Value::Object(held.clone()),
            "a recorded representation",
        )?);
    }
    let held = held.and_then(|held| text(held, "checksum"));
    if held != sent.replaces.as_deref() {
        return Err(NotAdded::Replaced(
            archivist_messages_http_representation_text_replaced(held.unwrap_or("none")),
        ));
    }

    let path = archivist_layout_files_anchored_text_path(
        &shard_path(resource_id),
        resource_id,
        &sent.content_checksum,
    );
    let uri = format!("file://{path}");
    let ready = archivist
        .content
        .ready(&uri, &sent.bytes, &checksum)
        .await?;
    let representation = Representation {
        byte_size: Some(sent.bytes.len() as u64),
        rel: Some(RepresentationRel::AnchoredText),
        content_checksum: Some(sent.content_checksum),
        language: sent.language,
        storage_uri: Some(uri),
        conforms_to: Some(OneOrMoreUris::Text(SCHEMA.to_owned())),
        ..Representation::new(MEDIA_TYPE.as_str(), checksum)
    };
    let payload = RepresentationAddedPayload {
        representation,
        job_id: sent.job.as_ref().map(|job| job.job_id.clone()),
    };
    // Its place may have a file already, which one that is refused by now leaves
    // as it is.
    let instrument = sent.instrument.as_deref();
    archivist.holding(|record| {
        refuse_unfit(record, user, resource_id, sent.job.as_ref())?;
        ready.put()?;
        Ok(record_added(
            archivist,
            record,
            user,
            resource_id,
            instrument,
            &payload,
        )?)
    })
}

#[cfg(test)]
mod tests {
    use super::SCHEMA;
    use std::path::Path;
    use xynolog::anchored_text::unpack_anchored_text;
    use xynolog::service_texts::archivist_messages_http_representation_not_an_anchored_text;
    use xynolog_protocol_data::schema;

    #[test]
    fn what_a_text_s_bytes_are_said_to_be_is_a_schema_of_protocol_s() {
        let protocol = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../protocol");
        let stated = schema(&protocol, SCHEMA).expect("the schema is read");
        assert_eq!(stated["$id"], SCHEMA);
    }

    /// The SDK says why bytes are no anchored text, to whoever reads one. The
    /// Archivist answers whoever sends one with those words.
    #[test]
    fn why_a_file_is_no_anchored_text_is_said_in_the_table_s_words() {
        let why = unpack_anchored_text(b"no JSON").expect_err("it is refused");
        let said = archivist_messages_http_representation_not_an_anchored_text("");
        let (why, said) = (why.message, said.as_str());
        assert!(why.strip_prefix(said).is_some_and(|why| !why.is_empty()));
    }
}
