// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What Radarr and Sonarr say happened to their files
//! (docs/decisions/0016-radarr-and-sonarr-tell-tern.md): an [`ArrEvent`], read from either of
//! the two ways an instance tells it, so both feed the same queue on the box:
//!
//! - **a webhook's payload** ([`from_webhook`]): the JSON a "Webhook" connection posts, its
//!   `eventType` in PascalCase (Radarr: `Download`, `Rename`, `MovieFileDelete`,
//!   `MovieDelete`; Sonarr: `Download`, `Rename`, `EpisodeFileDelete`, `SeriesDelete`), the
//!   title in `movie` (its folder `folderPath`, `tmdbId`) or `series` (`path`, `tvdbId`,
//!   `tmdbId`), the file in `movieFile` or `episodeFile` (`path`). `Test` and every other
//!   event are none of Tern's; so is Sonarr's import-complete form of `Download` (its
//!   `episodeFiles[]`, no `episodeFile`), and a file deleted for an upgrade, which the
//!   upgrade's `Download` names in its `deletedFiles[]`.
//! - **the history** ([`from_history`]): the rows of `GET /api/v3/history/since`, oldest
//!   first, their `eventType` in camelCase (`downloadFolderImported`, `movieFileDeleted`,
//!   `movieFileRenamed`; Sonarr's `episodeFileDeleted`, `episodeFileRenamed`), their facts in
//!   `data` (all strings: `importedPath`; a rename's `path` and `sourcePath`; a deletion's
//!   `reason`, its file in `sourceTitle`), the title in `movie` or `series` when asked with
//!   them. Sonarr writes one row per episode: a file is told once ([`dedup`]). An upgrade is
//!   a deletion with the reason `Upgrade` and an import of the same title (and episode), the
//!   same second: the two are one [`ArrEvent::Imported`] with the file it replaced.
//!
//! Paths are the instance's own (absolute, its separators, maybe a Windows drive's); what
//! they are on the box is [`super::paths`]'. A path that isn't absolute, holds a NUL or is
//! longer than [`MAX_PATH`] bytes is none. An event's `Debug` names its kind and counts only:
//! never a path, a title or an id.

use std::collections::HashMap;

use tern_core::json::Value;

use super::Service;

/// An instance's path is at most this long, in bytes.
pub const MAX_PATH: usize = 4096;
/// The files one event names at most (a rename of a whole show's episodes).
pub const MAX_FILES: usize = 10_000;

/// The title an event is about, as the instance has it.
#[derive(Clone, Default, PartialEq, Eq)]
pub struct TitleRef {
    /// Its folder (absolute, the instance's path).
    pub folder: Option<String>,
    /// TMDB's id (a film's; a show's from Sonarr 4.0.5), none for 0.
    pub tmdb: Option<u32>,
    /// TVDB's id (a show's), none for 0.
    pub tvdb: Option<u32>,
}

/// Why a file was deleted (an upgrade's deletion is part of its import).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeleteReason {
    /// The user deleted it in the instance.
    Manual,
    /// The instance's own scan found it gone.
    MissingFromDisk,
    /// A manual import over it.
    ManualOverride,
    /// Another, or none given.
    Other,
}

/// A file renamed: where it is now and where it was.
#[derive(Clone, PartialEq, Eq)]
pub struct Renamed {
    pub path: String,
    pub previous: String,
}

/// What an instance tells (the module's comment).
#[derive(Clone, PartialEq, Eq)]
pub enum ArrEvent {
    /// A file imported: `file` is new in the title's folder; an upgrade replaced the files
    /// `replaced` (deleted, or moved to the instance's recycle bin).
    Imported {
        title: TitleRef,
        file: String,
        upgrade: bool,
        replaced: Vec<String>,
    },
    /// Files renamed (or moved) by the instance.
    Renamed {
        title: TitleRef,
        files: Vec<Renamed>,
    },
    /// A file deleted (not for an upgrade).
    FileDeleted {
        title: TitleRef,
        file: String,
        reason: DeleteReason,
    },
    /// A whole title taken out of the instance; its folder deleted with it only when
    /// `files_deleted`.
    TitleDeleted {
        title: TitleRef,
        files_deleted: bool,
    },
}

impl ArrEvent {
    pub fn title(&self) -> &TitleRef {
        match self {
            ArrEvent::Imported { title, .. }
            | ArrEvent::Renamed { title, .. }
            | ArrEvent::FileDeleted { title, .. }
            | ArrEvent::TitleDeleted { title, .. } => title,
        }
    }

