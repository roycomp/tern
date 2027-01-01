// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The keeper over scratch files: the list read and written as the helper has it, the
//! seed's first change, the checks, the passwords never given back, the files' modes, the
//! states. Every host and password here is invented.

use super::*;
use std::cell::RefCell;
use std::os::unix::fs::PermissionsExt;
use tern_api::sources::SourcesId;

thread_local! {
    /// What the keeper logged on this thread.
    pub(super) static SAID: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

/// An obviously invented password, the one string no answer, `Debug` or log may hold.
const PASSWORD: &str = "Invented-Pass-Word 42";

/// A keeper over scratch files, for the shell's tests: the box's list `conf`, the sources'
/// folders under `root`; the files removed on drop.
pub(crate) struct Files(PathBuf);

impl Files {
    pub(crate) fn new(line: u32, conf: &str, root: &str) -> (Files, SourcesKeeper) {
        let dir =
            std::env::temp_dir().join(format!("tern-sources-shell-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("scratch");
        std::fs::write(dir.join("sources.conf"), conf).expect("written");
        let files = Files(dir);
        let keeper = SourcesKeeper::new(files.config(root));
        (files, keeper)
    }

    /// Where they are, the sources' folders under `root`.
    pub(crate) fn config(&self, root: &str) -> SourcesConfig {
        let dir = &self.0;
        SourcesConfig {
            conf: dir.join("sources.conf"),
            seed: dir.join("seed.conf"),
            secrets: dir.join("sources.secrets"),
            errors: dir.join("errors"),
            mountinfo: dir.join("mountinfo"),
            root: PathBuf::from(root),
        }
    }

    /// What the system has mounted (`/proc/self/mountinfo`'s text).
    pub(crate) fn mounts(&self, text: &str) {
        std::fs::write(self.0.join("mountinfo"), text).expect("written");
    }

    /// The file the list is in: another after each write.
    pub(crate) fn conf_file(&self) -> u64 {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(self.0.join("sources.conf")).map_or(0, |m| m.ino())
    }

    /// The box's list now.
    pub(crate) fn conf(&self) -> Option<String> {
        std::fs::read_to_string(self.0.join("sources.conf")).ok()
    }
}

impl Drop for Files {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

struct Scratch {
    dir: PathBuf,
    keeper: SourcesKeeper,
    ids: u64,
}

impl Scratch {
    fn new(line: u32) -> Scratch {
        let dir =
            std::env::temp_dir().join(format!("tern-sources-test-{}-{line}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("config")).expect("scratch");
        std::fs::create_dir_all(dir.join("image")).expect("scratch");
        std::fs::create_dir_all(dir.join("run")).expect("scratch");
        let cfg = SourcesConfig {
            conf: dir.join("config/tern-sources.conf"),
            seed: dir.join("image/sources.conf"),
            secrets: dir.join("config/tern-sources.secrets"),
            errors: dir.join("run/errors"),
            mountinfo: dir.join("run/mountinfo"),
            root: PathBuf::from("/storage/network"),
        };
        SAID.with(|s| s.borrow_mut().clear());
        Scratch {
            dir,
            keeper: SourcesKeeper::new(cfg),
            ids: 0,
        }
    }

    fn put(&self, file: &str, text: &str) {
        std::fs::write(self.dir.join(file), text).expect("written");
    }

    fn read(&self, file: &str) -> Option<String> {
        std::fs::read_to_string(self.dir.join(file)).ok()
    }

    fn ask(&mut self, r: impl FnOnce(SourcesId) -> SourcesRequest) -> Answer {
        self.ids += 1;
        self.keeper.request(&r(SourcesId(self.ids)), &[])
    }

    fn ask_offline(&mut self, offline: &[PathBuf]) -> Vec<SourceInfo> {
        self.ids += 1;
        let a = self.keeper.request(
            &SourcesRequest::List {
                id: SourcesId(self.ids),
            },
            offline,
        );
        sources(&a).expect("a list")
    }

    fn list(&mut self) -> Vec<SourceInfo> {
        self.ask_offline(&[])
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

fn sources(a: &Answer) -> Result<Vec<SourceInfo>, SourcesError> {
    match a.events.first() {
        Some(SourcesEvent::Sources { sources, .. }) => sources.clone(),
        Some(SourcesEvent::Changed) | None => panic!("no answer: {a:?}"),
    }
}

fn name(n: &str) -> SourceName {
    SourceName::new(n).expect("valid")
}

fn smb(n: &str, user: Option<&str>, password: Option<&str>) -> SourceDraft {
    SourceDraft {
        name: name(n),
        kind: SourceKind::Smb,
        host: "nas.example.test".into(),
        path: "media/films".into(),
        user: user.map(String::from),
        password: password.map(SecretText::new),
    }
}

fn nfs(n: &str) -> SourceDraft {
    SourceDraft {
        name: name(n),
        kind: SourceKind::Nfs,
        host: "192.0.2.7".into(),
        path: "/srv/media".into(),
        user: None,
        password: None,
    }
}

const SEED: &str = "\
# the image's sources (TERN_MEDIA_MOUNT)
[films]
type=nfs
host=nas.example.test
path=/srv/films

[tv]
type=smb
host=files.example.test
path=media/tv
";

/// The helper's parser, line for line: comments, values trimmed, keys lower case, a
/// header without `]`, a key twice, lines outside a section; and every line written back as
/// it was.
#[test]
fn the_list_reads_as_the_helper_reads_it_and_writes_back_as_it_was() {
    let text = "; a comment\n\
                stray=line\n\
                [films]\n\
                type = nfs \n\
                host=  nas.example.test\n\
                path=/srv/films   \n\
                \n\
                [Bad Name]\n\
                type=nfs\n\
                [twice]\n\
                type=nfs\n\
                type=smb\n\
                [odd\n\
                host=x\n\
                [upper]\n\
                Type=nfs\n";
    let ini = Ini::parse(text, true);
    assert_eq!(ini.to_text(), text, "written back as read");
    assert!(ini.blocks[0].problem, "a line outside a section");
    let films = ini.first("films").expect("films");
    assert_eq!(films.get("type"), Some("nfs"));
    assert_eq!(films.get("host"), Some("nas.example.test"));
    assert_eq!(films.get("path"), Some("/srv/films"));
    assert!(!films.problem);
    assert!(ini.first("twice").expect("twice").problem);
    assert!(ini.first("upper").expect("upper").problem);
    assert!(
        ini.blocks
            .iter()
            .any(|b| b.name.is_none() && b.problem && b.lines[0] == "[odd")
    );
    // passwords exact: spaces count
    let secrets = Ini::parse("[tv]\npassword=  two spaces \n", false);
    assert_eq!(
        secrets.first("tv").and_then(|b| b.get("password")),
        Some("  two spaces ")
    );
    // CRLF taken, kept
    let crlf = "[a]\r\ntype=nfs\r\n";
    let ini = Ini::parse(crlf, true);
    assert_eq!(ini.first("a").and_then(|b| b.get("type")), Some("nfs"));
    assert_eq!(ini.to_text(), crlf);
    assert_eq!(Ini::parse("", true).to_text(), "");
}

/// A source added, changed and removed comes back as written: the canonical form, the
/// helper's keys only.
#[test]
fn a_source_round_trips_through_the_file() {
    let mut s = Scratch::new(line!());
    s.put("config/tern-sources.conf", "");
    assert!(s.list().is_empty());
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: smb("films", Some("viewer"), None),
    });
    assert_eq!(a.events.last(), Some(&SourcesEvent::Changed));
    assert_eq!(
        s.read("config/tern-sources.conf").as_deref(),
        Some("[films]\ntype=smb\nhost=nas.example.test\npath=media/films\nuser=viewer\n\n")
    );
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: nfs("b"),
    });
    let got = sources(&a).expect("listed");
    assert_eq!(got.len(), 2);
    assert_eq!(
        got[0],
        SourceInfo {
            name: name("films"),
            kind: SourceKind::Smb,
            host: "nas.example.test".into(),
            path: "media/films".into(),
            user: Some("viewer".into()),
            password_set: false,
            state: SourceState::Waiting,
            from_image: false,
        }
    );
    assert_eq!(
        (got[1].kind, got[1].host.as_str(), got[1].user.as_ref()),
        (SourceKind::Nfs, "192.0.2.7", None)
    );
    // changed in place: its section where it was
    let mut d = nfs("films");
    d.path = "export/films".into();
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("films"),
        draft: d,
    });
    assert!(sources(&a).is_ok());
    let text = s.read("config/tern-sources.conf").expect("there");
    assert!(text.starts_with("[films]\ntype=nfs\nhost=192.0.2.7\npath=export/films\n\n[b]"));
    // a name is fixed once made: nothing written
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("films"),
        draft: nfs("cinema"),
    });
    assert_eq!(sources(&a), Err(SourcesError::BadName));
    assert_eq!(
        s.read("config/tern-sources.conf").as_deref(),
        Some(text.as_str())
    );
    let a = s.ask(|id| SourcesRequest::Remove {
        id,
        name: name("films"),
    });
    assert_eq!(a.removed, Some(PathBuf::from("/storage/network/films")));
    assert_eq!(a.events.last(), Some(&SourcesEvent::Changed));
    assert_eq!(sources(&a).expect("removed").len(), 1);
}

