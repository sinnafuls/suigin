//! A place list as a JSON file, to move it between PCs or edit it by hand:
//!
//! ```json
//! { "version": 1, "wrap": false,
//!   "places": [ { "place": 1818, "server": "<server ID>", "done": false } ] }
//! ```
//!
//! `wrap`, `server` and `done` may be left out. Private servers are not part of
//! the file: their join codes are secrets. Nothing here does I/O.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::schedule::{PlaceEntry, PlaceList};
use crate::{JobId, JoinTarget, PlaceId};

const VERSION: u64 = 1;

/// More than this is a mistake, not a list.
pub const MOST_PLACES: usize = 1000;

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Entry {
    place: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    server: Option<Uuid>,
    #[serde(default)]
    done: bool,
}

#[derive(Deserialize)]
struct File {
    version: u64,
    #[serde(default)]
    wrap: bool,
    places: Vec<Value>,
}

#[derive(Serialize)]
struct Written {
    version: u64,
    wrap: bool,
    places: Vec<Entry>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ReadList {
    pub places: Vec<PlaceEntry>,
    pub wrap: bool,
    /// Entries left out, counted from 1. They are not quoted.
    pub bad: Vec<usize>,
}

/// Reads a whole file. Entries that are wrong are reported and left out; a file
/// that is wrong as a whole gives nothing.
pub fn read(text: &str) -> Result<ReadList, &'static str> {
    let file: File = serde_json::from_str(text.trim_start_matches('\u{feff}'))
        .map_err(|_| "That is not a place list file.")?;
    if file.version != VERSION {
        return Err("That place list file is of a version this program does not read.");
    }
    if file.places.len() > MOST_PLACES {
        return Err("A place list file holds at most 1000 places.");
    }
    let (mut places, mut bad) = (Vec::new(), Vec::new());
    for (at, value) in file.places.into_iter().enumerate() {
        match serde_json::from_value::<Entry>(value) {
            Ok(entry) if entry.place > 0 => places.push(PlaceEntry {
                target: target(PlaceId(entry.place), entry.server),
                done: entry.done,
            }),
            _ => bad.push(at + 1),
        }
    }
    Ok(ReadList {
        places,
        wrap: file.wrap,
        bad,
    })
}

fn target(place: PlaceId, server: Option<Uuid>) -> JoinTarget {
    match server {
        Some(job) => JoinTarget::Server {
            place,
            job: JobId(job),
        },
        None => JoinTarget::Place { place },
    }
}

/// The file for a list, and how many places could not be written to it.
pub fn write(list: &PlaceList) -> (String, usize) {
    let mut places = Vec::new();
    for entry in &list.places {
        let (place, server) = match entry.target {
            JoinTarget::Place { place } => (place, None),
            JoinTarget::Server { place, job } => (place, Some(job.0)),
            JoinTarget::PrivateServer { .. } | JoinTarget::FollowUser { .. } => continue,
        };
        places.push(Entry {
            place: place.0,
            server,
            done: entry.done,
        });
    }
    let left_out = list.places.len() - places.len();
    let file = Written {
        version: VERSION,
        wrap: list.wrap,
        places,
    };
    // Numbers, booleans and IDs cannot fail to serialise.
    let text = serde_json::to_string_pretty(&file).unwrap_or_default();
    (text, left_out)
}

#[cfg(test)]
#[path = "place_file_tests.rs"]
mod tests;