    pub fn title_mut(&mut self) -> &mut TitleRef {
        match self {
            ArrEvent::Imported { title, .. }
            | ArrEvent::Renamed { title, .. }
            | ArrEvent::FileDeleted { title, .. }
            | ArrEvent::TitleDeleted { title, .. } => title,
        }
    }
}

impl std::fmt::Debug for ArrEvent {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ArrEvent::Imported {
                upgrade, replaced, ..
            } => write!(
                f,
                "Imported {{ upgrade: {upgrade}, replaced: {} }}",
                replaced.len()
            ),
            ArrEvent::Renamed { files, .. } => write!(f, "Renamed {{ files: {} }}", files.len()),
            ArrEvent::FileDeleted { reason, .. } => write!(f, "FileDeleted {{ {reason:?} }}"),
            ArrEvent::TitleDeleted { files_deleted, .. } => {
                write!(f, "TitleDeleted {{ files_deleted: {files_deleted} }}")
            }
        }
    }
}

impl std::fmt::Debug for TitleRef {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "TitleRef {{ folder: {}, ids: {} }}",
            self.folder.is_some(),
            u8::from(self.tmdb.is_some()) + u8::from(self.tvdb.is_some())
        )
    }
}

impl std::fmt::Debug for Renamed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Renamed")
    }
}

/// `v` as an instance's absolute path (the module's comment), else none.
pub fn path_of(v: Option<&Value>) -> Option<String> {
    let p = v?.as_str()?;
    let absolute = p.starts_with('/')
        || p.starts_with("\\\\")
        || (p.len() > 2
            && p.as_bytes()[0].is_ascii_alphabetic()
            && p.as_bytes()[1] == b':'
            && matches!(p.as_bytes()[2], b'\\' | b'/'));
    (absolute && p.len() <= MAX_PATH && !p.contains('\0')).then(|| p.to_string())
}

/// A positive id that fits 32 bits; none for 0 or anything else.
fn id_of(v: Option<&Value>) -> Option<u32> {
    v?.as_u32().filter(|n| *n > 0)
}

/// The title of a payload's or a row's `movie` or `series` object.
fn title_ref(service: Service, top: &Value) -> TitleRef {
    let obj = match service {
        Service::Radarr => top.get("movie"),
        Service::Sonarr => top.get("series"),
    };
    let Some(obj) = obj else {
        return TitleRef::default();
    };
    TitleRef {
        // the webhook's film has `folderPath`; the API's resources `path`
        folder: path_of(obj.get("folderPath")).or_else(|| path_of(obj.get("path"))),
        tmdb: id_of(obj.get("tmdbId")),
        tvdb: match service {
            Service::Radarr => None,
            Service::Sonarr => id_of(obj.get("tvdbId")),
        },
    }
}

fn reason_of(text: &str) -> Option<DeleteReason> {
    let t = text.to_ascii_lowercase();
    Some(match t.as_str() {
        "upgrade" => return None,
        "manual" => DeleteReason::Manual,
        "missingfromdisk" => DeleteReason::MissingFromDisk,
        "manualoverride" => DeleteReason::ManualOverride,
        _ => DeleteReason::Other,
    })
}