/// What the helper would skip, the core refuses, and writes nothing.
#[test]
fn what_the_helper_skips_is_refused_and_nothing_written() {
    let mut s = Scratch::new(line!());
    s.put("image/sources.conf", SEED);
    let mut bad_host = nfs("x");
    bad_host.host = "nas example".into();
    let mut v6_smb = smb("x", None, None);
    v6_smb.host = "2001:db8::1".into();
    let mut bad_path = nfs("x");
    bad_path.path = "/srv/../etc".into();
    let mut comma = nfs("x");
    comma.path = "/srv/a,rw".into();
    let mut nfs_user = nfs("x");
    nfs_user.user = Some("viewer".into());
    let mut nfs_password = nfs("x");
    nfs_password.password = Some(SecretText::new(PASSWORD));
    for (draft, refusal) in [
        (bad_host, SourcesError::BadHost),
        (v6_smb, SourcesError::BadHost),
        (bad_path, SourcesError::BadPath),
        (comma, SourcesError::BadPath),
        (nfs_user, SourcesError::BadUser),
        (nfs_password, SourcesError::BadPassword),
        (smb("x", None, Some(PASSWORD)), SourcesError::BadPassword),
        (smb("x", Some("a\nb"), None), SourcesError::BadUser),
        (nfs("films"), SourcesError::Duplicate),
    ] {
        let a = s.ask(|id| SourcesRequest::Add { id, draft });
        assert_eq!(sources(&a), Err(refusal.clone()), "{refusal:?}");
        assert_eq!(a.events.len(), 1, "no Changed");
    }
    for (r, refusal) in [
        (
            SourcesRequest::Update {
                id: SourcesId(90),
                name: name("nothing"),
                draft: nfs("nothing"),
            },
            SourcesError::NoSuchSource,
        ),
        (
            SourcesRequest::Update {
                id: SourcesId(91),
                name: name("films"),
                draft: nfs("tv"),
            },
            SourcesError::BadName,
        ),
        (
            SourcesRequest::Remove {
                id: SourcesId(92),
                name: name("nothing"),
            },
            SourcesError::NoSuchSource,
        ),
    ] {
        let a = s.keeper.request(&r, &[]);
        assert_eq!(sources(&a), Err(refusal), "{r:?}");
        assert_eq!(a.removed, None);
    }
    assert_eq!(s.read("config/tern-sources.conf"), None, "nothing written");
    assert_eq!(s.read("config/tern-sources.secrets"), None);
}

