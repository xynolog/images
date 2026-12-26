//! The files of a resource, its display and those beside it: what one may be,
//! where it may be, and putting it there.

use crate::archivist::{
    Archivist, Refusal, read_as, recorded, representation_of, representations, text,
};
use crate::content::{InTheWay, Stored, checksum};
use axum::body::Bytes;
use axum::http::HeaderValue;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use xynolog::channels::YieldRepresentationAdded;
use xynolog::media_types::{base_media_type, capabilities_of};
use xynolog::types::{Instrument, Representation, RepresentationAddedPayload};
use xynolog_archivist_record::Object;
use xynolog_archivist_record::names::{Apart, Place, too_long};

/// A file somebody sent, and where it goes.
pub struct SentFile {
    pub uri: String,
    pub place: Place,
    pub checksum: String,
    pub bytes: Bytes,
}

/// A file to add to a resource, checked as far as it can be without the
/// resource.
pub struct Addition {
    file: SentFile,
    /// The representation it will be, its checksum and its size among what it
    /// says.
    representation: Representation,
    /// What it says it was made with.
    instrument: Option<Vec<Instrument>>,
}

/// What an upload says a file was made with: `sent`, the text its form or its
/// file's fields hold, read as the list an annotation shows. The refusal of one
/// that is no such list says what is wrong with it, and repeats no value of it.
pub fn said_made_with(sent: &str) -> Result<Vec<Instrument>, String> {
    let said: Value =
        serde_json::from_str(sent).map_err(|_| "instrument is not JSON".to_owned())?;
    let no_list = |problems: String| format!("instrument is not a list of Instrument: {problems}");
    match xynolog_core::spec::problems("Annotation/properties/instrument", &said) {
        Some(problems) => Err(no_list(problems)),
        None => xynolog::read_as(said).map_err(no_list),
    }
}

/// Refuse a media type that no `Content-Type` carries, as one with a line break
/// in it: a file kept as that could never be answered.
pub fn refuse_unsendable(format: &str) -> Result<(), String> {
    match HeaderValue::from_str(format) {
        Ok(_) => Ok(()),
        Err(_) => Err(format!(
            "format is {format:?}, which no Content-Type carries"
        )),
    }
}

/// Why a file is not added.
#[derive(Debug)]
pub enum Unaddable {
    /// What the upload says of it is not a RepresentationFields.
    Fields(String),
    /// Its media type, which is not one Xynolog knows.
    MediaType(String),
    /// Its storage URI names no place in the working tree: the refusal.
    NoPlace(String),
    /// Its storage URI, where another file is.
    Taken(String),
    /// Its storage URI, where an empty file is that nobody holds.
    Empty(String),
    /// It could not be stored or recorded.
    Failed(Refusal),
}

impl<E: Into<Refusal>> From<E> for Unaddable {
    fn from(error: E) -> Unaddable {
        Unaddable::Failed(error.into())
    }
}

impl Addition {
    /// The file whose bytes are `bytes`, as `fields`, a RepresentationFields,
    /// says it is.
    pub fn new(archivist: &Archivist, fields: &Value, bytes: Bytes) -> Result<Addition, Unaddable> {
        if let Some(problems) = xynolog_core::spec::problems("RepresentationFields", fields) {
            return Err(Unaddable::Fields(problems));
        }
        let (Some(uri), Some(format)) = (fields["storageUri"].as_str(), fields["format"].as_str())
        else {
            return Err(Unaddable::Fields(
                "its storageUri or its format is not text".to_owned(),
            ));
        };
        let instrument = fields["instrument"]
            .as_str()
            .map(said_made_with)
            .transpose()
            .map_err(Unaddable::Fields)?;
        refuse_unsendable(format).map_err(Unaddable::Fields)?;
        let base = base_media_type(format);
        if capabilities_of(&base).is_none() {
            return Err(Unaddable::MediaType(base));
        }
        let place = archivist
            .content
            .place_sent(uri)
            .map_err(Unaddable::NoPlace)?;
        let checksum = tokio::task::block_in_place(|| checksum(&bytes));
        let mut representation = json!({
            "mediaType": format,
            "checksum": checksum,
            "byteSize": bytes.len(),
            "rel": fields["rel"],
            "storageUri": uri,
        });
        if let Some(language) = fields.get("language") {
            representation["language"] = language.clone();
        }
        Ok(Addition {
            file: SentFile {
                uri: uri.to_owned(),
                place,
                checksum,
                bytes,
            },
            representation: read_as(representation, "an added file")?,
            instrument,
        })
    }

    /// Where in the working tree it goes.
    pub fn place(&self) -> &Place {
        &self.file.place
    }
}

