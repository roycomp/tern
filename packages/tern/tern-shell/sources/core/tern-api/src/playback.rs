// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Playback: what a UI asks of the player. None waits: the player takes each on its queue,
//! and what it did shows in its state.

use std::path::PathBuf;

/// Which way a chapter step goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ChapterStep {
    /// To the next chapter's start.
    Next,
    /// To the start of this chapter, or of the one before in a chapter's first seconds.
    Previous,
}

/// What a UI asks of the player.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum PlaybackRequest {
    /// Open this file (an entry's path) in place of the one playing; a UI asks
    /// [`PlaybackRequest::Play`] after it to start it.
    Open {
        path: PathBuf,
    },
    Play,
    Pause,
    /// From the position by `millis` milliseconds, back when negative.
    SeekBy {
        millis: i64,
    },
    /// To a chapter's start; in a file without chapters, by 60 s.
    Chapter(ChapterStep),
    /// Stop the file: the player goes idle.
    Stop,
    /// The next subtitle choice: off, forced only, then each subtitle track.
    CycleSubtitles,
    /// The next audio track that can play.
    CycleAudio,
}