/// The image's list until the first change, which writes it whole as the box's own; an
/// empty list of the box's own is its list (no going back to the seed).
#[test]
fn the_first_change_makes_the_seed_the_box_s_own() {
    let mut s = Scratch::new(line!());
    assert!(s.list().is_empty(), "neither file: no sources");
    s.put("image/sources.conf", SEED);
    let got = s.list();
    assert_eq!(got.len(), 2);
    assert!(got.iter().all(|i| i.from_image));
    assert_eq!(
        s.read("config/tern-sources.conf"),
        None,
        "a List writes nothing"
    );
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: nfs("music"),
    });
    let got = sources(&a).expect("added");
    assert_eq!(
        got.iter().map(|i| i.name.as_str()).collect::<Vec<_>>(),
        ["films", "tv", "music"]
    );
    assert!(got.iter().all(|i| !i.from_image));
    let own = s.read("config/tern-sources.conf").expect("written");
    assert!(
        own.starts_with(SEED),
        "the seed's lines as they were: {own}"
    );
    assert!(own.ends_with("\n[music]\ntype=nfs\nhost=192.0.2.7\npath=/srv/media\n\n"));
    assert_eq!(s.read("image/sources.conf").as_deref(), Some(SEED));
    // everything removed: an empty list, still the box's
    for n in ["films", "tv", "music"] {
        let a = s.ask(|id| SourcesRequest::Remove { id, name: name(n) });
        assert!(sources(&a).is_ok());
    }
    assert!(s.list().is_empty());
    assert!(s.read("config/tern-sources.conf").is_some());
}