/// The event a webhook's payload tells (the module's comment); none for one of no use to
/// Tern, or not the instance's (`service`) at all.
pub fn from_webhook(service: Service, payload: &Value) -> Option<ArrEvent> {
    let kind = payload.get("eventType")?.as_str()?;
    let (file_key, renamed_key, file_delete, title_delete) = match service {
        Service::Radarr => (
            "movieFile",
            "renamedMovieFiles",
            "MovieFileDelete",
            "MovieDelete",
        ),
        Service::Sonarr => (
            "episodeFile",
            "renamedEpisodeFiles",
            "EpisodeFileDelete",
            "SeriesDelete",
        ),
    };
    // the instance's own object must be there: a Radarr's payload sent to Sonarr's address
    // is no event
    let top = match service {
        Service::Radarr => payload.get("movie"),
        Service::Sonarr => payload.get("series"),
    };
    if !matches!(top, Some(Value::Object(_))) {
        return None;
    }
    let title = title_ref(service, payload);
    let file_path = || path_of(payload.get(file_key)?.get("path"));
    match kind {
        "Download" => {
            // Sonarr's import-complete form has `episodeFiles[]` and no `episodeFile`
            let file = file_path()?;
            let upgrade = payload
                .get("isUpgrade")
                .and_then(Value::as_bool)
                .unwrap_or(false);
            let replaced = match payload.get("deletedFiles") {
                Some(Value::Array(items)) => items
                    .iter()
                    .take(MAX_FILES)
                    .filter_map(|f| path_of(f.get("path")))
                    .collect(),
                _ => Vec::new(),
            };
            Some(ArrEvent::Imported {
                title,
                file,
                upgrade: upgrade || !replaced.is_empty(),
                replaced,
            })
        }
        "Rename" => {
            let files: Vec<Renamed> = payload
                .get(renamed_key)?
                .items()
                .iter()
                .take(MAX_FILES)
                .filter_map(|f| {
                    Some(Renamed {
                        path: path_of(f.get("path"))?,
                        previous: path_of(f.get("previousPath"))?,
                    })
                })
                .collect();
            (!files.is_empty()).then_some(ArrEvent::Renamed { title, files })
        }
        k if k == file_delete => {
            let reason = match payload.get("deleteReason").and_then(Value::as_str) {
                Some(r) => reason_of(r)?,
                None => DeleteReason::Other,
            };
            Some(ArrEvent::FileDeleted {
                title,
                file: file_path()?,
                reason,
            })
        }
        k if k == title_delete => {
            title.folder.as_ref()?;
            Some(ArrEvent::TitleDeleted {
                files_deleted: payload
                    .get("deletedFiles")
                    .and_then(Value::as_bool)
                    .unwrap_or(false),
                title,
            })
        }
        _ => None,
    }
}

/// Where the history was read to: the last row's time (the next `since`, which takes rows
/// at that time again) and id (rows up to it are skipped).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Cursor {
    /// ISO 8601, as the instance gave it (at most 40 characters).
    pub date: String,
    pub id: i64,
}

impl Cursor {
    /// As kept on the box: `<id> <date>`.
    pub fn to_text(&self) -> String {
        format!("{} {}", self.id, self.date)
    }

    pub fn from_text(text: &str) -> Option<Cursor> {
        let (id, date) = text.split_once(' ')?;
        let c = Cursor {
            id: id.parse().ok()?,
            date: date.to_string(),
        };
        valid_date(&c.date).then_some(c)
    }
}

/// Whether `d` looks like an ISO 8601 time an instance gives (digits, `-`, `:`, `.`, `T`,
/// `Z`, `+`; at most 40 characters).
pub fn valid_date(d: &str) -> bool {
    !d.is_empty()
        && d.len() <= 40
        && d.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'-' | b':' | b'.' | b'T' | b'Z' | b'+'))
        && d.as_bytes()[0].is_ascii_digit()
}

/// One history row as read.
struct Row {
    id: i64,
    date: String,
    kind: RowKind,
    /// The title's id in the instance, and the episode's (Sonarr), for an upgrade's pair.
    key: (i64, i64),
    title: TitleRef,
}

enum RowKind {
    Imported(String),
    Renamed(Renamed),
    Deleted(String, Option<DeleteReason>),
    Other,
}

fn read_row(service: Service, v: &Value) -> Option<Row> {
    let id = v.get("id")?.as_i64()?;
    let date = v.get("date")?.as_str()?.to_string();
    if !valid_date(&date) {
        return None;
    }
    let data = v.get("data");
    let datum = |k: &str| data.and_then(|d| path_of(d.get(k)));
    let kind_name = v
        .get("eventType")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_ascii_lowercase();
    let kind = match (service, kind_name.as_str()) {
        (_, "downloadfolderimported" | "moviefolderimported" | "seriesfolderimported") => {
            match datum("importedPath") {
                Some(p) => RowKind::Imported(p),
                None => RowKind::Other,
            }
        }
        (Service::Radarr, "moviefilerenamed") | (Service::Sonarr, "episodefilerenamed") => {
            match (datum("path"), datum("sourcePath")) {
                (Some(path), Some(previous)) => RowKind::Renamed(Renamed { path, previous }),
                _ => RowKind::Other,
            }
        }
        (Service::Radarr, "moviefiledeleted") | (Service::Sonarr, "episodefiledeleted") => {
            match path_of(v.get("sourceTitle")) {
                Some(p) => {
                    let reason = data
                        .and_then(|d| d.get("reason"))
                        .and_then(Value::as_str)
                        .map_or(Some(DeleteReason::Other), reason_of);
                    RowKind::Deleted(p, reason)
                }
                None => RowKind::Other,
            }
        }
        _ => RowKind::Other,
    };
    let num = |k: &str| v.get(k).and_then(Value::as_i64).unwrap_or(0);
    let key = match service {
        Service::Radarr => (num("movieId"), 0),
        Service::Sonarr => (num("seriesId"), num("episodeId")),
    };
    Some(Row {
        id,
        date,
        kind,
        key,
        title: title_ref(service, v),
    })
}

