// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Starts of a box over scratch files, one image after another. Every address and key here is
//! invented.

use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::PathBuf;

use tern_core::prefs::{Refusal, VERSION, VERSION_KEY, Value};
use tern_core::settings::Settings;

use super::*;

const DEFAULTS: &str = "player.audio_language=ger,eng\nradarr.url=http://arr.example:7878\n";
const KEYS: &str = "library.tmdb_key=invented-one\nradarr.api_key=invented-two\n";
const SEED: &str = "# The image's media sources, from the build.\n\n[films]\ntype=nfs\n\
                    host=nas.example\npath=/srv/films\n\n[tv]\ntype=smb\nhost=files.example\n\
                    path=media/tv\n";

/// What an image brings: its defaults, its keys, its sources.
type Image = (&'static str, &'static str, Option<&'static str>);
const PERSONAL: Image = (DEFAULTS, KEYS, Some(SEED));
const GENERIC: Image = ("", "", None);

struct TheBox {
    dir: PathBuf,
}

impl TheBox {
    fn new(line: u32) -> TheBox {
        let base = std::fs::canonicalize(std::env::temp_dir()).expect("the temp dir");
        let dir = base.join(format!("tern-start-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("a scratch dir");
        TheBox { dir }
    }

    fn store(&self) -> PathBuf {
        self.dir.join("tern-shell").join("settings.conf")
    }

    fn sources(&self) -> SourcesConfig {
        SourcesConfig {
            conf: self.dir.join("tern-sources.conf"),
            seed: self.dir.join("seed.conf"),
            secrets: self.dir.join("tern-sources.secrets"),
            errors: self.dir.join("errors"),
            mountinfo: self.dir.join("mountinfo"),
            root: PathBuf::from("/storage/network"),
        }
    }

    /// The program's start with `image`.
    fn start(&self, image: Image) -> Prefs {
        let parse = |text: &str| Store::parse(text.as_bytes()).0;
        let sources = self.sources();
        let _ = std::fs::remove_file(&sources.seed);
        if let Some(seed) = image.2 {
            std::fs::write(&sources.seed, seed).expect("written");
        }
        let own = Own::load(&self.store());
        let base = Settings::default();
        let (prefs, _) = Prefs::new(base, &|_| None, parse(image.0), own.store.clone());
        let mut prefs = prefs.with_keys(parse(image.1));
        put_in_order(&mut prefs, &own, &self.store(), &sources);
        prefs
    }

    /// Both files: their text, and which files they are (each write makes a new one).
    fn files(&self) -> [Option<(String, u64)>; 2] {
        [self.store(), self.sources().conf].map(|p| {
            let node = std::fs::metadata(&p).ok()?.ino();
            Some((std::fs::read_to_string(&p).ok()?, node))
        })
    }

    fn write(&self, text: &str, mode: u32) {
        store::save_with_mode(&self.store(), text.as_bytes(), mode).expect("written");
    }

    fn mode(&self) -> u32 {
        let about = std::fs::metadata(self.store()).expect("there");
        about.permissions().mode() & 0o777
    }
}

impl Drop for TheBox {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn a_box_keeps_what_its_first_image_gave_it() {
    let b = TheBox::new(line!());
    let first = b.start(PERSONAL);
    assert!(!first.setup_done(), "a new box, its setup to do");
    assert_eq!(b.mode(), 0o600);
    let was = b.files();
    let (own, _) = was[0].clone().expect("a store");
    for line in DEFAULTS.lines().chain(KEYS.lines()) {
        assert!(own.lines().any(|l| l == line), "{line}");
    }
    // the sources as they were, line for line
    assert_eq!(was[1].as_ref().map(|f| f.0.as_str()), Some(SEED));
    let folders = b.sources().folders().expect("read");
    assert_eq!(folders.len(), 2);

    // a generic image, one with other values, the first again: nothing is even written
    let other: Image = (
        "player.audio_language=fra\nradarr.url=http://other.example\n",
        "library.tmdb_key=another\nradarr.api_key=another\n",
        Some("[else]\ntype=nfs\nhost=else.example\npath=/e\n"),
    );
    for image in [GENERIC, other, PERSONAL, GENERIC] {
        let now = b.start(image);
        assert_eq!(b.files(), was);
        assert_eq!(now.library(), first.library());
        assert_eq!((now.arr(), now.settings()), (first.arr(), first.settings()));
        assert!(!now.setup_done());
        assert_eq!(b.sources().folders().expect("read"), folders);
    }
    // and a backup has it all
    let kept = first.store_to_back_up();
    assert_eq!(kept.get("library.tmdb_key"), Some("invented-one"));
    assert!(b.sources().own().expect("read").is_some());
}

#[test]
fn a_box_in_use_gets_what_it_lacks_and_keeps_what_it_has() {
    let b = TheBox::new(line!());
    // as an older Tern left it: readable by all, no number, a line nothing uses any more
    let own = "# mine\nradarr.url=http://mine.example\nsetup.done=on\nlibrary.tmdb_key=\n\
               some.old_setting=1\nui.glass_frost=30\n";
    b.write(own, 0o644);
    // an empty list is the user's
    std::fs::write(b.sources().conf, "").expect("written");
    let p = b.start(PERSONAL);
    assert!(p.setup_done());
    let text = std::fs::read_to_string(b.store()).expect("read");
    assert_eq!(
        text,
        format!(
            "# mine\nradarr.url=http://mine.example\nsetup.done=on\nlibrary.tmdb_key=\n\
             ui.glass_frost=30\n{VERSION_KEY}={VERSION}\nplayer.audio_language=ger,eng\n\
             radarr.api_key=invented-two\n"
        )
    );
    assert_eq!((b.mode(), p.library().tmdb_key), (0o600, None));
    assert!(b.sources().folders().expect("read").is_empty());

    // nothing to change but the mode: the same file
    let text = b.files();
    let open = std::fs::Permissions::from_mode(0o644);
    std::fs::set_permissions(b.store(), open).expect("set");
    b.start(GENERIC);
    assert_eq!((b.files(), b.mode()), (text, 0o600));
}

#[test]
fn a_card_that_refuses_the_write_leaves_the_old_store() {
    for own in [None, Some("setup.done=on\nsome.old_setting=1\n")] {
        let b = TheBox::new(line!());
        if let Some(own) = own {
            b.write(own, 0o600);
        }
        let was = b.files();
        // a folder where the new file is to be written
        let in_the_way = b.dir.join("tern-shell").join("settings.conf.tmp");
        std::fs::create_dir_all(in_the_way.join("deep")).expect("made");
        let p = b.start(PERSONAL);
        // the values count all the same, and the box doesn't look set up at the next start
        assert_eq!(p.library().tmdb_key.as_deref(), Some("invented-one"));
        assert_eq!(p.store().get("some.old_setting"), None);
        assert_eq!(b.files(), was, "neither the store nor a list of sources");
        std::fs::remove_dir_all(&in_the_way).expect("removed");
        let p = b.start(PERSONAL);
        assert_eq!(p.setup_done(), own.is_some());
        assert!(b.files().iter().all(Option::is_some));
    }
}

#[test]
fn a_store_that_can_t_be_read_is_left_alone() {
    let b = TheBox::new(line!());
    let zeros = [0u8; 700];
    std::fs::create_dir_all(b.dir.join("tern-shell")).expect("made");
    std::fs::write(b.store(), zeros).expect("written");
    let mut p = b.start(PERSONAL);
    assert_eq!(std::fs::read(b.store()).expect("read"), zeros);
    assert_eq!(b.files()[1], None);
    // the image's values count meanwhile
    assert_eq!(p.library().tmdb_key.as_deref(), Some("invented-one"));
    let set: Result<bool, Refusal> = p.set("ui.glass_blur", &Value::Switch(false));
    assert_eq!(set, Ok(true));
}