/// A password is written (the file 0600, the list 0644, no temporary file left), told only
/// as set, kept through a change (another name refused), cleared, and gone with its source; no
/// answer, `Debug` or log line holds it.
#[test]
fn a_password_is_written_and_never_given_back() {
    let mut s = Scratch::new(line!());
    s.put("config/tern-sources.conf", "");
    let mut answers = Vec::new();
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: smb("tv", Some("viewer"), Some(PASSWORD)),
    });
    answers.push(format!("{a:?}"));
    let got = sources(&a).expect("added");
    assert!(got[0].password_set);
    assert_eq!(
        s.read("config/tern-sources.secrets").as_deref(),
        Some(format!("[tv]\npassword={PASSWORD}\n\n").as_str())
    );
    let mode = |f: &str| {
        std::fs::metadata(s.dir.join(f))
            .expect("there")
            .permissions()
            .mode()
            & 0o777
    };
    assert_eq!(mode("config/tern-sources.secrets"), 0o600);
    assert_eq!(mode("config/tern-sources.conf"), 0o644);
    let left: Vec<_> = std::fs::read_dir(s.dir.join("config"))
        .expect("listed")
        .flatten()
        .map(|e| e.file_name())
        .collect();
    assert_eq!(left.len(), 2, "no temporary file left: {left:?}");
    // changed without a password: kept
    let mut d = smb("tv", Some("viewer"), None);
    d.path = "media/tv".into();
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("tv"),
        draft: d,
    });
    answers.push(format!("{a:?}"));
    assert!(sources(&a).expect("changed")[0].password_set);
    // another name refused: the password where it was
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("tv"),
        draft: smb("shows", Some("viewer"), None),
    });
    answers.push(format!("{a:?}"));
    assert_eq!(sources(&a), Err(SourcesError::BadName));
    assert_eq!(
        s.read("config/tern-sources.secrets").as_deref(),
        Some(format!("[tv]\npassword={PASSWORD}\n\n").as_str())
    );
    // the user dropped (guest): the password goes
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("tv"),
        draft: smb("tv", None, None),
    });
    answers.push(format!("{a:?}"));
    assert!(!sources(&a).expect("guest")[0].password_set);
    assert_eq!(s.read("config/tern-sources.secrets").as_deref(), Some(""));
    // set again, then cleared with an empty one
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("tv"),
        draft: smb("tv", Some("viewer"), Some(PASSWORD)),
    });
    answers.push(format!("{a:?}"));
    assert!(sources(&a).expect("set")[0].password_set);
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("tv"),
        draft: smb("tv", Some("viewer"), Some("")),
    });
    answers.push(format!("{a:?}"));
    assert!(!sources(&a).expect("cleared")[0].password_set);
    // set, then removed with its source
    let a = s.ask(|id| SourcesRequest::Update {
        id,
        name: name("tv"),
        draft: smb("tv", Some("viewer"), Some(PASSWORD)),
    });
    answers.push(format!("{a:?}"));
    let a = s.ask(|id| SourcesRequest::Remove {
        id,
        name: name("tv"),
    });
    answers.push(format!("{a:?}"));
    assert_eq!(s.read("config/tern-sources.secrets").as_deref(), Some(""));
    let said = SAID.with(|l| l.borrow().clone());
    assert!(!said.is_empty(), "the changes are logged");
    for text in answers.iter().chain(&said) {
        for part in ["Invented", "Pass-Word", "Word 42"] {
            assert!(!text.contains(part), "{part} in {text}");
        }
    }
}

