// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The boundary between Tern's core and its UIs (docs/decisions/0011-core-and-ui-apart.md):
//! the one Tern crate a UI depends on. A UI asks with a [`Request`]; the core tells it what
//! happened with a [`CoreEvent`]. docs/tern-shell/architecture.md, "The API (`tern-api`)",
//! has the whole surface, what is here now and what each later step adds.
//!
//! The rules:
//! - What crosses is owned plain data: every type here is `Clone`, `Debug`, `Eq` and `Hash`
//!   (times are whole milliseconds or a `Duration`, never a float), and holds no reference
//!   into the core, no closure, no lock, no thread or device. A socket could carry it later
//!   without changing either side.
//! - Nothing here is worded: no sentence, no label, no `Display`. A UI words everything. The
//!   names of keys ([`input::Key::name`]) are identifiers, for key maps and logs, not words
//!   for a screen.
//! - Every enum here is exhaustive, requests and events as much as the values inside them
//!   (keys, kinds, failures). A UI is built with the core it runs on, so a new variant stops
//!   every UI's build until it handles it or names it as ignored: a UI matches each variant,
//!   with no catch-all arm. Adding one is an API change, made first and on its own.
//! - This crate depends on nothing of Tern's (`core/tern-core/tests/layering.rs`), so a UI
//!   built on it pulls in nothing of the core's. The core's runtime (`tern-host`) turns the
//!   core's own types into these and back.
//!
//! The transport ([`ui`]): the core runs the front end the binary names on a thread of its
//! own and talks to it through two bounded queues, its events one way ([`ui::Next`]) and the
//! UI's requests the other, in these shapes unchanged; the front end draws on the one handle
//! that isn't data, its plane ([`plane::Plane`]). The plane's own types that carry a buffer
//! or a descriptor (a CPU [`plane::Frame`]; on the GPU path a lent [`plane::gpu::BufferSet`],
//! a [`plane::gpu::Submit`] with its fence and a tapped [`plane::tap::TapFrame`]) are the one
//! exception to the rule above: they
//! pass between the UI and its plane, never through the link.
//!
//! The fakes (`fake::FakeCore`, which stands in for the core in a UI's tests, and its parts,
//! `FakeSessions`, `FakeSettings`, `FakeTv`, `FakeSources`, `FakeSetup`, `FakeSubtitles`) are
//! behind the feature `fake`, which a crate enables only for its tests and examples, as a dev-dependency (`tern-api = { path = …,
//! features = ["fake"] }` under `[dev-dependencies]`): no fake is compiled into the program,
//! and the layering test (core/tern-core/tests/layering.rs) fails a normal dependency, or a
//! feature of a crate's own, that enables it.

pub mod backup;
pub mod browse;
pub mod display;
#[cfg(any(test, feature = "fake"))]
pub mod fake;
pub mod input;
pub mod library;
pub mod plane;
pub mod playback;
pub mod power;
pub mod settings;
pub mod setup;
pub mod sources;
pub mod subtitles;
pub mod tv;
pub mod ui;

pub use backup::{BackupEvent, BackupRequest};
pub use browse::{BrowseEvent, BrowseRequest};
pub use input::InputEvent;
pub use library::{LibraryEvent, LibraryRequest};
pub use playback::{PlaybackEvent, PlaybackRequest};
pub use power::{PowerEvent, PowerRequest};
pub use settings::{SettingsEvent, SettingsRequest};
pub use setup::{SetupEvent, SetupRequest};
pub use sources::{SourcesEvent, SourcesRequest};
pub use subtitles::{SubtitlesEvent, SubtitlesRequest};
pub use tv::TvEvent;

/// What a UI asks of the core, by area. None is answered at once: the outcome comes as a
/// [`CoreEvent`] (a listing, a setting changed or refused, what a playback session did or why
/// a request for it was refused, a power request taken or refused, a library row or list).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Request {
    /// The media places and their folders.
    Browse(BrowseRequest),
    /// The player: a file, its transport, its tracks.
    Playback(PlaybackRequest),
    /// The settings: a value, an Auto group's switch, a reset.
    Settings(SettingsRequest),
    /// The box's power: a reboot or a shutdown, only ever on a UI's request.
    Power(PowerRequest),
    /// The library: its rows and lists, an item played, the user's marks, a scan.
    Library(LibraryRequest),
    /// The media sources: the list, a source added, changed or removed.
    Sources(SourcesRequest),
    /// Setting the box up: the phone's setup session, whether the box is set up, SSH,
    /// WireGuard.
    Setup(SetupRequest),
    /// Subtitles found online: whether and in which languages, a search for a file playing.
    Subtitles(SubtitlesRequest),
    /// The weekly backups: the list, what a restore would do, a restore.
    Backup(BackupRequest),
}

impl From<BackupRequest> for Request {
    fn from(r: BackupRequest) -> Request {
        Request::Backup(r)
    }
}

