//! Place lists in and out of JSON files. The vault stays the source of truth:
//! a file is read whole and checked before anything changes, and only adds.

use std::io::Read;
use std::path::Path;

use ram_core::ApiError;
use ram_core::place_file::{self, ReadList};
use ram_core::schedule::{ListOwner, PlaceList};

use crate::{Engine, EngineError};

const LARGEST_FILE: u64 = 1 << 20;

/// What an import did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlacesImported {
    pub added: usize,
    /// Entries of the file that were left out, counted from 1.
    pub bad: Vec<usize>,
}

fn refused(why: &'static str) -> EngineError {
    ApiError::InvalidInput(why).into()
}

impl Engine {
    /// Adds the places of a file to the end of a list. The file's wrap setting
    /// is taken only by a list that was empty.
    pub async fn import_places(
        &self,
        owner: &ListOwner,
        file: &Path,
    ) -> Result<PlacesImported, EngineError> {
        let file = file.to_owned();
        let text = tokio::task::spawn_blocking(move || {
            let mut text = String::new();
            std::fs::File::open(file)?
                .take(LARGEST_FILE + 1)
                .read_to_string(&mut text)?;
            Ok::<_, std::io::Error>(text)
        })
        .await
        .map_err(|_| EngineError::TaskFailed)?
        .map_err(|_| refused("The file could not be read."))?;
        if text.len() as u64 > LARGEST_FILE {
            return Err(refused("That file is too large for a place list."));
        }
        let ReadList { places, wrap, bad } = place_file::read(&text).map_err(refused)?;
        let added = places.len();
        if added > 0 {
            self.change(|data| {
                let list = data.schedules.list_mut(owner);
                if list.places.is_empty() {
                    list.wrap = wrap;
                }
                list.places.extend(places);
            })
            .await?;
        }
        Ok(PlacesImported { added, bad })
    }

    /// Writes a list to a file and returns how many private servers were left
    /// out of it.
    pub async fn export_places(
        &self,
        owner: &ListOwner,
        file: &Path,
    ) -> Result<usize, EngineError> {
        let list = self.schedules()?.list(owner).cloned();
        let list = list.unwrap_or_else(|| PlaceList::new(owner.clone()));
        let (text, left_out) = place_file::write(&list);
        let file = file.to_owned();
        tokio::task::spawn_blocking(move || {
            // Written beside and renamed, so that a failure keeps the old file.
            let mut beside = file.clone().into_os_string();
            beside.push(".tmp");
            std::fs::write(&beside, text)?;
            std::fs::rename(&beside, &file).inspect_err(|_| {
                let _ = std::fs::remove_file(&beside);
            })
        })
        .await
        .map_err(|_| EngineError::TaskFailed)?
        .map_err(|_| refused("The file could not be written."))?;
        Ok(left_out)
    }
}