/// The events of the history's rows `rows` (oldest first) after the row `after`, and where
/// the history is read to now (none: nothing newer). Each file told once: an import, a
/// rename by its new path, a deletion by its path. A deletion for an upgrade with no import
/// of its title after it among the rows ends them: the cursor stays before it (the import
/// comes the same second, maybe after the instance answered), unless another row came
/// after it, when the upgrade's import is none and the deletion is no event.
pub fn from_history(service: Service, rows: &Value, after: i64) -> (Vec<ArrEvent>, Option<Cursor>) {
    let rows: Vec<Row> = rows
        .items()
        .iter()
        .filter_map(|v| read_row(service, v))
        .filter(|r| r.id > after)
        .collect();
    // the upgrades' deletions, by the title (and episode) they belong to
    let mut upgraded: HashMap<(i64, i64), Vec<(usize, String)>> = HashMap::new();
    for (i, r) in rows.iter().enumerate() {
        if let RowKind::Deleted(p, None) = &r.kind {
            upgraded.entry(r.key).or_default().push((i, p.clone()));
        }
    }
    let mut paired: Vec<bool> = vec![false; rows.len()];
    let mut out: Vec<ArrEvent> = Vec::new();
    for (i, r) in rows.iter().enumerate() {
        let event = match &r.kind {
            RowKind::Imported(file) => {
                let replaced: Vec<String> = upgraded
                    .get(&r.key)
                    .map(|d| {
                        d.iter()
                            .filter(|(j, _)| *j < i && !paired[*j])
                            .collect::<Vec<_>>()
                            .into_iter()
                            .map(|(j, p)| {
                                paired[*j] = true;
                                p.clone()
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                ArrEvent::Imported {
                    title: r.title.clone(),
                    file: file.clone(),
                    upgrade: !replaced.is_empty(),
                    replaced,
                }
            }
            RowKind::Renamed(rn) => ArrEvent::Renamed {
                title: r.title.clone(),
                files: vec![rn.clone()],
            },
            RowKind::Deleted(file, Some(reason)) => ArrEvent::FileDeleted {
                title: r.title.clone(),
                file: file.clone(),
                reason: *reason,
            },
            RowKind::Deleted(_, None) | RowKind::Other => continue,
        };
        out.push(event);
    }
    // the rows read: up to the first upgrade's deletion left unpaired at their end
    let mut end = rows.len();
    while end > 0 {
        match &rows[end - 1].kind {
            RowKind::Deleted(_, None) if !paired[end - 1] => end -= 1,
            _ => break,
        }
    }
    let cursor = end
        .checked_sub(1)
        .and_then(|last| rows.get(last))
        .map(|r| Cursor {
            date: r.date.clone(),
            id: r.id,
        });
    (dedup(out), cursor)
}

/// Each file told once, in the order first told: imports by their file (the files they
/// replaced together), renames by their new path, deletions by their file.
pub fn dedup(events: Vec<ArrEvent>) -> Vec<ArrEvent> {
    let mut out: Vec<ArrEvent> = Vec::new();
    let mut seen: HashMap<(u8, String), usize> = HashMap::new();
    for e in events {
        let key = match &e {
            ArrEvent::Imported { file, .. } => (0, file.clone()),
            ArrEvent::Renamed { files, .. } => match files.as_slice() {
                [one] => (1, one.path.clone()),
                _ => {
                    out.push(e);
                    continue;
                }
            },
            ArrEvent::FileDeleted { file, .. } => (2, file.clone()),
            ArrEvent::TitleDeleted { .. } => {
                out.push(e);
                continue;
            }
        };
        match seen.get(&key) {
            Some(&at) => {
                if let (
                    Some(ArrEvent::Imported {
                        replaced: kept,
                        upgrade: kept_up,
                        ..
                    }),
                    ArrEvent::Imported {
                        replaced, upgrade, ..
                    },
                ) = (out.get_mut(at), e)
                {
                    for p in replaced {
                        if !kept.contains(&p) {
                            kept.push(p);
                        }
                    }
                    *kept_up |= upgrade;
                }
            }
            None => {
                seen.insert(key, out.len());
                out.push(e);
            }
        }
    }
    out
}

/// A title of an instance's list (`GET /api/v3/movie`, `GET /api/v3/series`).
#[derive(Clone, PartialEq, Eq)]
pub struct ArrTitle {
    /// Its id in the instance (0: none given), as the calendar names a show.
    pub id: i64,
    pub folder: String,
    pub tmdb: Option<u32>,
    pub tvdb: Option<u32>,
    /// It has a file (Radarr's `hasFile`; Sonarr's `statistics.episodeFileCount` above 0, or
    /// no statistics given).
    pub has_file: bool,
    /// Its file (Radarr's `movieFile.path`).
    pub file: Option<String>,
}

impl std::fmt::Debug for ArrTitle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "ArrTitle {{ has_file: {} }}", self.has_file)
    }
}

/// The titles of an instance's list (those without a folder left out).
pub fn titles_of(service: Service, list: &Value) -> Vec<ArrTitle> {
    list.items()
        .iter()
        .filter_map(|t| {
            let folder = path_of(t.get("path")).or_else(|| path_of(t.get("folderPath")))?;
            let (has_file, file) = match service {
                Service::Radarr => (
                    t.get("hasFile").and_then(Value::as_bool).unwrap_or(true),
                    t.get("movieFile").and_then(|f| path_of(f.get("path"))),
                ),
                Service::Sonarr => (
                    t.get("statistics")
                        .and_then(|s| s.get("episodeFileCount"))
                        .and_then(Value::as_i64)
                        .is_none_or(|n| n > 0),
                    None,
                ),
            };
            Some(ArrTitle {
                id: t.get("id").and_then(Value::as_i64).unwrap_or(0),
                folder,
                tmdb: id_of(t.get("tmdbId")),
                tvdb: match service {
                    Service::Radarr => None,
                    Service::Sonarr => id_of(t.get("tvdbId")),
                },
                has_file,
                file,
            })
        })
        .collect()
}

/// When an episode airs, of `GET /api/v3/calendar` (Sonarr's).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AirTime {
    /// Its show, by its id in the instance ([`ArrTitle::id`]).
    pub series: i64,
    pub season: u16,
    pub episode: u16,
    /// Seconds since the epoch.
    pub at: i64,
}