impl From<BrowseRequest> for Request {
    fn from(r: BrowseRequest) -> Request {
        Request::Browse(r)
    }
}

impl From<PlaybackRequest> for Request {
    fn from(r: PlaybackRequest) -> Request {
        Request::Playback(r)
    }
}

impl From<SettingsRequest> for Request {
    fn from(r: SettingsRequest) -> Request {
        Request::Settings(r)
    }
}

impl From<PowerRequest> for Request {
    fn from(r: PowerRequest) -> Request {
        Request::Power(r)
    }
}

impl From<LibraryRequest> for Request {
    fn from(r: LibraryRequest) -> Request {
        Request::Library(r)
    }
}

impl From<SetupRequest> for Request {
    fn from(r: SetupRequest) -> Request {
        Request::Setup(r)
    }
}

impl From<SubtitlesRequest> for Request {
    fn from(r: SubtitlesRequest) -> Request {
        Request::Subtitles(r)
    }
}

impl From<SubtitlesEvent> for CoreEvent {
    fn from(e: SubtitlesEvent) -> CoreEvent {
        CoreEvent::Subtitles(e)
    }
}

impl From<SetupEvent> for CoreEvent {
    fn from(e: SetupEvent) -> CoreEvent {
        CoreEvent::Setup(e)
    }
}

impl From<SourcesRequest> for Request {
    fn from(r: SourcesRequest) -> Request {
        Request::Sources(r)
    }
}

/// What the core tells a UI, by area.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum CoreEvent {
    /// A key from a keyboard or the TV's remote.
    Input(InputEvent),
    /// What the TV did, as the core learnt it over CEC.
    Tv(TvEvent),
    /// A folder's listing, or why there is none.
    Browse(BrowseEvent),
    /// The settings changed (by a request or by the core), or a request's answer.
    Settings(SettingsEvent),
    /// What a playback session did, or why a request for it was refused.
    Playback(PlaybackEvent),
    /// The answer to a power request: the box is going down, or why it isn't.
    Power(PowerEvent),
    /// The library's answers, its changes and its scans.
    Library(LibraryEvent),
    /// The media sources' answers, and that the list changed.
    Sources(SourcesEvent),
    /// The setup's answers, the phone's sections saved, the session's end.
    Setup(SetupEvent),
    /// Subtitles found online: a search's steps and its end.
    Subtitles(SubtitlesEvent),
    /// The weekly backups' answers, and that the list changed.
    Backup(BackupEvent),
}

impl From<BackupEvent> for CoreEvent {
    fn from(e: BackupEvent) -> CoreEvent {
        CoreEvent::Backup(e)
    }
}

impl From<InputEvent> for CoreEvent {
    fn from(e: InputEvent) -> CoreEvent {
        CoreEvent::Input(e)
    }
}

impl From<TvEvent> for CoreEvent {
    fn from(e: TvEvent) -> CoreEvent {
        CoreEvent::Tv(e)
    }
}

impl From<BrowseEvent> for CoreEvent {
    fn from(e: BrowseEvent) -> CoreEvent {
        CoreEvent::Browse(e)
    }
}

impl From<SettingsEvent> for CoreEvent {
    fn from(e: SettingsEvent) -> CoreEvent {
        CoreEvent::Settings(e)
    }
}

impl From<PlaybackEvent> for CoreEvent {
    fn from(e: PlaybackEvent) -> CoreEvent {
        CoreEvent::Playback(e)
    }
}

impl From<PowerEvent> for CoreEvent {
    fn from(e: PowerEvent) -> CoreEvent {
        CoreEvent::Power(e)
    }
}

impl From<LibraryEvent> for CoreEvent {
    fn from(e: LibraryEvent) -> CoreEvent {
        CoreEvent::Library(e)
    }
}