impl SentFile {
    /// Refuse it when another file is at its place, by whatever name, or in the
    /// way of it: one the record holds, though it is gone, one of the working
    /// tree's whose bytes are not these, or one of `places`, which its own then
    /// joins.
    async fn refuse_if_taken(
        &self,
        archivist: &Archivist,
        places: &mut Places,
    ) -> Result<(), Unaddable> {
        let taken = || Err(Unaddable::Taken(self.uri.clone()));
        if is_held_by_this_name(archivist, &self.uri)? {
            return taken();
        }
        let content = &archivist.content;
        let in_the_way = content.in_the_way(&self.uri, &self.checksum).await?;
        if in_the_way == Some(InTheWay::Another) {
            return taken();
        }
        // Which names are one is asked last: where the disk cannot be asked, a
        // file seen to be there is still refused for its place.
        let is_held = tokio::task::block_in_place(|| {
            Ok(!places.have_room_for(&self.uri, &self.place)?
                || places.are_held_at(archivist, &self.uri, &self.place)?)
        });
        match (is_held, in_the_way) {
            (Ok(false), None) => Ok(()),
            (Ok(false), Some(_)) => Err(Unaddable::Empty(self.uri.clone())),
            (Err(why), None) => Err(why),
            (Ok(true), _) | (Err(_), Some(_)) => taken(),
        }
    }

    /// Put it at its place, where nothing but a file of its bytes may be.
    async fn put(self, archivist: &Archivist) -> Result<Put, Unaddable> {
        let stored = archivist
            .content
            .store_new(&self.uri, &self.bytes, &self.checksum)
            .await?;
        let new = match stored {
            Stored::New => true,
            Stored::There => false,
            Stored::Barred(InTheWay::Another) => return Err(Unaddable::Taken(self.uri)),
            Stored::Barred(InTheWay::Empty) => return Err(Unaddable::Empty(self.uri)),
        };
        Ok(Put { file: self, new })
    }
}

fn is_held_by_this_name(archivist: &Archivist, uri: &str) -> Result<bool, Refusal> {
    Ok(archivist.record().index.resolve(uri)?.is_some())
}

/// Whether a resource holds a file at the place `uri` names, by whatever name,
/// there or gone.
pub fn is_held(archivist: &Archivist, uri: &str) -> Result<bool, Refusal> {
    if is_held_by_this_name(archivist, uri)? {
        return Ok(true);
    }
    let place = archivist.content.place(uri)?;
    tokio::task::block_in_place(|| Places::default().are_held_at(archivist, uri, &place))
}

/// The places the files of one upload go to, told from each other's and from
/// those of the files the record holds.
#[derive(Default)]
struct Places {
    apart: Apart,
    /// The names the record holds files by, by their places' numbers: those
    /// whose places have a key in common with one asked for.
    held: HashMap<usize, String>,
    /// The keys whose places are in `held`.
    keys: HashSet<String>,
}

impl Places {
    /// Whether the file `uri` names can be at `place` beside those that were
    /// asked for before.
    fn have_room_for(&mut self, uri: &str, place: &Place) -> Result<bool, Refusal> {
        let answer = self.apart.has_room_for(place);
        Ok(answer.map_err(|why| untold(uri, &why))?)
    }

    /// Whether the record holds a file at `place`, which `uri` names.
    fn are_held_at(
        &mut self,
        archivist: &Archivist,
        uri: &str,
        place: &Place,
    ) -> Result<bool, Refusal> {
        let told = |why: std::io::Error| untold(uri, &why);
        let key = place.key();
        if self.keys.insert(key.to_owned()) {
            let alike = archivist.record().index.alike(key);
            for held_as in alike {
                // The record was made on a disk that takes longer names.
                if too_long(&archivist.content.resolve(&held_as)?).is_some() {
                    continue;
                }
                let place = archivist.content.place(&held_as)?;
                let number = self.apart.number_of(&place).map_err(told)?;
                self.held.insert(number, held_as);
            }
        }
        let number = self.apart.number_of(place).map_err(told)?;
        let held = self.held.get(&number);
        if let Some(held_as) = held {
            xynolog_logging::info(
                "A file is refused where a resource holds one by another name",
                json!({ "component": "archivist", "storageUri": uri, "heldAs": held_as }),
            );
        }
        Ok(held.is_some())
    }
}

/// The refusal of a file whose place the disk would not tell from another's.
fn untold(uri: &str, why: &std::io::Error) -> String {
    format!("cannot tell whether another file is at {uri}: {why}")
}

/// A file at its place in the working tree, not yet in the record.
pub struct Put {
    file: SentFile,
    /// Whether it was put there: a file of its bytes may have been.
    new: bool,
}

/// An addition whose file is at its place, not yet in the record.
pub struct Placed {
    put: Put,
    representation: Representation,
    instrument: Option<Vec<Instrument>>,
}

