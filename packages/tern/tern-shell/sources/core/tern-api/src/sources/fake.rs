// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The media sources as a UI's tests see them (`crate::fake::FakeCore` carries them): a few
//! invented sources from the image, one in each state, and the requests answered at once by
//! the core's rules (the module above): the checks of [`SourceDraft::check`], a name used
//! twice refused, a name fixed once made (an `Update` with another refused `BadName`), the
//! password kept, cleared or set (only whether one is set is
//! ever told), the list the box's own from the first change on, and each change followed by
//! [`SourcesEvent::Changed`]. [`FakeSources::set_state`] moves a source's state, as the
//! mounts and the scans move it on the box.

use super::{
    SecretText, SourceDraft, SourceInfo, SourceKind, SourceName, SourceState, SourcesError,
    SourcesEvent, SourcesRequest,
};

/// The fake's sources: see the module's comment.
#[derive(Clone, Debug)]
pub struct FakeSources {
    sources: Vec<SourceInfo>,
    /// Set by [`FakeSources::fail_writes`]: every change refused `Failed`.
    failing: bool,
}

impl Default for FakeSources {
    fn default() -> FakeSources {
        FakeSources::new()
    }
}

fn info(
    name: &str,
    kind: SourceKind,
    host: &str,
    path: &str,
    user: Option<&str>,
    state: SourceState,
) -> Option<SourceInfo> {
    Some(SourceInfo {
        name: SourceName::new(name).ok()?,
        kind,
        host: host.into(),
        path: path.into(),
        user: user.map(String::from),
        password_set: user.is_some(),
        state,
        from_image: true,
    })
}

impl FakeSources {
    /// Four invented sources from the image: `films` (NFS, mounted), `shows` (SMB with a
    /// user and a password, waiting), `music` (SMB as guest, offline) and `old` (NFS, the
    /// helper skipped it: `Invalid`).
    pub fn new() -> FakeSources {
        let sources = [
            info(
                "films",
                SourceKind::Nfs,
                "nas.example.test",
                "/srv/films",
                None,
                SourceState::Mounted,
            ),
            info(
                "shows",
                SourceKind::Smb,
                "192.0.2.20",
                "media/shows",
                Some("viewer"),
                SourceState::Waiting,
            ),
            info(
                "music",
                SourceKind::Smb,
                "files.example.test",
                "music",
                None,
                SourceState::Offline,
            ),
            info(
                "old",
                SourceKind::Nfs,
                "2001:db8::5",
                "/srv/media/old",
                None,
                SourceState::Invalid("the host can't be reached".into()),
            ),
        ]
        .into_iter()
        .flatten()
        .collect();
        FakeSources {
            sources,
            failing: false,
        }
    }

    /// No sources at all (a box with neither its own list nor the image's).
    pub fn empty() -> FakeSources {
        FakeSources {
            sources: Vec::new(),
            failing: false,
        }
    }

    /// The sources as they are now.
    pub fn sources(&self) -> &[SourceInfo] {
        &self.sources
    }

    /// Moves a source's state (a mount came or went, a scan found it offline); false when
    /// no source has the name.
    pub fn set_state(&mut self, name: &str, state: SourceState) -> bool {
        match self.sources.iter_mut().find(|s| s.name.as_str() == name) {
            Some(s) => {
                s.state = state;
                true
            }
            None => false,
        }
    }

    /// From now on (or no longer), every change is refused `Failed`, as when the box's
    /// storage can't be written.
    pub fn fail_writes(&mut self, failing: bool) {
        self.failing = failing;
    }

    /// The answer to `request`, as the core gives it: the list or the refusal under its id,
    /// then `Changed` after a change made.
    pub fn request(&mut self, request: &SourcesRequest) -> Vec<SourcesEvent> {
        let id = request.id();
        let changed = match request {
            SourcesRequest::List { .. } => Ok(false),
            SourcesRequest::Add { draft, .. } => self.add(draft).map(|()| true),
            SourcesRequest::Update { name, draft, .. } => self.update(name, draft).map(|()| true),
            SourcesRequest::Remove { name, .. } => self.remove(name).map(|()| true),
        };
        match changed {
            Ok(changed) => {
                let mut out = vec![SourcesEvent::Sources {
                    id,
                    sources: Ok(self.sources.clone()),
                }];
                if changed {
                    out.push(SourcesEvent::Changed);
                }
                out
            }
            Err(e) => vec![SourcesEvent::Sources {
                id,
                sources: Err(e),
            }],
        }
    }

    fn writable(&mut self) -> Result<(), SourcesError> {
        if self.failing {
            return Err(SourcesError::Failed("invented: storage read-only".into()));
        }
        Ok(())
    }

    /// The list made the box's: every source editable, none the image's any more.
    fn own(&mut self) {
        for s in &mut self.sources {
            s.from_image = false;
        }
    }

    fn position(&self, name: &SourceName) -> Option<usize> {
        self.sources.iter().position(|s| s.name == *name)
    }

    fn add(&mut self, draft: &SourceDraft) -> Result<(), SourcesError> {
        draft.check()?;
        if self.position(&draft.name).is_some() {
            return Err(SourcesError::Duplicate);
        }
        self.writable()?;
        self.own();
        let set = draft.password.as_ref().is_some_and(|p| !p.is_empty());
        self.sources.push(made(draft, set));
        Ok(())
    }