/// A kept password stays with its server and user: an update that moves the host (or the
/// user) and gives no password clears it; one in another case, or with a new path, keeps it;
/// one that gives a password sets it on the new host.
#[test]
fn a_kept_password_is_cleared_when_the_host_or_the_user_changes() {
    let mut s = Scratch::new(line!());
    s.put("config/tern-sources.conf", "");
    let update = |s: &mut Scratch, d: SourceDraft| {
        let a = s.ask(|id| SourcesRequest::Update {
            id,
            name: name("tv"),
            draft: d,
        });
        sources(&a).expect("changed")[0].password_set
    };
    let drafted = |host: &str, user: &str, password: Option<&str>| {
        let mut d = smb("tv", Some(user), password);
        d.host = host.into();
        d
    };
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: drafted("nas.example.test", "viewer", Some(PASSWORD)),
    });
    assert!(sources(&a).expect("added")[0].password_set);
    let mut d = drafted("NAS.example.test", "viewer", None);
    d.path = "media/tv".into();
    assert!(update(&mut s, d), "the same host in another case: kept");
    assert!(
        !update(&mut s, drafted("other.example.test", "viewer", None)),
        "another host: cleared"
    );
    assert_eq!(s.read("config/tern-sources.secrets").as_deref(), Some(""));
    assert!(update(
        &mut s,
        drafted("other.example.test", "viewer", Some(PASSWORD))
    ));
    assert!(
        !update(&mut s, drafted("other.example.test", "someone", None)),
        "another user: cleared"
    );
    assert!(update(
        &mut s,
        drafted("192.0.2.40", "someone", Some(PASSWORD))
    ));
    assert_eq!(
        s.read("config/tern-sources.secrets").as_deref(),
        Some(format!("[tv]\npassword={PASSWORD}\n\n").as_str())
    );
}

/// Other sources' passwords and the list's own lines survive a change of another.
#[test]
fn other_passwords_and_lines_are_kept() {
    let mut s = Scratch::new(line!());
    s.put(
        "config/tern-sources.conf",
        "# mine\n[a]\ntype=smb\nhost=a.example.test\npath=s\nuser=u\n",
    );
    s.put(
        "config/tern-sources.secrets",
        "# kept\n[a]\npassword= spaced \n",
    );
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: smb("b", Some("v"), Some(PASSWORD)),
    });
    let got = sources(&a).expect("added");
    assert!(got.iter().all(|i| i.password_set));
    assert_eq!(
        s.read("config/tern-sources.secrets").as_deref(),
        Some(format!("# kept\n[a]\npassword= spaced \n\n[b]\npassword={PASSWORD}\n\n").as_str())
    );
    assert!(
        s.read("config/tern-sources.conf")
            .expect("there")
            .starts_with("# mine\n[a]\ntype=smb\nhost=a.example.test\npath=s\nuser=u\n\n[b]\n")
    );
}

/// A write that fails refuses the request `Failed`, and the list stays as it was.
#[test]
fn a_write_that_fails_is_refused_failed() {
    let mut s = Scratch::new(line!());
    s.put("config/tern-sources.conf", SEED);
    // the list's place taken by a folder: not a regular file, never replaced
    std::fs::create_dir_all(s.dir.join("config/tern-sources.secrets")).expect("a folder");
    let a = s.ask(|id| SourcesRequest::Add {
        id,
        draft: smb("x", Some("v"), Some(PASSWORD)),
    });
    assert!(matches!(sources(&a), Err(SourcesError::Failed(_))), "{a:?}");
    assert_eq!(s.read("config/tern-sources.conf").as_deref(), Some(SEED));
}