impl Placed {
    /// Record it as one of `resource_id`'s representations, added by `user`,
    /// and answer the representation as the view shows it: what it was made with
    /// is the event's to say, and not its payload's.
    pub async fn record(
        self,
        archivist: &Archivist,
        user: &str,
        resource_id: &str,
    ) -> Result<Representation, Unaddable> {
        archivist
            .content
            .register(&self.put.file.uri, Some(&self.put.file.checksum))
            .await?;
        let Placed {
            representation,
            instrument,
            ..
        } = self;
        let payload = RepresentationAddedPayload { representation };
        archivist.append(vec![recorded::<YieldRepresentationAdded>(
            Some(resource_id),
            user,
            instrument.as_deref(),
            &payload,
        )])?;
        Ok(Representation {
            instrument,
            ..payload.representation
        })
    }
}

/// The files of an upload at their places, not yet in the record.
#[derive(Default)]
pub struct Brought {
    /// The display's, unless an earlier attempt recorded it.
    display: Option<Put>,
    pub further: Vec<Placed>,
}

impl Brought {
    /// Take out of the working tree those that were put there, for an upload
    /// that is refused after all, and that has had the tree's files alone since
    /// before the first was.
    pub async fn take_back(&self, archivist: &Archivist) {
        let further = self.further.iter().map(|placed| &placed.put);
        for put in self.display.iter().chain(further).filter(|put| put.new) {
            let SentFile { uri, checksum, .. } = &put.file;
            if let Err(why) = archivist.content.take_back(uri, checksum).await {
                xynolog_logging::warn(
                    "A refused upload's file was not taken out of the working tree",
                    json!({ "component": "archivist", "error": why }),
                );
            }
        }
    }

    async fn put(
        &mut self,
        archivist: &Archivist,
        display: Option<SentFile>,
        additions: Vec<Addition>,
    ) -> Result<(), Unaddable> {
        if let Some(display) = display {
            self.display = Some(display.put(archivist).await?);
        }
        for Addition {
            file,
            representation,
            instrument,
        } in additions
        {
            let put = file.put(archivist).await?;
            self.further.push(Placed {
                put,
                representation,
                instrument,
            });
        }
        Ok(())
    }
}

/// Put the files an upload brings at their places, before anything is recorded,
/// or refuse them and leave none there. The display is not put when `is_made`:
/// an earlier attempt recorded the resource, whose view is `view`. Nor are the
/// further files the resource holds. The caller has the working tree's files
/// alone when there are further files.
pub async fn bring(
    archivist: &Archivist,
    is_made: bool,
    view: Option<&Object>,
    display: SentFile,
    additions: Vec<Addition>,
) -> Result<Brought, Unaddable> {
    let mut brought = Brought::default();
    if is_made && additions.is_empty() {
        return Ok(brought);
    }
    let mut places = Places::default();
    if is_made {
        tokio::task::block_in_place(|| places.have_room_for(&display.uri, &display.place))?;
    } else {
        display.refuse_if_taken(archivist, &mut places).await?;
    }
    let additions = to_put(archivist, &mut places, view, &display.checksum, additions).await?;
    let display = (!is_made).then_some(display);
    if let Err(why) = brought.put(archivist, display, additions).await {
        brought.take_back(archivist).await;
        return Err(why);
    }
    Ok(brought)
}

/// Those of `additions` whose bytes the resource will not hold by the time they
/// would be recorded, each of which has a place of its own beside those in
/// `places`. `view` is the resource's view, when an earlier attempt recorded it,
/// and `shown` the checksum of the display the upload brings.
async fn to_put(
    archivist: &Archivist,
    places: &mut Places,
    view: Option<&Object>,
    shown: &str,
    additions: Vec<Addition>,
) -> Result<Vec<Addition>, Unaddable> {
    let mut held: HashSet<String> = match view {
        Some(view) => representations(view)
            .filter_map(|held| text(held, "checksum"))
            .map(str::to_owned)
            .collect(),
        None => HashSet::from([shown.to_owned()]),
    };
    let mut to_put = Vec::new();
    for addition in additions {
        if held.insert(addition.file.checksum.clone()) {
            addition.file.refuse_if_taken(archivist, places).await?;
            to_put.push(addition);
        }
    }
    Ok(to_put)
}

/// Add a file to `resource_id`, whose view is `view`, for `user`, and answer
/// the representation the resource holds of it: the one recorded now, or the
/// one that held its bytes already, when nothing is stored or recorded. The
/// caller holds the resource since before the view was read, and the place, so
/// neither is given another file meanwhile, and shares the working tree's
/// files.
pub async fn add(
    archivist: &Archivist,
    user: &str,
    resource_id: &str,
    view: &Object,
    addition: Addition,
) -> Result<Representation, Unaddable> {
    let Addition {
        file,
        representation,
        instrument,
    } = addition;
    if let Some(held) = representation_of(view, &file.checksum) {
        return Ok(read_as(
            Value::Object(held.clone()),
            "a recorded representation",
        )?);
    }
    file.refuse_if_taken(archivist, &mut Places::default())
        .await?;
    let put = file.put(archivist).await?;
    let placed = Placed {
        put,
        representation,
        instrument,
    };
    placed.record(archivist, user, resource_id).await
}