impl From<SourcesEvent> for CoreEvent {
    fn from(e: SourcesEvent) -> CoreEvent {
        CoreEvent::Sources(e)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// What the transport will need of everything that crosses: owned (`'static`), sendable to
    /// the UI's thread and back, copied and compared.
    #[test]
    fn what_crosses_is_owned_plain_data() {
        fn plain<T: Clone + std::fmt::Debug + Eq + std::hash::Hash + Send + Sync + 'static>() {}
        plain::<Request>();
        plain::<CoreEvent>();
        plain::<browse::Listing>();
        plain::<browse::Root>();
        plain::<browse::ListId>();
        plain::<input::KeyEvent>();
        plain::<settings::Snapshot>();
        plain::<settings::SettingsId>();
        plain::<display::UiModeOutcome>();
        plain::<playback::SessionId>();
        plain::<playback::PlaybackEvent>();
        plain::<playback::status::Media>();
        plain::<playback::status::VideoColour>();
        plain::<playback::status::Output>();
        plain::<playback::status::Decoding>();
        plain::<playback::status::Progress>();
        plain::<playback::status::Monotonic>();
        plain::<playback::status::Rational>();
        plain::<playback::tracks::AudioTrack>();
        plain::<playback::tracks::SubtitleTrack>();
        plain::<playback::tracks::AudioState>();
        plain::<playback::tracks::SubtitleState>();
        plain::<playback::tracks::SubtitleFailure>();
        plain::<ui::Start>();
        plain::<ui::Next>();
        plain::<plane::PlaneInfo>();
        plain::<plane::PlaneEvent>();
        plain::<plane::PlaneError>();
        plain::<plane::Presented>();
        plain::<plane::gpu::SetId>();
        plain::<plane::gpu::BufferId>();
        plain::<plane::gpu::BufferInfo>();
        plain::<plane::gpu::Target>();
        plain::<plane::gpu::SubmitError>();
        plain::<plane::gpu::Flip>();
        plain::<plane::gpu::Output>();
        plain::<plane::gpu::GpuEvent>();
        plain::<plane::gpu::GpuCounters>();
        plain::<plane::tap::TapId>();
        plain::<plane::tap::PictureId>();
        plain::<plane::tap::TapPlane>();
        plain::<plane::tap::TapCrop>();
        plain::<plane::tap::TapColour>();
        plain::<plane::tap::Unavailable>();
        plain::<plane::tap::TapError>();
        plain::<plane::tap::TapEvent>();
        plain::<power::PowerRequest>();
        plain::<power::PowerEvent>();
        plain::<power::PowerRefusal>();
        plain::<library::LibraryRequest>();
        plain::<library::LibraryEvent>();
        plain::<library::Item>();
        plain::<library::List>();
        plain::<library::ScanCounts>();
        plain::<library::PlaceInfo>();
        plain::<library::LibraryError>();
        plain::<sources::SourcesRequest>();
        plain::<sources::SourcesEvent>();
        plain::<sources::SourceInfo>();
        plain::<sources::SourceDraft>();
        plain::<sources::SecretText>();
        plain::<sources::SourcesError>();
        plain::<setup::SetupRequest>();
        plain::<setup::SetupEvent>();
        plain::<setup::SetupSession>();
        plain::<setup::QrMatrix>();
        plain::<setup::SshStatus>();
        plain::<setup::WireGuardStatus>();
        plain::<setup::WireGuardError>();
        let r: Request = SetupRequest::Start {
            id: setup::SetupId(1),
        }
        .into();
        assert!(matches!(r, Request::Setup(_)));
        let r: Request = SourcesRequest::List {
            id: sources::SourcesId(1),
        }
        .into();
        assert!(matches!(r, Request::Sources(_)));
        let e: CoreEvent = SourcesEvent::Changed.into();
        assert_eq!(e, CoreEvent::Sources(SourcesEvent::Changed));
        let r: Request = LibraryRequest::Scan.into();
        assert_eq!(r, Request::Library(LibraryRequest::Scan));
        let e: CoreEvent = LibraryEvent::ListChanged {
            kind: library::Kind::Films,
        }
        .into();
        assert!(matches!(e, CoreEvent::Library(_)));
        let session = playback::SessionId(1);
        let r: Request = PlaybackRequest::Play { session }.into();
        assert_eq!(r, Request::Playback(PlaybackRequest::Play { session }));
        let dir = PathBuf::from("/storage/videos");
        let id = browse::ListId(7);
        let r: Request = BrowseRequest::List {
            id,
            dir: dir.clone(),
        }
        .into();
        assert_eq!(r, Request::Browse(BrowseRequest::List { id, dir }));
        // requests can be told apart and counted, as a transport may want to
        let seeks: std::collections::HashSet<Request> = [10_000, -10_000, 10_000]
            .map(|millis| PlaybackRequest::SeekBy { session, millis }.into())
            .into_iter()
            .collect();
        assert_eq!(seeks.len(), 2);
        let e: CoreEvent = TvEvent::Standby.into();
        assert_eq!(e, CoreEvent::Tv(TvEvent::Standby));
        let id = settings::SettingsId(3);
        let r: Request = SettingsRequest::Reset {
            id,
            key: "audio.dts".into(),
        }
        .into();
        assert!(matches!(
            r,
            Request::Settings(SettingsRequest::Reset { .. })
        ));
        let e: CoreEvent = SettingsEvent::Unchanged { id }.into();
        assert_eq!(e, CoreEvent::Settings(SettingsEvent::Unchanged { id }));
        let e: CoreEvent = PlaybackEvent::Started { session }.into();
        assert_eq!(e, CoreEvent::Playback(PlaybackEvent::Started { session }));
        let r: Request = PowerRequest::Reboot.into();
        assert_eq!(r, Request::Power(PowerRequest::Reboot));
        let request = PowerRequest::ShutDown;
        let e: CoreEvent = PowerEvent::Accepted { request }.into();
        assert_eq!(e, CoreEvent::Power(PowerEvent::Accepted { request }));
    }
}
