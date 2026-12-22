// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Subtitles found online, the core's side of `tern_api::subtitles`
//! (docs/decisions/0021-subtitles-found-online.md).

use tern_api::subtitles::{AccountState, KeyState, Offer, languages};
use tern_core::prefs::OnlineSubtitles;

/// What a UI is offered with these settings.
pub(crate) fn offer(p: &OnlineSubtitles) -> Offer {
    let (languages, preferred) = languages(&p.languages);
    Offer {
        key: if p.key.is_some() {
            KeyState::Set
        } else {
            KeyState::Missing
        },
        account: if p.account.is_some() {
            AccountState::Set
        } else {
            AccountState::None
        },
        languages,
        preferred,
    }
}
