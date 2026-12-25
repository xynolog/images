//! A resource's files beside its display: what one may be, where it may be,
//! and adding it.

use crate::archivist::{
    Archivist, Refusal, read_as, recorded, representation_of, representations, text,
};
use crate::content::{Stored, checksum};
use axum::body::Bytes;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use xynolog::channels::YieldRepresentationAdded;
use xynolog::media_types::{base_media_type, capabilities_of};
use xynolog::types::{Instrument, Representation, RepresentationAddedPayload};
use xynolog_archivist_record::Object;
use xynolog_archivist_record::names::{Apart, Place, too_long};

/// A file to add to a resource, checked as far as it can be without the
/// resource.
pub struct Addition {
    uri: String,
    place: Place,
    /// The representation it will be, its checksum and its size among what it
    /// says.
    representation: Representation,
    /// What it says it was made with.
    instrument: Option<Vec<Instrument>>,
    checksum: String,
    bytes: Bytes,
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
            uri: uri.to_owned(),
            place,
            representation: read_as(representation, "an added file")?,
            instrument,
            checksum,
            bytes,
        })
    }

    /// Where in the working tree it goes.
    pub fn place(&self) -> &Place {
        &self.place
    }

    /// Refuse it when another file is at its place, by whatever name, or in the
    /// way of it: one the record holds, though it is gone, one of the working
    /// tree's whose bytes are not these, or one of `places`, which its own then
    /// joins.
    async fn refuse_if_taken(
        &self,
        archivist: &Archivist,
        places: &mut Places,
    ) -> Result<(), Unaddable> {
        // Which names are one is asked last: where the disk cannot be asked, a
        // file seen to be there is still refused for its place.
        let taken = self.is_held_by_this_name(archivist)?
            || archivist
                .content
                .holds_other_than(&self.uri, &self.checksum)
                .await?
            || tokio::task::block_in_place(|| {
                Ok::<_, Unaddable>(
                    !places.have_room_for(&self.uri, &self.place)?
                        || places.are_held_at(archivist, self)?,
                )
            })?;
        match taken {
            true => Err(Unaddable::Taken(self.uri.clone())),
            false => Ok(()),
        }
    }

    fn is_held_by_this_name(&self, archivist: &Archivist) -> Result<bool, Unaddable> {
        Ok(archivist.record().index.resolve(&self.uri)?.is_some())
    }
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
    fn have_room_for(&mut self, uri: &str, place: &Place) -> Result<bool, Unaddable> {
        let answer = self.apart.has_room_for(place);
        Ok(answer.map_err(|why| untold(uri, &why))?)
    }

    /// Whether the record holds a file at the place of `addition`.
    fn are_held_at(
        &mut self,
        archivist: &Archivist,
        addition: &Addition,
    ) -> Result<bool, Unaddable> {
        let told = |why: std::io::Error| untold(&addition.uri, &why);
        let key = addition.place.key();
        if self.keys.insert(key.to_owned()) {
            let alike = archivist.record().index.alike(key);
            for uri in alike {
                // The record was made on a disk that takes longer names.
                if too_long(&archivist.content.resolve(&uri)?).is_some() {
                    continue;
                }
                let place = archivist.content.place(&uri)?;
                let number = self.apart.number_of(&place).map_err(told)?;
                self.held.insert(number, uri);
            }
        }
        let number = self.apart.number_of(&addition.place).map_err(told)?;
        let held = self.held.get(&number);
        if let Some(uri) = held {
            xynolog_logging::info(
                "A file is not added where a resource holds one by another name",
                json!({ "component": "archivist", "storageUri": addition.uri, "heldAs": uri }),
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
    addition: Addition,
    /// Whether it was put there: a file of its bytes may have been.
    new: bool,
}

impl Put {
    /// Put `addition` at its place, where nothing but a file of its bytes may
    /// be.
    async fn at_its_place(archivist: &Archivist, addition: Addition) -> Result<Put, Unaddable> {
        let stored = archivist
            .content
            .store_new(&addition.uri, &addition.bytes, &addition.checksum)
            .await?;
        let new = match stored {
            Stored::New => true,
            Stored::There => false,
            Stored::Barred => return Err(Unaddable::Taken(addition.uri)),
        };
        Ok(Put { addition, new })
    }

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
            .register(&self.addition.uri, Some(&self.addition.checksum))
            .await?;
        let Addition {
            representation,
            instrument,
            ..
        } = self.addition;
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

/// Take out of the working tree the files `put` there for an upload that is
/// refused after all, and that has had the tree's files alone since before the
/// first was.
pub async fn take_back(archivist: &Archivist, put: &[Put]) {
    for file in put.iter().filter(|file| file.new) {
        if let Err(why) = archivist.content.take_back(&file.addition.uri).await {
            xynolog_logging::warn(
                "A refused upload's file stays in the working tree",
                json!({ "component": "archivist", "error": why }),
            );
        }
    }
}

/// The display an upload brings.
pub struct Shown<'a> {
    pub uri: &'a str,
    pub place: &'a Place,
    pub checksum: &'a str,
}

/// Put the files an upload brings beside its display at their places, before
/// the display is stored or anything is recorded, or refuse them and leave
/// none there. Those the resource holds are not among the ones answered. The
/// caller has the working tree's files alone when there are any to put.
pub async fn put_beside(
    archivist: &Archivist,
    view: Option<&Object>,
    shown: Shown<'_>,
    additions: Vec<Addition>,
) -> Result<Vec<Put>, Unaddable> {
    if additions.is_empty() {
        return Ok(Vec::new());
    }
    let mut put = Vec::new();
    for addition in to_put(archivist, view, shown, additions).await? {
        match Put::at_its_place(archivist, addition).await {
            Ok(file) => put.push(file),
            Err(why) => {
                take_back(archivist, &put).await;
                return Err(why);
            }
        }
    }
    Ok(put)
}

/// Those of `additions` whose bytes the resource will not hold by the time they
/// would be recorded, each of which has a place of its own. `view` is the
/// resource's view, when an earlier attempt recorded it.
async fn to_put(
    archivist: &Archivist,
    view: Option<&Object>,
    shown: Shown<'_>,
    additions: Vec<Addition>,
) -> Result<Vec<Addition>, Unaddable> {
    let mut held: HashSet<String> = match view {
        Some(view) => representations(view)
            .filter_map(|held| text(held, "checksum"))
            .map(str::to_owned)
            .collect(),
        None => HashSet::from([shown.checksum.to_owned()]),
    };
    let mut places = Places::default();
    tokio::task::block_in_place(|| places.have_room_for(shown.uri, shown.place))?;
    let mut to_put = Vec::new();
    for addition in additions {
        if held.insert(addition.checksum.clone()) {
            addition.refuse_if_taken(archivist, &mut places).await?;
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
    if let Some(held) = representation_of(view, &addition.checksum) {
        return Ok(read_as(
            Value::Object(held.clone()),
            "a recorded representation",
        )?);
    }
    addition
        .refuse_if_taken(archivist, &mut Places::default())
        .await?;
    Put::at_its_place(archivist, addition)
        .await?
        .record(archivist, user, resource_id)
        .await
}