/// The states: the helper's reason, the core's own check, mounted (not the automount
/// alone), not connected (no automount either, whatever a scan said), offline by the
/// library's last scan, else waiting.
#[test]
fn states_come_from_the_mounts_the_report_and_the_scans() {
    let mut s = Scratch::new(line!());
    s.put(
        "config/tern-sources.conf",
        "[films]\ntype=nfs\nhost=nas.example.test\npath=/srv/films\n\
         [tv]\ntype=smb\nhost=files.example.test\npath=media/tv\n\
         [music]\ntype=nfs\nhost=nas.example.test\npath=/srv/music\n\
         [skipped]\ntype=nfs\nhost=nas.example.test\npath=/srv/x\n\
         [odd]\ntype=nfs\nhost=nas.example.test\npath=/srv/x\ncolour=blue\n\
         [what]\ntype=ftp\nhost=nas.example.test\npath=/srv/x\nuser=u\n\
         [dup]\ntype=nfs\nhost=h\npath=p\n[dup]\ntype=nfs\nhost=h\npath=p\n\
         [Bad Name]\ntype=nfs\nhost=h\npath=p\n",
    );
    s.put(
        "run/mountinfo",
        "22 1 0:21 / /proc rw,nosuid - proc proc rw\n\
         40 30 0:40 / /storage/network/films rw,relatime shared:9 - autofs systemd-1 rw,fd=50\n\
         41 40 0:41 / /storage/network/films ro,nosuid - nfs4 nas.example.test:/srv/films ro\n\
         42 30 0:42 / /storage/network/tv rw,relatime - autofs systemd-1 rw,fd=51\n\
         43 30 0:43 / /storage/network/music rw,relatime - autofs systemd-1 rw,fd=52\n",
    );
    s.put(
        "run/errors",
        "-\tline 3: outside a section\nskipped\tthe host is not a DNS name or an address\n",
    );
    let got = s.ask_offline(&[PathBuf::from("/storage/network/music")]);
    let state = |n: &str| {
        got.iter()
            .find(|i| i.name.as_str() == n)
            .map(|i| i.state.clone())
    };
    assert_eq!(state("films"), Some(SourceState::Mounted));
    assert_eq!(
        state("tv"),
        Some(SourceState::Waiting),
        "the automount only"
    );
    assert_eq!(state("music"), Some(SourceState::Offline));
    assert_eq!(
        state("skipped"),
        Some(SourceState::Invalid(
            "the host is not a DNS name or an address".into()
        ))
    );
    assert_eq!(state("odd"), Some(SourceState::Invalid("key".into())));
    assert_eq!(state("what"), Some(SourceState::Invalid("type".into())));
    assert_eq!(
        got.iter()
            .find(|i| i.name.as_str() == "what")
            .map(|i| i.kind),
        Some(SourceKind::Smb),
        "a user: shown as SMB"
    );
    assert_eq!(state("dup"), Some(SourceState::Invalid("twice".into())));
    assert_eq!(
        got.iter().filter(|i| i.name.as_str() == "dup").count(),
        1,
        "listed once"
    );
    assert_eq!(state("Bad Name"), None, "a name it can't hold: left out");
    assert_eq!(got.len(), 7);
    assert!(s.keeper.not_connected().is_empty());
    // read again at each List: the mount and its automount gone, the helper's work undone
    s.put("run/mountinfo", "");
    let films = |list: Vec<SourceInfo>| {
        list.into_iter()
            .find(|i| i.name.as_str() == "films")
            .map(|i| i.state)
    };
    let nothing_there = s.ask_offline(&[PathBuf::from("/storage/network/films")]);
    assert_eq!(films(nothing_there), Some(SourceState::NotConnected));
    // those the helper would skip aren't waited for
    let names: Vec<String> = (s.keeper.not_connected().iter())
        .map(|n| n.as_str().to_string())
        .collect();
    assert_eq!(names, ["films", "tv", "music"]);
    // the mounts can't be read: nothing is claimed
    std::fs::remove_file(s.dir.join("run/mountinfo")).expect("removed");
    assert_eq!(films(s.list()), Some(SourceState::Waiting));
}

/// The list written again is the same, a new file (what the system watches for); the image's
/// list isn't made the box's.
#[test]
fn the_list_written_again_is_the_same_text_in_a_new_file() {
    use std::os::unix::fs::MetadataExt;
    let text = "# mine\n[films]\ntype=nfs\nhost=h\npath=p\n\n[odd\n";
    let s = Scratch::new(line!());
    s.put("image/sources.conf", text);
    s.keeper.write_again().expect("nothing to do");
    assert_eq!(s.read("config/tern-sources.conf"), None);
    s.put("config/tern-sources.conf", text);
    let file = || std::fs::metadata(s.dir.join("config/tern-sources.conf")).expect("there");
    let before = file().ino();
    s.keeper.write_again().expect("written");
    assert_eq!(s.read("config/tern-sources.conf").as_deref(), Some(text));
    assert_ne!(file().ino(), before);
}

#[test]
fn mountinfo_escapes_are_undone() {
    let m = mounts("40 30 0:40 / /storage/network/a\\040b rw - cifs //h/s ro\nnonsense\n");
    assert_eq!(
        m,
        [(PathBuf::from("/storage/network/a b"), "cifs".to_string())]
    );
    assert_eq!(unescape("x\\134y\\0"), "x\\y\\0");
}

/// A file larger than the helper reads, or not text, is refused `Failed` (no list from it).
#[test]
fn a_list_that_can_t_be_read_is_refused_failed() {
    let mut s = Scratch::new(line!());
    s.put("config/tern-sources.conf", "[a]\ntype=nfs\0\n");
    let a = s.ask(|id| SourcesRequest::List { id });
    assert!(matches!(sources(&a), Err(SourcesError::Failed(_))));
    s.put(
        "config/tern-sources.conf",
        &"#".repeat(usize::try_from(MAX_FILE).expect("small") + 1),
    );
    let a = s.ask(|id| SourcesRequest::List { id });
    assert!(matches!(sources(&a), Err(SourcesError::Failed(_))));
}