/// The calendar's episodes with a time (`airDateUtc`), at most [`MAX_AIR_TIMES`].
pub fn air_times(list: &Value) -> Vec<AirTime> {
    let small = |v: Option<&Value>| u16::try_from(v?.as_i64()?).ok();
    list.items()
        .iter()
        .filter_map(|e| {
            Some(AirTime {
                series: e.get("seriesId")?.as_i64()?,
                season: small(e.get("seasonNumber"))?,
                episode: small(e.get("episodeNumber"))?,
                at: utc_seconds(e.get("airDateUtc")?.as_text()?)?,
            })
        })
        .take(MAX_AIR_TIMES)
        .collect()
}

/// The calendar's episodes read at most.
pub const MAX_AIR_TIMES: usize = 5000;

/// `YYYY-MM-DDThh:mm:ssZ` (a fraction of a second allowed) as seconds since the epoch.
fn utc_seconds(text: &str) -> Option<i64> {
    let (day, time) = text.strip_suffix('Z')?.split_once('T')?;
    let day = crate::recognise::Date::from_iso(day)?.days();
    let time = time.split_once('.').map_or(time, |(t, _)| t);
    let mut parts = time.split(':').map(|p| p.parse::<u32>().ok());
    let (h, m, s) = (parts.next()??, parts.next()??, parts.next()??);
    (parts.next().is_none() && h < 24 && m < 60 && s <= 60)
        .then(|| day * 86_400 + i64::from(h * 3600 + m * 60 + s))
}

/// The root folders of `GET /api/v3/rootfolder`.
pub fn root_folders(list: &Value) -> Vec<String> {
    list.items()
        .iter()
        .filter_map(|f| path_of(f.get("path")))
        .collect()
}

#[cfg(test)]
mod tests;
