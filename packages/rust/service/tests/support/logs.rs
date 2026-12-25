//! The logs of the record, by name.

use xynolog::types::ResourceId;
use xynolog_core::streams::StreamName;

/// The log of the resource `id`.
pub fn log_of_resource(id: &str) -> StreamName {
    StreamName::Resource(ResourceId::new(id).expect("a resource's id"))
}