/// The passwords file's `Debug` (a block's and the file's) shows the names and the keys,
/// never a value nor a line that holds one.
#[test]
fn the_passwords_debug_shows_no_password() {
    let text = format!("# kept\n[tv]\npassword={PASSWORD}\n[films]\npassword = {PASSWORD}\n");
    let ini = Ini::parse(&text, false);
    for shown in [
        format!("{ini:?}"),
        format!("{ini:#?}"),
        format!("{:?}", ini.blocks[1]),
    ] {
        assert!(!shown.contains(PASSWORD), "{shown}");
        assert!(!shown.contains("Invented"), "{shown}");
    }
    let shown = format!("{ini:?}");
    assert!(
        shown.contains("\"tv\"") && shown.contains("\"password\""),
        "{shown}"
    );
}

/// The library's places under the shares' folder: the folders the effective list names
/// (the seed's while the box has no list of its own), each once, a name the list doesn't
/// take left out; none from a list that can't be read.
#[test]
fn the_sources_folders_are_the_effective_list_s() {
    let mut s = Scratch::new(line!());
    s.put(
        "image/sources.conf",
        "[seeded]\ntype=nfs\nhost=h\npath=/p\n",
    );
    assert_eq!(
        s.keeper.cfg.folders(),
        Ok(vec![PathBuf::from("/storage/network/seeded")])
    );
    s.put(
        "config/tern-sources.conf",
        "[films]\ntype=nfs\n[Bad Name]\ntype=nfs\n[tv]\ntype=smb\n[films]\ntype=nfs\n",
    );
    assert_eq!(
        s.keeper.cfg.folders(),
        Ok(["/storage/network/films", "/storage/network/tv"]
            .map(PathBuf::from)
            .to_vec())
    );
    s.ask(|id| SourcesRequest::Remove {
        id,
        name: name("tv"),
    });
    assert_eq!(
        s.keeper.cfg.folders(),
        Ok(vec![PathBuf::from("/storage/network/films")])
    );
    s.put("config/tern-sources.conf", "[a]\ntype=nfs\0\n");
    assert!(s.keeper.cfg.folders().is_err());
}

/// A backup's list and passwords come back byte for byte, the folders of the sources gone with
/// it said; when one can't be written the other is as it was; no password is said.
#[test]
fn a_backup_s_sources_replace_today_s_or_change_nothing() {
    let mut s = Scratch::new(line!());
    assert_eq!(s.keeper.cfg.own(), Ok(None), "none of the box's own yet");
    let old = OwnSources {
        list: "# mine\n[films]\nurl = smb://nas.example/films\nusername = v\n".into(),
        secrets: format!("[films]\npassword = {PASSWORD}\n"),
    };
    let now = "[tv]\nurl = nfs://nas.example/tv\n";
    s.put("config/tern-sources.conf", now);
    let gone = s.keeper.restore(&old).expect("restored");
    assert_eq!(gone, [PathBuf::from("/storage/network/tv")]);
    assert_eq!(s.keeper.cfg.own(), Ok(Some(old.clone())));
    let mode = |file: &str| {
        let meta = std::fs::metadata(s.dir.join(file)).expect("there");
        meta.permissions().mode() & 0o777
    };
    assert_eq!(mode("config/tern-sources.secrets"), 0o600);
    assert_eq!(s.keeper.restore(&old), Ok(Vec::new()), "the same again");
    // the list can't be written: a folder where it is written first
    s.put("config/tern-sources.conf", now);
    s.put("config/tern-sources.secrets", "");
    std::fs::create_dir_all(s.dir.join("config/tern-sources.conf.tmp/deep")).expect("a folder");
    assert!(matches!(
        s.keeper.restore(&old),
        Err(SourcesError::Failed(_))
    ));
    assert_eq!(s.read("config/tern-sources.conf").as_deref(), Some(now));
    assert_eq!(
        s.read("config/tern-sources.secrets").unwrap_or_default(),
        ""
    );
    let said = SAID.with(|said| said.borrow().join("\n"));
    assert!(!said.contains("Invented") && !format!("{old:?}").contains("Invented"));
}
