// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The folder browser's listings, through the browse API (ADR-0011, point 2: the core lists,
//! read-only; the UI never opens a folder itself). Each folder the browser opens is asked
//! under an id of its own; the answer is handed back with the folder it was for. A time-out
//! is shown as such, and the late result that may follow it is dropped: the folder shows the
//! time-out, and OK asks again.

use std::collections::HashMap;
use std::path::PathBuf;

use tern_api::Request;
use tern_api::browse::{BrowseRequest, ListError, ListId, Listing};

#[derive(Debug, Default)]
pub struct Folders {
    next_id: u64,
    asked: HashMap<ListId, PathBuf>,
    requests: Vec<Request>,
}

impl Folders {
    pub fn new() -> Folders {
        Folders {
            next_id: 1,
            ..Folders::default()
        }
    }

    /// A folder opened in the browser: list it.
    pub fn browse(&mut self, dir: PathBuf) {
        let id = ListId(self.next_id);
        self.next_id += 1;
        self.asked.insert(id, dir.clone());
        self.requests.push(BrowseRequest::List { id, dir }.into());
    }

    /// The requests to send.
    pub fn take_requests(&mut self) -> Vec<Request> {
        std::mem::take(&mut self.requests)
    }

    /// An answer of the core's: the folder it was for, and the listing (none: not one of
    /// ours, or answered already).
    pub fn on_listed(
        &mut self,
        id: ListId,
        listing: Result<Listing, ListError>,
    ) -> Option<(PathBuf, Result<Listing, ListError>)> {
        let dir = self.asked.remove(&id)?;
        Some((dir, listing))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    use std::path::Path;

    use tern_api::CoreEvent;
    use tern_api::browse::{BrowseEvent, EntryKind};
    use tern_api::fake::FakeCore;

    #[test]
    fn a_folder_is_listed_once_and_its_answer_names_it() {
        let mut fake = FakeCore::new();
        let mut f = Folders::new();
        f.browse(PathBuf::from("/var/media/drive/Film"));
        for r in f.take_requests() {
            fake.send(r);
        }
        assert_eq!(
            fake.waiting(),
            vec![Path::new("/var/media/drive/Film").to_path_buf()]
        );
        let ev = fake.answer(&[("film.mkv", EntryKind::Video)]);
        let [CoreEvent::Browse(BrowseEvent::Listed { id, listing, .. })] = &ev[..] else {
            panic!("{ev:?}");
        };
        let got = f.on_listed(*id, listing.clone());
        assert_eq!(
            got.map(|(d, l)| (d, l.map(|l| l.len()))),
            Some((PathBuf::from("/var/media/drive/Film"), Ok(1)))
        );
        // answered: a second answer under the id (a late one after a time-out) is dropped
        assert!(f.on_listed(*id, Ok(Listing::default())).is_none());
        assert!(f.on_listed(ListId(999), Ok(Listing::default())).is_none());
    }
}