    fn update(&mut self, name: &SourceName, draft: &SourceDraft) -> Result<(), SourcesError> {
        if draft.name != *name {
            return Err(SourcesError::BadName);
        }
        draft.check()?;
        let Some(at) = self.position(name) else {
            return Err(SourcesError::NoSuchSource);
        };
        self.writable()?;
        self.own();
        let had = self.sources[at].password_set;
        let set = match draft.password.as_ref().map(SecretText::is_empty) {
            None => had,
            Some(empty) => !empty,
        };
        self.sources[at] = made(draft, set);
        Ok(())
    }

    fn remove(&mut self, name: &SourceName) -> Result<(), SourcesError> {
        let Some(at) = self.position(name) else {
            return Err(SourcesError::NoSuchSource);
        };
        self.writable()?;
        self.own();
        self.sources.remove(at);
        Ok(())
    }
}

/// A source made from a draft the core took: waiting for its first access; a password only
/// where one belongs (SMB with a user).
fn made(draft: &SourceDraft, password_set: bool) -> SourceInfo {
    let takes = draft.kind == SourceKind::Smb && draft.user.is_some();
    SourceInfo {
        name: draft.name.clone(),
        kind: draft.kind,
        host: draft.host.clone(),
        path: draft.path.clone(),
        user: draft.user.clone(),
        password_set: takes && password_set,
        state: SourceState::Waiting,
        from_image: false,
    }
}

#[cfg(test)]
mod tests {
    use super::super::SourcesId;
    use super::*;

    fn name(n: &str) -> SourceName {
        SourceName::new(n).expect("valid")
    }

    fn list(events: &[SourcesEvent]) -> Result<Vec<SourceInfo>, SourcesError> {
        match events.first() {
            Some(SourcesEvent::Sources { sources, .. }) => sources.clone(),
            Some(SourcesEvent::Changed) | None => panic!("no answer: {events:?}"),
        }
    }

    #[test]
    fn a_source_in_each_state_from_the_image() {
        let mut f = FakeSources::new();
        let got = list(&f.request(&SourcesRequest::List { id: SourcesId(1) })).expect("a list");
        let states: Vec<_> = got.iter().map(|s| s.state.clone()).collect();
        assert!(states.contains(&SourceState::Mounted));
        assert!(states.contains(&SourceState::Waiting));
        assert!(states.contains(&SourceState::Offline));
        assert!(states.iter().any(|s| matches!(s, SourceState::Invalid(_))));
        assert!(got.iter().all(|s| s.from_image));
    }

    #[test]
    fn changes_follow_the_core_s_rules() {
        let mut f = FakeSources::new();
        let draft = SourceDraft {
            name: name("extra"),
            kind: SourceKind::Smb,
            host: "nas.example.test".into(),
            path: "media/extra".into(),
            user: Some("viewer".into()),
            password: Some(SecretText::new("invented")),
        };
        let added = f.request(&SourcesRequest::Add {
            id: SourcesId(2),
            draft: draft.clone(),
        });
        assert_eq!(added.last(), Some(&SourcesEvent::Changed));
        let got = list(&added).expect("added");
        assert!(got.iter().all(|s| !s.from_image), "the box's own now");
        let extra = got.iter().find(|s| s.name == name("extra")).expect("there");
        assert!(extra.password_set);
        assert_eq!(
            list(&f.request(&SourcesRequest::Add {
                id: SourcesId(3),
                draft: draft.clone(),
            })),
            Err(SourcesError::Duplicate)
        );
        // a name is fixed once made
        let mut renamed = draft.clone();
        renamed.name = name("extra2");
        assert_eq!(
            list(&f.request(&SourcesRequest::Update {
                id: SourcesId(9),
                name: name("extra"),
                draft: renamed.clone(),
            })),
            Err(SourcesError::BadName)
        );
        // changed, the password kept
        renamed.name = name("extra");
        renamed.path = "media/other".into();
        renamed.password = None;
        let got = list(&f.request(&SourcesRequest::Update {
            id: SourcesId(4),
            name: name("extra"),
            draft: renamed.clone(),
        }))
        .expect("changed");
        assert!(
            got.iter()
                .any(|s| s.name == name("extra") && s.password_set && s.path == "media/other")
        );
        // cleared
        renamed.password = Some(SecretText::new(""));
        let got = list(&f.request(&SourcesRequest::Update {
            id: SourcesId(5),
            name: name("extra"),
            draft: renamed,
        }))
        .expect("cleared");
        assert!(
            got.iter()
                .any(|s| s.name == name("extra") && !s.password_set)
        );
        assert_eq!(
            list(&f.request(&SourcesRequest::Remove {
                id: SourcesId(6),
                name: name("nothing"),
            })),
            Err(SourcesError::NoSuchSource)
        );
        f.fail_writes(true);
        assert!(matches!(
            list(&f.request(&SourcesRequest::Remove {
                id: SourcesId(7),
                name: name("extra"),
            })),
            Err(SourcesError::Failed(_))
        ));
        f.fail_writes(false);
        let removed = f.request(&SourcesRequest::Remove {
            id: SourcesId(8),
            name: name("extra"),
        });
        assert!(
            list(&removed)
                .expect("removed")
                .iter()
                .all(|s| s.name != name("extra"))
        );
        assert!(f.set_state("films", SourceState::Offline));
        assert!(!f.set_state("nothing", SourceState::Offline));
    }
}
