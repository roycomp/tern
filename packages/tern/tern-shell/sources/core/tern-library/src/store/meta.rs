// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! What TMDB says, in the store (docs/decisions/0013-the-library.md, step 2): the groups
//! matched as one, the titles, seasons, episodes and people they were matched to, and the
//! pictures with the cache's file of each. The tables are in the store's module comment.
//!
//! **A group** is what is matched as one: a film's files with the same title and year (or
//! the same id in their names), a show's episodes with the same name and year (or id). Its key
//! ([`group_key`]) is made at recognition, the same in SQL for the migration
//! (`group_key_sql!`). A group starts [`MatchCode::Pending`]; a match makes it
//! [`MatchCode::Matched`] with its title, a search with no clear answer
//! [`MatchCode::Unmatched`] (tried again after [`RETRY_UNMATCHED`]); a matched title is fetched
//! again after [`REFRESH_AFTER`] (TMDB's terms: nothing kept longer than 6 months) or when the
//! library's language changes.
//!
//! **A show is one group**: some of its episodes may have only a name for a key and others the
//! ids an instance gave with them, so two groups can turn out to be the same title. The files of
//! all are then the lowest one's ([`Library::set_matched`]); the others stay without files, so
//! that a file recognised later under their key goes to the same one ([`Library::group_for`]).
//!
//! **A picture** is a TMDB path at one size; its row is made when a title names it, its file
//! when it is fetched. The cache's total is held under its cap by dropping files
//! ([`Library::evict_pictures`]): those that aren't the library's own first (Explore's, a
//! chooser's, a title's that left), the used longest ago first, and the posters, backdrops and
//! logos of the titles there and of the collections shown last of all; the row stays, so the
//! picture can be fetched again when asked, while something names it (else it goes at the next
//! round's start: [`Library::drop_unused_pictures`]). A title's poster, backdrop and logo are
//! fetched again after [`REFRESH_AFTER`]; any file is dropped after [`PICTURE_KEPT_AT_MOST`]
//! ([`Library::drop_old_pictures`]: TMDB's 6 months), those of a title there fetched anew.

use std::collections::HashMap;
use std::time::Duration;

use super::{FileId, Item, Library, Result, read_item, to_i64};
use crate::recognise::Recognised;
use crate::sqlite::{Row, Value};

/// A matched title is fetched again this long after it was (TMDB keeps the cache to 6
/// months; 150 days leaves a margin).
pub const REFRESH_AFTER: Duration = Duration::from_secs(150 * 24 * 3600);
/// A season still airing (an episode of it to come, or out less than [`AIRED_LATELY`] before
/// it was fetched) is fetched again this long after: days move, and names, texts and stills
/// often come late.
pub const REFRESH_AIRING: Duration = Duration::from_secs(24 * 3600);
/// See [`REFRESH_AIRING`].
pub const AIRED_LATELY: Duration = Duration::from_secs(14 * 24 * 3600);
/// A title with no clear answer is asked again this long after.
pub const RETRY_UNMATCHED: Duration = Duration::from_secs(7 * 24 * 3600);
/// A refresh TMDB answered with neither the title nor a 404 (another status, an answer it
/// can't read) is asked again this long after; the match and what was fetched stay.
pub const RETRY_REFRESH: Duration = Duration::from_secs(24 * 3600);
/// A picture is fetched again this long after it was (a poster, backdrop or logo of a
/// matched title there; [`REFRESH_AFTER`]), and its file dropped at the latest this long
/// after (TMDB's terms: nothing kept longer than 6 months; a title's there fetched anew, any
/// other when asked).
pub const PICTURE_KEPT_AT_MOST: Duration = Duration::from_secs(180 * 24 * 3600);
/// A picture whose fetch failed this many times isn't fetched again until its title is.
pub const PICTURE_TRIES: i64 = 3;
/// A picture's last use is written at most this often: it orders what the cache drops, and
/// each write is one more on the box's card.
pub const PICTURE_USED_EVERY: Duration = Duration::from_secs(24 * 3600);
/// A picture that isn't the library's own (an Explore list's, a chooser's) isn't dropped for
/// room this soon after it came: with a cache the library's own fill, it would go before the
/// UI that wanted it asks for it, and be fetched again without end.
pub const PICTURE_SPARED: Duration = Duration::from_secs(3600);
/// The cast kept for a title, in billing order.
pub const CAST_KEPT: usize = 20;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct GroupId(pub i64);

/// What [`Library::reset_artwork`] did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ArtworkReset {
    /// Matched titles whose artwork is fetched again.
    pub titles: u32,
    /// Titles whose poster or backdrop the user had chosen.
    pub picked: u32,
    /// Pictures' rows dropped.
    pub pictures: u32,
    /// The cache's files those rows named (for the caller to remove).
    pub files: Vec<String>,
    /// The matched groups and their kinds (their items changed: no artwork until fetched).
    pub groups: Vec<(GroupId, TitleKind)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct PictureId(pub i64);

/// Where a group is with TMDB.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum MatchCode {
    Pending,
    Matched,
    Unmatched,
}

impl MatchCode {
    pub fn code(self) -> i64 {
        match self {
            MatchCode::Pending => 0,
            MatchCode::Matched => 1,
            MatchCode::Unmatched => 2,
        }
    }

    pub fn from_code(c: i64) -> MatchCode {
        match c {
            1 => MatchCode::Matched,
            2 => MatchCode::Unmatched,
            _ => MatchCode::Pending,
        }
    }
}

/// A film (1) or a show (2), as the groups and titles keep it.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum TitleKind {
    Film,
    Show,
}

impl TitleKind {
    pub fn code(self) -> i64 {
        match self {
            TitleKind::Film => 1,
            TitleKind::Show => 2,
        }
    }

    pub fn from_code(c: i64) -> TitleKind {
        if c == 2 {
            TitleKind::Show
        } else {
            TitleKind::Film
        }
    }
}

/// A recognised file's group: its key and what is asked of TMDB for it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupKey {
    pub kind: TitleKind,
    pub key: String,
    /// The title or show name parsed from the name: what a search sends.
    pub name: String,
    pub year: Option<u16>,
    pub tmdb: Option<u32>,
    pub imdb: Option<String>,
}

/// The group a recognised film or episode is in; none for a file not recognised. The key is
/// `kind|tmdb:<id>`, else `kind|imdb:<id>`, else `kind|<title in ASCII lower case>|<year>`:
/// what `group_key_sql!` makes of the same columns.
pub fn group_key(what: &Recognised) -> Option<GroupKey> {
    let (kind, name, year, ids) = match what {
        Recognised::Film(f) => (TitleKind::Film, &f.title, f.year, &f.ids),
        Recognised::Episode(e) => (TitleKind::Show, &e.show, e.year, &e.ids),
        Recognised::Unknown { .. } => return None,
    };
    let rest = match (&ids.tmdb, &ids.imdb) {
        (Some(id), _) => format!("tmdb:{id}"),
        (None, Some(id)) => format!("imdb:{id}"),
        (None, None) => format!(
            "{}|{}",
            name.to_ascii_lowercase(),
            year.map(|y| y.to_string()).unwrap_or_default()
        ),
    };
    Some(GroupKey {
        kind,
        key: format!("{}|{rest}", kind.code()),
        name: name.clone(),
        year,
        tmdb: ids.tmdb,
        imdb: ids.imdb.clone(),
    })
}

/// `credits.role`: the cast, a director (a show's creator), a writer.
const ROLE_CAST: i64 = 0;
const ROLE_DIRECTOR: i64 = 1;
const ROLE_WRITER: i64 = 2;

/// A title's people, as the store keeps them ([`Library::credits`]).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Credits {
    pub cast: Vec<Credit>,
    /// A film's directors; a show's creators.
    pub directors: Vec<String>,
    pub writers: Vec<String>,
}

impl Credits {
    /// Into `t`'s people.
    pub fn fill(self, t: &mut TitleMeta) {
        t.cast = self.cast;
        t.directors = self.directors;
        t.writers = self.writers;
    }
}

/// One of a title's people.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Credit {
    pub name: String,
    pub character: Option<String>,
    /// Their portrait's row ([`crate::tmdb::api::PROFILE`]), fetched only when a UI asks.
    pub profile: Option<PictureId>,
}

/// A film or show as TMDB has it, read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TitleMeta {
    pub id: i64,
    pub kind: TitleKind,
    pub tmdb: i64,
    pub imdb: Option<String>,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    /// `YYYY-MM-DD`: a film's release, a show's first air date.
    pub date: Option<String>,
    pub overview: Option<String>,
    /// Minutes.
    pub runtime: Option<u32>,
    pub genres: Vec<String>,
    pub certification: Option<String>,
    pub poster: Option<PictureId>,
    pub backdrop: Option<PictureId>,
    pub logo: Option<PictureId>,
    /// Filled by [`Library::with_credits`].
    pub cast: Vec<Credit>,
    /// A film's directors; a show's creators.
    pub directors: Vec<String>,
    /// A film's writers.
    pub writers: Vec<String>,
    /// MDBList's, once fetched (none of each before).
    pub ratings: super::ratings::RatingsRecord,
}

/// An episode as TMDB has it, read back.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EpisodeMeta {
    pub name: Option<String>,
    pub overview: Option<String>,
    pub date: Option<String>,
    pub runtime: Option<u32>,
    pub still: Option<PictureId>,
}

/// Whether a season's row (`s.`) needs no fetching: fetched since `?3`, and since `?4` if it
/// was still airing then: an episode's day after the day `?5` before it was fetched.
macro_rules! season_fresh {
    () => {
        "s.fetched >= ?3 AND (s.fetched >= ?4 OR NOT EXISTS (SELECT 1 FROM episodes a \
         WHERE a.title = s.title AND a.season = s.number \
         AND a.date > date(s.fetched - ?5, 'unixepoch')))"
    };
}

/// The title's columns as the queries name them (`t.`): what [`read_title`] reads.
macro_rules! title_cols {
    () => {
        "t.id, t.tmdb, t.imdb, t.title, t.original_title, t.year, t.date, t.overview, \
         t.runtime, t.genres, t.certification, t.poster, t.backdrop, t.logo, t.kind"
    };
}

/// The shows there, each one row of its group (`?1` the limit), `$filter` added to the
/// `WHERE` (its parameters from `?2`), in `$order`: what [`read_show`] reads.
macro_rules! shows_sql {
    ($filter:expr, $order:expr) => {
        concat!(
            "SELECT g.id, g.name, g.year, g.state, count(*), count(DISTINCT r.season), \
             max(f.first_seen), ",
            title_cols!(),
            ", ",
            ratings_cols!(),
            " FROM groups g JOIN recognised r ON r.grp = g.id \
             JOIN files f ON f.id = r.file LEFT JOIN titles t ON t.id = g.title \
             LEFT JOIN ratings rt ON rt.kind = t.kind AND rt.tmdb = t.tmdb \
             WHERE g.kind = 2 AND f.missing_since IS NULL",
            $filter,
            " GROUP BY g.id ORDER BY ",
            $order,
            " LIMIT ?1"
        )
    };
}

/// A show from [`shows_sql`]'s row (its people not yet read).
fn read_show(r: &Row<'_>) -> crate::sqlite::Result<ShowEntry> {
    Ok(ShowEntry {
        group: GroupId(r.int(0)?),
        name: r.text(1)?,
        year: small(r.opt_int(2)?),
        state: MatchCode::from_code(r.int(3)?),
        episodes: small(r.opt_int(4)?).unwrap_or(0),
        seasons: small(r.opt_int(5)?).unwrap_or(0),
        added: r.int(6)?,
        title: read_title(r, 7, 22)?,
    })
}

fn small<T: TryFrom<i64>>(v: Option<i64>) -> Option<T> {
    v.and_then(|v| T::try_from(v).ok())
}

/// The title from [`title_cols`] at column `at`, its ratings from `ratings_cols!` at
/// `ratings_at`; none when it is NULL (not matched).
pub(crate) fn read_title(
    r: &Row<'_>,
    at: usize,
    ratings_at: usize,
) -> crate::sqlite::Result<Option<TitleMeta>> {
    let Some(id) = r.opt_int(at)? else {
        return Ok(None);
    };
    let genres = r.text(at + 9)?;
    Ok(Some(TitleMeta {
        id,
        tmdb: r.int(at + 1)?,
        imdb: r.opt_text(at + 2)?,
        title: r.text(at + 3)?,
        original_title: r.opt_text(at + 4)?,
        year: small(r.opt_int(at + 5)?),
        date: r.opt_text(at + 6)?,
        overview: r.opt_text(at + 7)?,
        runtime: small(r.opt_int(at + 8)?),
        genres: genres
            .split('\n')
            .filter(|g| !g.is_empty())
            .map(str::to_string)
            .collect(),
        certification: r.opt_text(at + 10)?,
        poster: r.opt_int(at + 11)?.map(PictureId),
        backdrop: r.opt_int(at + 12)?.map(PictureId),
        logo: r.opt_int(at + 13)?.map(PictureId),
        kind: TitleKind::from_code(r.int(at + 14)?),
        cast: Vec::new(),
        directors: Vec::new(),
        writers: Vec::new(),
        ratings: super::ratings::read_ratings(r, ratings_at)?,
    }))
}

/// The episode's columns (name, overview, date, runtime, still) at `at`; none when not
/// fetched.
pub(crate) fn read_episode(r: &Row<'_>, at: usize) -> crate::sqlite::Result<Option<EpisodeMeta>> {
    let e = EpisodeMeta {
        name: r.opt_text(at)?,
        overview: r.opt_text(at + 1)?,
        date: r.opt_text(at + 2)?,
        runtime: small(r.opt_int(at + 3)?),
        still: r.opt_int(at + 4)?.map(PictureId),
    };
    Ok(
        (e.name.is_some() || e.overview.is_some() || e.date.is_some() || e.still.is_some())
            .then_some(e),
    )
}

/// A picture TMDB names: its path (`/abc.jpg`) and the size to fetch it at (`w342`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureRef {
    pub path: String,
    pub size: &'static str,
}

/// A member of a cast: TMDB's person id, the name, the character played, the portrait.
pub type CastRecord = (i64, String, Option<String>, Option<PictureRef>);
/// A director (or a show's creator): TMDB's person id, the name.
pub type PersonRecord = (i64, String);

/// A title to keep, as TMDB's answer gave it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TitleRecord {
    pub tmdb: i64,
    pub imdb: Option<String>,
    pub title: String,
    pub original_title: Option<String>,
    pub year: Option<u16>,
    pub date: Option<String>,
    pub overview: Option<String>,
    pub runtime: Option<u32>,
    pub genres: Vec<String>,
    pub certification: Option<String>,
    pub poster: Option<PictureRef>,
    pub backdrop: Option<PictureRef>,
    pub logo: Option<PictureRef>,
    /// The top-billed cast: TMDB's person id, name, character.
    pub cast: Vec<CastRecord>,
    /// Directors (a show: its creators): person id, name.
    pub directors: Vec<PersonRecord>,
    /// A film's writers (screenplay, writer): person id, name.
    pub writers: Vec<PersonRecord>,
    /// The TMDB collection a film belongs to (its `belongs_to_collection`), none for a show.
    pub collection: Option<CollectionRecord>,
}

/// A film's collection as its details name it: TMDB's id, its name, its poster and backdrop.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CollectionRecord {
    pub tmdb: i64,
    pub name: String,
    pub poster: Option<PictureRef>,
    pub backdrop: Option<PictureRef>,
}

/// A season to keep, with its episodes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SeasonRecord {
    pub number: u16,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub date: Option<String>,
    pub poster: Option<PictureRef>,
    pub episodes: Vec<EpisodeRecord>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EpisodeRecord {
    pub number: u16,
    pub name: Option<String>,
    pub overview: Option<String>,
    pub date: Option<String>,
    pub runtime: Option<u32>,
    pub still: Option<PictureRef>,
}

/// What the matcher does with a group now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Search for it (never matched, or unmatched and due again).
    Match,
    /// Fetch its title again, by its id (old, or in another language).
    Refresh { tmdb: i64 },
}

/// A group the matcher has work for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GroupTask {
    pub id: GroupId,
    pub kind: TitleKind,
    pub name: String,
    pub year: Option<u16>,
    pub tmdb: Option<u32>,
    pub imdb: Option<String>,
    pub need: Need,
    /// Other names for it, from the folders of one of its files (the nearest first), each
    /// with the year its folder gives: tried after its own name.
    pub alts: Vec<(String, Option<u16>)>,
}

/// A group with a file there (`g` the group).
macro_rules! group_there {
    () => {
        "EXISTS (SELECT 1 FROM recognised r JOIN files f ON f.id = r.file \
     WHERE r.grp = g.id AND f.missing_since IS NULL)"
    };
}
/// A group TMDB is to be asked about now (`g` the group, `t` its title or nulls; `?1` unmatched
/// before then are due, `?2` titles fetched before then, `?3` the language, `?5` a failed
/// refresh before then is due).
macro_rules! group_due {
    () => {
        "(g.state = 0 OR (g.state = 2 AND coalesce(g.tried, 0) < ?1) \
     OR (g.state = 1 AND (t.id IS NULL OR ((t.fetched < ?2 OR t.language != ?3) \
     AND (coalesce(g.tried, 0) <= t.fetched OR g.tried < ?5)))))"
    };
}
/// The titles of the groups with a file there (a subquery).
macro_rules! titles_there {
    () => {
        "(SELECT gg.title FROM groups gg JOIN recognised rr ON rr.grp = gg.id \
     JOIN files ff ON ff.id = rr.file WHERE ff.missing_since IS NULL AND gg.title IS NOT NULL)"
    };
}
/// The collections shown on the box (a subquery of TMDB ids): two or more of their films have
/// a file there (`store::films`).
macro_rules! collections_there {
    () => {
        concat!(
            "(SELECT tt.collection FROM titles tt WHERE tt.kind = 1 \
     AND tt.collection IS NOT NULL AND tt.id IN ",
            titles_there!(),
            " GROUP BY tt.collection HAVING count(DISTINCT tt.id) >= 2)"
        )
    };
}
/// One of the three pictures (`poster`, `backdrop`, `logo`) of every title with a file there
/// and every collection shown (a `SELECT` of picture ids, for a subquery).
macro_rules! own_pictures {
    ($which:literal) => {
        concat!(
            "SELECT tt.",
            $which,
            " FROM titles tt WHERE tt.id IN ",
            titles_there!(),
            " UNION SELECT cc.",
            $which,
            " FROM collections cc WHERE cc.tmdb IN ",
            collections_there!()
        )
    };
}
/// The three pictures of every title there and every collection shown (as [`own_pictures`]).
macro_rules! own_three {
    () => {
        concat!(
            own_pictures!("poster"),
            " UNION ",
            own_pictures!("backdrop"),
            " UNION ",
            own_pictures!("logo")
        )
    };
}
/// The titles there's other pictures: the stills of their episodes, their seasons' posters,
/// their casts' portraits (as [`own_pictures`]).
macro_rules! own_others {
    () => {
        concat!(
            "SELECT ee.still FROM episodes ee WHERE ee.title IN ",
            titles_there!(),
            " UNION SELECT ss.poster FROM seasons ss WHERE ss.title IN ",
            titles_there!(),
            " UNION SELECT pp.profile FROM credits pp WHERE pp.title IN ",
            titles_there!()
        )
    };
}
/// A picture to fetch now (`p` the picture; `?1` the tries, `?3` fetched before then is
/// stale): a UI wants it, or it is a matched title's with a file there (its poster, backdrop
/// or logo, or a still of one of its episodes) or a collection's shown on the box, never
/// fetched or stale. The titles' pictures
/// are collected once (not walked for each picture: a row no title names would walk them
/// all).
macro_rules! picture_due {
    () => {
        concat!(
            "p.failures < ?1 AND ((p.file IS NULL AND p.wanted = 1) \
     OR ((p.file IS NULL AND p.fetched IS NULL OR p.file IS NOT NULL AND p.fetched < ?3) \
     AND p.id IN (",
            own_three!(),
            " UNION SELECT ee.still FROM episodes ee WHERE ee.title IN ",
            titles_there!(),
            ")))"
        )
    };
}
/// The pictures a row names (a title, a season, an episode, an Explore list's film): a
/// subquery, without nulls (`NOT IN` it is never true with one).
macro_rules! pictures_named {
    () => {
        "(SELECT poster FROM titles WHERE poster IS NOT NULL \
     UNION SELECT backdrop FROM titles WHERE backdrop IS NOT NULL \
     UNION SELECT logo FROM titles WHERE logo IS NOT NULL \
     UNION SELECT poster FROM seasons WHERE poster IS NOT NULL \
     UNION SELECT still FROM episodes WHERE still IS NOT NULL \
     UNION SELECT poster FROM explore_items WHERE poster IS NOT NULL \
     UNION SELECT backdrop FROM explore_items WHERE backdrop IS NOT NULL \
     UNION SELECT profile FROM credits WHERE profile IS NOT NULL \
     UNION SELECT poster FROM collections WHERE poster IS NOT NULL \
     UNION SELECT backdrop FROM collections WHERE backdrop IS NOT NULL \
     UNION SELECT logo FROM collections WHERE logo IS NOT NULL)"
    };
}

/// One kind's groups with a file there, as matching has them.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct KindTally {
    pub total: u32,
    pub matched: u32,
    pub unmatched: u32,
    /// Due now: never tried, unmatched a week, or a matched one to fetch again.
    pub to_do: u32,
}

/// Where matching stands ([`Library::match_tally`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MatchTally {
    pub films: KindTally,
    pub shows: KindTally,
    /// Pictures in the cache.
    pub pictures: u32,
    /// Their bytes ([`Library::pictures_bytes`]): what the cache's size is held against.
    pub picture_bytes: u64,
    /// Pictures due ([`Library::pictures_to_fetch`]'s).
    pub pictures_to_fetch: u32,
}

/// What a picture of the library's own is to its title or collection.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Which {
    Poster,
    Backdrop,
    Logo,
    /// A still, a season's poster, a portrait.
    Other,
}

/// A picture of a title there or a collection shown, in the cache
/// ([`Library::own_pictures_kept`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OwnPicture {
    /// The cache's file name.
    pub file: String,
    pub bytes: u64,
    pub which: Which,
}

/// A picture's row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PictureRow {
    pub id: PictureId,
    pub path: String,
    pub size: String,
    /// The cache's file name, once fetched (and not dropped since).
    pub file: Option<String>,
    pub failures: i64,
    /// A UI asked for it.
    pub wanted: bool,
    /// When it was last used, as written ([`PICTURE_USED_EVERY`]); 0: never.
    pub used: i64,
}

impl PictureRow {
    /// Whether its use at `now` is to be written ([`Library::touch_picture`]).
    pub fn use_due(&self, now: i64) -> bool {
        self.used < now - to_i64(PICTURE_USED_EVERY.as_secs())
    }
}

/// A show on the box, its episodes as one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ShowEntry {
    pub group: GroupId,
    pub name: String,
    pub year: Option<u16>,
    pub state: MatchCode,
    pub episodes: u32,
    pub seasons: u16,
    /// When its newest episode was first seen.
    pub added: i64,
    pub title: Option<TitleMeta>,
}

/// A season of a show as TMDB has it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SeasonMeta {
    pub number: u16,
    pub name: Option<String>,
    pub poster: Option<PictureId>,
}

fn read_picture(r: &Row<'_>) -> crate::sqlite::Result<PictureRow> {
    Ok(PictureRow {
        id: PictureId(r.int(0)?),
        path: r.text(1)?,
        size: r.text(2)?,
        file: r.opt_text(3)?,
        failures: r.int(4)?,
        wanted: r.int(5)? != 0,
        used: r.opt_int(6)?.unwrap_or(0),
    })
}

impl Library {
    // ---- groups ----

    /// The group of `k`, made if new; a show's that was matched to the same title as another
    /// is that title's one group (the module's comment).
    pub(crate) fn group_for(&mut self, k: &GroupKey) -> Result<GroupId> {
        if let Some(id) = self
            .stmt(
                "SELECT coalesce((SELECT min(o.id) FROM groups o WHERE g.kind = 2 \
                 AND o.kind = 2 AND o.title = g.title), g.id) FROM groups g WHERE g.key = ?1",
            )?
            .query_one(&[Value::Text(&k.key)], |r| r.int(0))?
        {
            return Ok(GroupId(id));
        }
        let int = |v: Option<i64>| v.map_or(Value::Null, Value::Int);
        self.stmt(
            "INSERT INTO groups (kind, key, name, year, tmdb_hint, imdb_hint) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
        )?
        .execute(&[
            Value::Int(k.kind.code()),
            Value::Text(&k.key),
            Value::Text(&k.name),
            int(k.year.map(i64::from)),
            int(k.tmdb.map(i64::from)),
            k.imdb.as_deref().map_or(Value::Null, Value::Text),
        ])?;
        Ok(GroupId(self.conn.last_insert_rowid()))
    }

    /// The groups with a file there that need TMDB now, at most `limit`: those never tried
    /// first, then those unmatched since before `now` less [`RETRY_UNMATCHED`], then the
    /// matched ones fetched before `now` less [`REFRESH_AFTER`] or in another language than
    /// `language` (one whose refresh failed since: after [`RETRY_REFRESH`]).
    pub fn groups_to_match(
        &mut self,
        now: i64,
        language: &str,
        limit: usize,
    ) -> Result<Vec<GroupTask>> {
        let retry = now - to_i64(RETRY_UNMATCHED.as_secs());
        let refresh = now - to_i64(REFRESH_AFTER.as_secs());
        let refresh_retry = now - to_i64(RETRY_REFRESH.as_secs());
        let mut tasks = self
            .stmt(concat!(
                "SELECT g.id, g.kind, g.name, g.year, g.tmdb_hint, g.imdb_hint, g.state, t.tmdb \
                 FROM groups g LEFT JOIN titles t ON t.id = g.title WHERE ",
                group_there!(),
                " AND ",
                group_due!(),
                " ORDER BY g.state, g.id LIMIT ?4"
            ))?
            .query(
                &[
                    Value::Int(retry),
                    Value::Int(refresh),
                    Value::Text(language),
                    Value::Int(to_i64(limit as u64)),
                    Value::Int(refresh_retry),
                ],
                |r| {
                    let state = MatchCode::from_code(r.int(6)?);
                    let need = match (state, r.opt_int(7)?) {
                        (MatchCode::Matched, Some(tmdb)) => Need::Refresh { tmdb },
                        (MatchCode::Matched | MatchCode::Pending | MatchCode::Unmatched, _) => {
                            Need::Match
                        }
                    };
                    Ok(GroupTask {
                        id: GroupId(r.int(0)?),
                        kind: TitleKind::from_code(r.int(1)?),
                        name: r.text(2)?,
                        year: small(r.opt_int(3)?),
                        tmdb: small(r.opt_int(4)?),
                        imdb: r.opt_text(5)?,
                        need,
                        alts: Vec::new(),
                    })
                },
            )?;
        for t in &mut tasks {
            if t.need == Need::Match {
                t.alts = self.folder_titles_of(t.id)?;
            }
        }
        Ok(tasks)
    }

    /// How many groups with a file there TMDB was never asked about (new arrivals; at a first
    /// scan, every title), counted to `most`.
    pub fn groups_never_tried(&mut self, most: usize) -> Result<usize> {
        let n = self
            .stmt(concat!(
                "SELECT count(*) FROM (SELECT 1 FROM groups g WHERE g.state = 0 AND ",
                group_there!(),
                " LIMIT ?1)"
            ))?
            .query_one(&[Value::Int(to_i64(most as u64))], |r| r.int(0))?;
        Ok(usize::try_from(n.unwrap_or(0)).unwrap_or(0))
    }

    /// The titles the folders of one of the group's files name (its first file there).
    fn folder_titles_of(&mut self, group: GroupId) -> Result<Vec<(String, Option<u16>)>> {
        let paths = self
            .stmt(
                "SELECT f.path FROM recognised r JOIN files f ON f.id = r.file \
                 WHERE r.grp = ?1 AND f.missing_since IS NULL ORDER BY f.id LIMIT 1",
            )?
            .query(&[Value::Int(group.0)], |r| r.blob(0))?;
        Ok(paths
            .first()
            .map(|p| crate::recognise::folder_titles(&String::from_utf8_lossy(p)))
            .unwrap_or_default())
    }

    /// The group is matched to the title `title`, at `now`. The files of every group of a show
    /// so matched become the lowest one's (the module's comment): that one, if any moved. The
    /// marks that wait for the title are put on its files.
    pub fn set_matched(&mut self, group: GroupId, title: i64, now: i64) -> Result<Option<GroupId>> {
        self.transaction(|lib| {
            lib.stmt("UPDATE groups SET state = 1, title = ?2, tried = ?3 WHERE id = ?1")?
                .execute(&[Value::Int(group.0), Value::Int(title), Value::Int(now)])?;
            let Some(one) = lib
                .stmt("SELECT min(id) FROM groups WHERE kind = 2 AND title = ?1")?
                .query_one(&[Value::Int(title)], |r| r.opt_int(0))?
                .flatten()
            else {
                lib.settle_group(group.0)?;
                return Ok(None);
            };
            let moved = lib
                .stmt(
                    "UPDATE recognised SET grp = ?1 WHERE grp IN \
                     (SELECT id FROM groups WHERE kind = 2 AND title = ?2 AND id != ?1)",
                )?
                .execute(&[Value::Int(one), Value::Int(title)])?;
            lib.settle_group(one)?;
            Ok((moved > 0).then_some(GroupId(one)))
        })
    }

    /// No clear answer for the group, at `now`: tried again after [`RETRY_UNMATCHED`].
    pub fn set_unmatched(&mut self, group: GroupId, now: i64) -> Result<()> {
        self.stmt("UPDATE groups SET state = 2, title = NULL, tried = ?2 WHERE id = ?1")?
            .execute(&[Value::Int(group.0), Value::Int(now)])?;
        Ok(())
    }

    /// A refresh of the matched group failed at `now` (not a 404): it keeps its title, and
    /// is tried again after [`RETRY_REFRESH`] (a `tried` after its title's `fetched` says so).
    pub fn refresh_failed(&mut self, group: GroupId, now: i64) -> Result<()> {
        // after its title's `fetched` even within the same second, so it isn't due at once
        self.stmt(
            "UPDATE groups SET tried = max(?2, coalesce((SELECT t.fetched FROM titles t \
             WHERE t.id = groups.title), 0) + 1) WHERE id = ?1 AND state = 1",
        )?
        .execute(&[Value::Int(group.0), Value::Int(now)])?;
        Ok(())
    }

    /// The group's match state.
    pub fn group_state(&mut self, group: GroupId) -> Result<Option<MatchCode>> {
        Ok(self
            .stmt("SELECT state FROM groups WHERE id = ?1")?
            .query_one(&[Value::Int(group.0)], |r| r.int(0))?
            .map(MatchCode::from_code))
    }

    /// The files of the group there now.
    pub fn files_of_group(&mut self, group: GroupId) -> Result<Vec<FileId>> {
        Ok(self
            .stmt(
                "SELECT f.id FROM recognised r JOIN files f ON f.id = r.file \
                 WHERE r.grp = ?1 AND f.missing_since IS NULL ORDER BY f.id",
            )?
            .query(&[Value::Int(group.0)], |r| r.int(0).map(FileId))?)
    }

    /// The episodes of the show `group` in season `season` there now (none: those known by
    /// their date only), as [`Library::episodes_of`] has them.
    pub fn files_of_season(&mut self, group: GroupId, season: Option<u16>) -> Result<Vec<FileId>> {
        Ok(self
            .stmt(
                "SELECT f.id FROM recognised r JOIN files f ON f.id = r.file \
                 WHERE r.grp = ?1 AND r.kind = 2 AND f.missing_since IS NULL \
                 AND r.season IS ?2 ORDER BY f.id",
            )?
            .query(
                &[
                    Value::Int(group.0),
                    season.map_or(Value::Null, |s| Value::Int(i64::from(s))),
                ],
                |r| r.int(0).map(FileId),
            )?)
    }

    /// The title `group` is matched to: its id here, its kind and its TMDB id.
    pub fn title_ref_of_group(&mut self, group: GroupId) -> Result<Option<(i64, TitleKind, i64)>> {
        Ok(self
            .stmt(
                "SELECT t.id, t.kind, t.tmdb FROM groups g JOIN titles t ON t.id = g.title \
                 WHERE g.id = ?1 AND g.state = 1",
            )?
            .query_one(&[Value::Int(group.0)], |r| {
                Ok((r.int(0)?, TitleKind::from_code(r.int(1)?), r.int(2)?))
            })?)
    }

    /// The TMDB id and the year of the title that `key`'s group ([`group_key`]) is matched to.
    pub(crate) fn title_of_key(&mut self, key: &str) -> Result<Option<(i64, Option<u16>)>> {
        Ok(self
            .stmt(
                "SELECT t.tmdb, t.year FROM groups g JOIN titles t ON t.id = g.title \
                 WHERE g.key = ?1 AND g.state = 1",
            )?
            .query_one(&[Value::Text(key)], |r| {
                Ok((r.int(0)?, small(r.opt_int(1)?)))
            })?)
    }

    /// The group's title, if matched.
    pub fn title_of_group(&mut self, group: GroupId) -> Result<Option<i64>> {
        Ok(self
            .stmt("SELECT title FROM groups WHERE id = ?1 AND state = 1")?
            .query_one(&[Value::Int(group.0)], |r| r.opt_int(0))?
            .flatten())
    }

    // ---- titles ----

    /// Keeps a title of `kind` fetched in `language` at `now` (made, or the one with its TMDB
    /// id replaced), with its pictures' rows and its people; returns its id. A new backdrop
    /// in place of one in the cache takes the old one's row when nothing else names it
    /// ([`Library::backdrop_in_place`]): the old file is shown until the new one replaces it.
    pub fn put_title(
        &mut self,
        kind: TitleKind,
        t: &TitleRecord,
        language: &str,
        now: i64,
    ) -> Result<i64> {
        self.transaction(|lib| {
            let poster = lib.picture_ref(t.poster.as_ref())?;
            let backdrop = match t.backdrop.as_ref() {
                Some(new) => match lib.backdrop_in_place(kind, t.tmdb, new, now)? {
                    Some(id) => Some(id),
                    None => lib.picture_ref(Some(new))?,
                },
                None => None,
            };
            let logo = lib.picture_ref(t.logo.as_ref())?;
            let int = |v: Option<i64>| v.map_or(Value::Null, Value::Int);
            fn text(v: &Option<String>) -> Value<'_> {
                v.as_deref().map_or(Value::Null, Value::Text)
            }
            let genres = t.genres.join("\n");
            let pic = |p: Option<PictureId>| int(p.map(|p| p.0));
            lib.stmt(
                "INSERT INTO titles (kind, tmdb, imdb, title, original_title, year, date, \
                 overview, runtime, genres, certification, poster, backdrop, logo, language, \
                 fetched) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, \
                 ?15, ?16) \
                 ON CONFLICT (kind, tmdb) DO UPDATE SET imdb = excluded.imdb, \
                 title = excluded.title, original_title = excluded.original_title, \
                 year = excluded.year, date = excluded.date, overview = excluded.overview, \
                 runtime = excluded.runtime, genres = excluded.genres, \
                 certification = excluded.certification, \
                 poster = CASE WHEN titles.poster_picked = 1 AND titles.poster IS NOT NULL \
                 THEN titles.poster ELSE excluded.poster END, \
                 backdrop = CASE WHEN titles.backdrop_picked = 1 \
                 AND titles.backdrop IS NOT NULL THEN titles.backdrop \
                 ELSE excluded.backdrop END, logo = excluded.logo, \
                 language = excluded.language, fetched = excluded.fetched",
            )?
            .execute(&[
                Value::Int(kind.code()),
                Value::Int(t.tmdb),
                text(&t.imdb),
                Value::Text(&t.title),
                text(&t.original_title),
                int(t.year.map(i64::from)),
                text(&t.date),
                text(&t.overview),
                int(t.runtime.map(i64::from)),
                Value::Text(&genres),
                text(&t.certification),
                pic(poster),
                pic(backdrop),
                pic(logo),
                Value::Text(language),
                Value::Int(now),
            ])?;
            let id = lib
                .stmt("SELECT id FROM titles WHERE kind = ?1 AND tmdb = ?2")?
                .query_one(&[Value::Int(kind.code()), Value::Int(t.tmdb)], |r| r.int(0))?
                .unwrap_or(0);
            let collection = match &t.collection {
                Some(c) => Some(lib.collection_named(c, language)?),
                None => None,
            };
            lib.stmt("UPDATE titles SET collection = ?2 WHERE id = ?1")?
                .execute(&[Value::Int(id), int(collection)])?;
            lib.stmt("DELETE FROM credits WHERE title = ?1")?
                .execute(&[Value::Int(id)])?;
            let people = t
                .cast
                .iter()
                .take(CAST_KEPT)
                .map(|(p, n, c, pic)| (ROLE_CAST, *p, n, c.as_deref(), pic.as_ref()))
                .chain(
                    t.directors
                        .iter()
                        .map(|(p, n)| (ROLE_DIRECTOR, *p, n, None, None)),
                )
                .chain(
                    t.writers
                        .iter()
                        .map(|(p, n)| (ROLE_WRITER, *p, n, None, None)),
                );
            let mut ord: HashMap<i64, i64> = HashMap::new();
            for (role, person, name, character, portrait) in people {
                let profile = lib.picture_ref(portrait)?;
                lib.stmt(
                    "INSERT INTO people (id, name) VALUES (?1, ?2) \
                     ON CONFLICT (id) DO UPDATE SET name = excluded.name",
                )?
                .execute(&[Value::Int(person), Value::Text(name)])?;
                let n = ord.entry(role).or_insert(0);
                lib.stmt(
                    "INSERT INTO credits (title, role, ord, person, character, profile) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?
                .execute(&[
                    Value::Int(id),
                    Value::Int(role),
                    Value::Int(*n),
                    Value::Int(person),
                    character.map_or(Value::Null, Value::Text),
                    profile.map_or(Value::Null, |p| Value::Int(p.0)),
                ])?;
                *n += 1;
            }
            lib.settle_picked(id, kind, t.tmdb)?;
            Ok(id)
        })
    }

    /// The row of the title's backdrop taken to the `new` one in its place, when the title
    /// (of `kind`, TMDB id `tmdb`) has one the user didn't pick, of `new`'s size, of another
    /// path, with a file in the cache, named by nothing else, and no row of `new` is there
    /// yet: its path is `new`'s and it is due to be fetched (as a refresh is,
    /// [`Library::pictures_to_fetch`]), its file kept and shown until the new one replaces it
    /// (as [`Library::use_backdrop_size`] keeps it). None otherwise (the caller makes or finds
    /// `new`'s row; the old one, named by nothing, goes with its file later).
    fn backdrop_in_place(
        &mut self,
        kind: TitleKind,
        tmdb: i64,
        new: &PictureRef,
        now: i64,
    ) -> Result<Option<PictureId>> {
        let old = self
            .stmt(
                "SELECT p.id FROM titles t JOIN pictures p ON p.id = t.backdrop \
                 WHERE t.kind = ?1 AND t.tmdb = ?2 AND t.backdrop_picked = 0 \
                 AND p.file IS NOT NULL AND p.size = ?3 AND p.path != ?4",
            )?
            .query_one(
                &[
                    Value::Int(kind.code()),
                    Value::Int(tmdb),
                    Value::Text(new.size),
                    Value::Text(&new.path),
                ],
                |r| r.int(0),
            )?;
        let Some(old) = old else {
            return Ok(None);
        };
        let there = self
            .stmt("SELECT id FROM pictures WHERE path = ?1 AND size = ?2")?
            .query_one(&[Value::Text(&new.path), Value::Text(new.size)], |r| {
                r.int(0)
            })?;
        let named = self
            .stmt(
                "SELECT (SELECT count(*) FROM titles WHERE poster = ?1 OR backdrop = ?1 \
                 OR logo = ?1) + (SELECT count(*) FROM seasons WHERE poster = ?1) \
                 + (SELECT count(*) FROM episodes WHERE still = ?1) \
                 + (SELECT count(*) FROM explore_items WHERE poster = ?1 OR backdrop = ?1) \
                 + (SELECT count(*) FROM credits WHERE profile = ?1) \
                 + (SELECT count(*) FROM collections WHERE poster = ?1 OR backdrop = ?1 \
                 OR logo = ?1)",
            )?
            .query_one(&[Value::Int(old)], |r| r.int(0))?
            .unwrap_or(0);
        if there.is_some() || named != 1 {
            return Ok(None);
        }
        // stale for a refresh, not old enough for `drop_old_pictures`
        let stale = now - to_i64(REFRESH_AFTER.as_secs()) - 1;
        self.stmt("UPDATE pictures SET path = ?2, fetched = ?3, failures = 0 WHERE id = ?1")?
            .execute(&[Value::Int(old), Value::Text(&new.path), Value::Int(stale)])?;
        Ok(Some(PictureId(old)))
    }

    /// A season TMDB gave no answer for this time, kept as it was fetched before in
    /// `language`: asked again as if fetched at `now`. False when there is none to keep.
    pub fn keep_season(
        &mut self,
        title: i64,
        number: u16,
        language: &str,
        now: i64,
    ) -> Result<bool> {
        let kept = self
            .stmt(
                "UPDATE seasons SET fetched = ?4 WHERE title = ?1 AND number = ?2 \
                 AND language = ?3 AND EXISTS (SELECT 1 FROM episodes e \
                 WHERE e.title = ?1 AND e.season = ?2)",
            )?
            .execute(&[
                Value::Int(title),
                Value::Int(i64::from(number)),
                Value::Text(language),
                Value::Int(now),
            ])?;
        Ok(kept > 0)
    }

    /// Keeps a show's season fetched in `language` at `now`, with its episodes.
    pub fn put_season(
        &mut self,
        title: i64,
        s: &SeasonRecord,
        language: &str,
        now: i64,
    ) -> Result<()> {
        self.transaction(|lib| {
            let poster = lib.picture_ref(s.poster.as_ref())?;
            let int = |v: Option<i64>| v.map_or(Value::Null, Value::Int);
            fn text(v: &Option<String>) -> Value<'_> {
                v.as_deref().map_or(Value::Null, Value::Text)
            }
            lib.stmt(
                "INSERT OR REPLACE INTO seasons (title, number, name, overview, date, poster, \
                 language, fetched) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            )?
            .execute(&[
                Value::Int(title),
                Value::Int(i64::from(s.number)),
                text(&s.name),
                text(&s.overview),
                text(&s.date),
                int(poster.map(|p| p.0)),
                Value::Text(language),
                Value::Int(now),
            ])?;
            lib.stmt("DELETE FROM episodes WHERE title = ?1 AND season = ?2")?
                .execute(&[Value::Int(title), Value::Int(i64::from(s.number))])?;
            for e in &s.episodes {
                let still = lib.picture_ref(e.still.as_ref())?;
                lib.stmt(
                    "INSERT OR REPLACE INTO episodes (title, season, number, name, overview, \
                     date, runtime, still) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                )?
                .execute(&[
                    Value::Int(title),
                    Value::Int(i64::from(s.number)),
                    Value::Int(i64::from(e.number)),
                    text(&e.name),
                    text(&e.overview),
                    text(&e.date),
                    int(e.runtime.map(i64::from)),
                    int(still.map(|p| p.0)),
                ])?;
            }
            Ok(())
        })
    }

    /// The seasons of the group's episodes there now that its title doesn't have fetched in
    /// `language` since `now` less [`REFRESH_AFTER`] (one still airing: [`REFRESH_AIRING`]);
    /// none for a group that isn't a matched show.
    pub fn seasons_needed(&mut self, group: GroupId, language: &str, now: i64) -> Result<Vec<u16>> {
        let rows = self
            .stmt(concat!(
                "SELECT DISTINCT r.season FROM recognised r JOIN files f ON f.id = r.file \
                 JOIN groups g ON g.id = r.grp \
                 WHERE r.grp = ?1 AND g.state = 1 AND g.kind = 2 AND f.missing_since IS NULL \
                 AND r.season IS NOT NULL AND NOT EXISTS (SELECT 1 FROM seasons s \
                 WHERE s.title = g.title AND s.number = r.season AND s.language = ?2 AND ",
                season_fresh!(),
                ") ORDER BY r.season"
            ))?
            .query(
                &[
                    Value::Int(group.0),
                    Value::Text(language),
                    Value::Int(now - to_i64(REFRESH_AFTER.as_secs())),
                    Value::Int(now - to_i64(REFRESH_AIRING.as_secs())),
                    Value::Int(to_i64(AIRED_LATELY.as_secs())),
                ],
                |r| r.int(0),
            )?;
        Ok(rows
            .into_iter()
            .filter_map(|n| u16::try_from(n).ok())
            .collect())
    }

    /// The seasons a show's title has, by number.
    pub fn seasons_of(&mut self, title: i64) -> Result<Vec<SeasonMeta>> {
        Ok(self
            .stmt("SELECT number, name, poster FROM seasons WHERE title = ?1 ORDER BY number")?
            .query(&[Value::Int(title)], |r| {
                Ok(SeasonMeta {
                    number: small(r.opt_int(0)?).unwrap_or(0),
                    name: r.opt_text(1)?,
                    poster: r.opt_int(2)?.map(PictureId),
                })
            })?)
    }

    /// Fills the cast, directors and writers of the items' titles (one read per title).
    pub fn with_credits(&mut self, mut items: Vec<Item>) -> Result<Vec<Item>> {
        let mut seen: HashMap<i64, Credits> = HashMap::new();
        for item in &mut items {
            let Some(t) = item.title.as_mut() else {
                continue;
            };
            let c = match seen.entry(t.id) {
                std::collections::hash_map::Entry::Occupied(e) => e.into_mut(),
                std::collections::hash_map::Entry::Vacant(e) => e.insert(self.credits(t.id)?),
            };
            c.clone().fill(t);
        }
        Ok(items)
    }

    /// A title's cast, directors (a show's creators) and writers, in order.
    pub fn credits(&mut self, title: i64) -> Result<Credits> {
        #[cfg(test)]
        {
            self.reads.credits += 1;
        }
        let rows = self
            .stmt(
                "SELECT c.role, p.name, c.character, c.profile FROM credits c \
                 JOIN people p ON p.id = c.person WHERE c.title = ?1 ORDER BY c.role, c.ord",
            )?
            .query(&[Value::Int(title)], |r| {
                Ok((
                    r.int(0)?,
                    r.text(1)?,
                    r.opt_text(2)?,
                    r.opt_int(3)?.map(PictureId),
                ))
            })?;
        let mut c = Credits::default();
        for (role, name, character, profile) in rows {
            match role {
                ROLE_CAST => c.cast.push(Credit {
                    name,
                    character,
                    profile,
                }),
                ROLE_DIRECTOR => c.directors.push(name),
                _ => c.writers.push(name),
            }
        }
        Ok(c)
    }

    // ---- shows grouped ----

    /// Every show there, in `order`, at most `limit`.
    pub fn show_list(&mut self, order: super::Order, limit: usize) -> Result<Vec<ShowEntry>> {
        let params = [Value::Int(to_i64(limit as u64))];
        let stmt = match order {
            super::Order::Title => self.stmt(shows_sql!(
                "",
                "coalesce(t.title, g.name) COLLATE NOCASE, g.year, g.id"
            ))?,
            super::Order::Year => self.stmt(shows_sql!(
                "",
                "coalesce(t.year, g.year) IS NULL, coalesce(t.year, g.year) DESC, \
                 coalesce(t.title, g.name) COLLATE NOCASE, g.id"
            ))?,
            super::Order::Added => {
                self.stmt(shows_sql!("", "max(f.first_seen) DESC, g.id DESC"))?
            }
            super::Order::Runtime => self.stmt(shows_sql!(
                "",
                "t.runtime IS NULL, t.runtime DESC, coalesce(t.title, g.name) COLLATE NOCASE, \
                 g.id"
            ))?,
            super::Order::Rating => self.stmt(shows_sql!(
                "",
                concat!(
                    by_audience!(),
                    ", coalesce(t.title, g.name) COLLATE NOCASE, g.year, g.id"
                )
            ))?,
        };
        let shows = stmt.query(&params, read_show)?;
        self.with_show_credits(shows)
    }

    /// The shows' titles with their people.
    fn with_show_credits(&mut self, shows: Vec<ShowEntry>) -> Result<Vec<ShowEntry>> {
        let mut out = Vec::with_capacity(shows.len());
        for mut s in shows {
            if let Some(t) = s.title.as_mut() {
                self.credits(t.id)?.fill(t);
            }
            out.push(s);
        }
        Ok(out)
    }

    /// The show `group`, as [`Library::show_list`] has it; none if it has no episode there.
    pub fn show(&mut self, group: GroupId) -> Result<Option<ShowEntry>> {
        let shows = self
            .stmt(shows_sql!(" AND g.id = ?2", "g.id"))?
            .query(&[Value::Int(1), Value::Int(group.0)], read_show)?;
        Ok(self.with_show_credits(shows)?.into_iter().next())
    }

    /// The show `group`'s episodes there, in order (season, episode, date, path).
    pub fn episodes_of(&mut self, group: GroupId) -> Result<Vec<Item>> {
        let items = self
            .stmt(item_query!(
                "WHERE r.grp = ?1 AND r.kind = 2 AND f.missing_since IS NULL \
                 ORDER BY r.season IS NULL, r.season, r.episode, r.air_date, f.path"
            ))?
            .query(&[Value::Int(group.0)], read_item)?;
        self.with_credits(items)
    }

    /// The files of a shelf not recognised as films or episodes (they go where their place
    /// says), by name, at most `limit`.
    pub fn unrecognised_of(&mut self, kind: super::Kind, limit: usize) -> Result<Vec<Item>> {
        let code = match kind {
            super::Kind::Films => 1,
            super::Kind::Shows => 2,
        };
        Ok(self
            .stmt(item_query!(
                "WHERE f.missing_since IS NULL AND (r.kind = 0 OR r.kind IS NULL) AND \
                 (CASE WHEN p.kind != 0 THEN p.kind WHEN p.detected != 0 THEN p.detected \
                 ELSE 1 END) = ?1 ORDER BY r.title COLLATE NOCASE, f.path LIMIT ?2"
            ))?
            .query(
                &[Value::Int(code), Value::Int(to_i64(limit as u64))],
                read_item,
            )?)
    }

    // ---- pictures ----

    /// The row of a picture TMDB names, made if new; none for none.
    pub(crate) fn picture_ref(&mut self, p: Option<&PictureRef>) -> Result<Option<PictureId>> {
        match p {
            Some(p) => self.picture_at(&p.path, p.size),
            None => Ok(None),
        }
    }

    pub(super) fn picture_at(&mut self, path: &str, size: &str) -> Result<Option<PictureId>> {
        self.stmt("INSERT INTO pictures (path, size) VALUES (?1, ?2) ON CONFLICT DO NOTHING")?
            .execute(&[Value::Text(path), Value::Text(size)])?;
        Ok(self
            .stmt("SELECT id FROM pictures WHERE path = ?1 AND size = ?2")?
            .query_one(&[Value::Text(path), Value::Text(size)], |r| r.int(0))?
            .map(PictureId))
    }

    /// The rows of the pictures TMDB names (made if new), in their order.
    pub fn picture_rows(&mut self, refs: &[PictureRef]) -> Result<Vec<PictureId>> {
        self.transaction(|lib| {
            let mut out = Vec::with_capacity(refs.len());
            for r in refs {
                out.extend(lib.picture_ref(Some(r))?);
            }
            Ok(out)
        })
    }

    /// The user's choice of a title's poster, its backdrop, or both (each a picture of the
    /// given size's kind, as [`Library::picture_rows`] made it): kept when the title is
    /// fetched again. False if a picture isn't known or isn't of its kind (nothing set).
    pub fn set_artwork(
        &mut self,
        title: i64,
        poster: Option<PictureId>,
        backdrop: Option<PictureId>,
        sizes: (&str, &str),
    ) -> Result<bool> {
        self.transaction(|lib| {
            for (pic, size) in [(poster, sizes.0), (backdrop, sizes.1)] {
                if let Some(p) = pic
                    && lib.picture(p)?.is_none_or(|row| row.size != size)
                {
                    return Ok(false);
                }
            }
            if let Some(p) = poster {
                lib.stmt("UPDATE titles SET poster = ?2, poster_picked = 1 WHERE id = ?1")?
                    .execute(&[Value::Int(title), Value::Int(p.0)])?;
            }
            if let Some(p) = backdrop {
                lib.stmt("UPDATE titles SET backdrop = ?2, backdrop_picked = 1 WHERE id = ?1")?
                    .execute(&[Value::Int(title), Value::Int(p.0)])?;
            }
            Ok(true)
        })
    }

    /// The titles' backdrops moved to `size` (the image server's) at `now` when they are at
    /// another: each row taken to the new size and due to be fetched again
    /// ([`Library::pictures_to_fetch`]), its file (of the old size) kept and shown until the
    /// new one replaces it (as a refresh does: the fetch removes a file of another name); a
    /// title whose backdrop has a row at `size` already points at that one instead (the old
    /// row's file dropped at the next [`Library::drop_old_pictures`]). A picked backdrop
    /// stays picked. Once for each new size: the size the rows are at is kept (`state`), and
    /// nothing is done while it is `size`. Returns the matched groups whose title now points
    /// at another row (their items changed), with their kinds.
    pub fn use_backdrop_size(&mut self, size: &str, now: i64) -> Result<Vec<(GroupId, TitleKind)>> {
        // stale for a refresh, not old enough for `drop_old_pictures`
        let stale = now - to_i64(REFRESH_AFTER.as_secs()) - 1;
        self.transaction(|lib| {
            if lib.backdrop_size()? == size {
                return Ok(Vec::new());
            }
            let rows = lib
                .stmt(
                    "SELECT DISTINCT p.id, p.path FROM pictures p JOIN titles t \
                     ON t.backdrop = p.id WHERE p.size != ?1 ORDER BY p.id",
                )?
                .query(&[Value::Text(size)], |r| Ok((r.int(0)?, r.text(1)?)))?;
            let mut moved: Vec<i64> = Vec::new();
            for (id, path) in rows {
                let there = lib
                    .stmt("SELECT id FROM pictures WHERE path = ?1 AND size = ?2")?
                    .query_one(&[Value::Text(&path), Value::Text(size)], |r| r.int(0))?;
                match there {
                    Some(to) => {
                        moved.extend(
                            lib.stmt("SELECT id FROM titles WHERE backdrop = ?1")?
                                .query(&[Value::Int(id)], |r| r.int(0))?,
                        );
                        lib.stmt("UPDATE titles SET backdrop = ?2 WHERE backdrop = ?1")?
                            .execute(&[Value::Int(id), Value::Int(to)])?;
                        lib.stmt("UPDATE pictures SET fetched = NULL WHERE id = ?1")?
                            .execute(&[Value::Int(id)])?;
                        lib.stmt("UPDATE pictures SET failures = 0 WHERE id = ?1")?
                            .execute(&[Value::Int(to)])?;
                    }
                    None => {
                        lib.stmt(
                            "UPDATE pictures SET size = ?2, failures = 0, fetched = CASE \
                             WHEN file IS NULL THEN NULL ELSE ?3 END WHERE id = ?1",
                        )?
                        .execute(&[
                            Value::Int(id),
                            Value::Text(size),
                            Value::Int(stale),
                        ])?;
                    }
                }
            }
            lib.stmt(
                "INSERT INTO state (key, value) VALUES ('backdrop_size', ?1) \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            )?
            .execute(&[Value::Text(size)])?;
            // the collections' backdrops chosen again at the new size, at the next round
            lib.stmt("UPDATE collections SET fetched = NULL")?
                .execute(&[])?;
            let mut groups = Vec::new();
            for title in moved {
                for g in lib
                    .stmt("SELECT id, kind FROM groups WHERE title = ?1 AND state = 1")?
                    .query(&[Value::Int(title)], |r| {
                        Ok((GroupId(r.int(0)?), TitleKind::from_code(r.int(1)?)))
                    })?
                {
                    if !groups.contains(&g) {
                        groups.push(g);
                    }
                }
            }
            Ok(groups)
        })
    }

    /// The image server's size the titles' backdrops are at ([`Library::use_backdrop_size`]'s;
    /// `original` before it ever ran: where schema step 7 left them).
    pub fn backdrop_size(&mut self) -> Result<String> {
        Ok(self
            .stmt("SELECT value FROM state WHERE key = 'backdrop_size'")?
            .query_one(&[], |r| r.text(0))?
            .unwrap_or_else(|| "original".to_string()))
    }

    /// A picture the image server has no `size` of where it has the picture: the row taken
    /// to `size`, to fetch (wanted still if it was), or, when a row of `size` is there
    /// already, the titles pointed at that one and this row dropped. Returns that other row
    /// if so, and the cache's file this row had (for the caller to remove).
    pub fn resize_picture(
        &mut self,
        id: PictureId,
        size: &str,
    ) -> Result<(Option<PictureId>, Option<String>)> {
        self.transaction(|lib| {
            let Some(row) = lib.picture(id)? else {
                return Ok((None, None));
            };
            let there = lib
                .stmt("SELECT id FROM pictures WHERE path = ?1 AND size = ?2 AND id != ?3")?
                .query_one(
                    &[Value::Text(&row.path), Value::Text(size), Value::Int(id.0)],
                    |r| r.int(0),
                )?;
            match there {
                Some(to) => {
                    lib.stmt("UPDATE titles SET backdrop = ?2 WHERE backdrop = ?1")?
                        .execute(&[Value::Int(id.0), Value::Int(to)])?;
                    lib.stmt("UPDATE explore_items SET backdrop = ?2 WHERE backdrop = ?1")?
                        .execute(&[Value::Int(id.0), Value::Int(to)])?;
                    lib.stmt("DELETE FROM pictures WHERE id = ?1")?
                        .execute(&[Value::Int(id.0)])?;
                    Ok((Some(PictureId(to)), row.file))
                }
                None => {
                    lib.stmt(
                        "UPDATE pictures SET size = ?2, file = NULL, bytes = 0, fetched = NULL, \
                         failures = 0 WHERE id = ?1",
                    )?
                    .execute(&[Value::Int(id.0), Value::Text(size)])?;
                    Ok((None, row.file))
                }
            }
        })
    }

    pub fn picture(&mut self, id: PictureId) -> Result<Option<PictureRow>> {
        Ok(self
            .stmt(
                "SELECT id, path, size, file, failures, wanted, last_used FROM pictures \
                 WHERE id = ?1",
            )?
            .query_one(&[Value::Int(id.0)], read_picture)?)
    }

    /// A picture asked for and not there: the fetcher takes the wanted ones first.
    pub fn want_picture(&mut self, id: PictureId) -> Result<()> {
        self.stmt("UPDATE pictures SET wanted = 1 WHERE id = ?1 AND file IS NULL")?
            .execute(&[Value::Int(id.0)])?;
        Ok(())
    }

    /// The pictures to fetch at `now`, at most `limit`: the wanted ones first, then the
    /// posters, backdrops, logos and episode stills of the matched titles with a file there
    /// never fetched or fetched before `now` less [`REFRESH_AFTER`] (pictures the cache
    /// dropped only when wanted again), each not failed [`PICTURE_TRIES`] times.
    pub fn pictures_to_fetch(&mut self, now: i64, limit: usize) -> Result<Vec<PictureRow>> {
        let stale = now - to_i64(REFRESH_AFTER.as_secs());
        Ok(self
            .stmt(concat!(
                "SELECT id, path, size, file, failures, wanted, last_used FROM pictures p WHERE ",
                picture_due!(),
                " ORDER BY wanted DESC, id LIMIT ?2"
            ))?
            .query(
                &[
                    Value::Int(PICTURE_TRIES),
                    Value::Int(to_i64(limit as u64)),
                    Value::Int(stale),
                ],
                read_picture,
            )?)
    }

    /// The next poster of a matched title to fetch at `now` (not one a UI asked for: those
    /// are [`Library::pictures_to_fetch`]'s first), as [`Library::pictures_to_fetch`] takes
    /// them: the shelves show posters, so they come right after each match.
    pub fn poster_to_fetch(&mut self, now: i64) -> Result<Option<PictureRow>> {
        let stale = now - to_i64(REFRESH_AFTER.as_secs());
        Ok(self
            .stmt(concat!(
                "SELECT id, path, size, file, failures, wanted, last_used FROM pictures p WHERE ",
                picture_due!(),
                " AND EXISTS (SELECT 1 FROM titles t2 WHERE t2.poster = p.id) \
                 ORDER BY id LIMIT ?2"
            ))?
            .query(
                &[Value::Int(PICTURE_TRIES), Value::Int(1), Value::Int(stale)],
                read_picture,
            )?
            .into_iter()
            .next())
    }

    /// The pictures of `title` (its id here) not in the cache: its poster, its backdrop, its
    /// logo, in that order, those not failed [`PICTURE_TRIES`] times. One fetched once and
    /// dropped since (an Explore list's poster of a film that then came to the box) is among
    /// them.
    pub fn title_pictures_missing(&mut self, title: i64) -> Result<Vec<PictureRow>> {
        let named = self
            .stmt("SELECT poster, backdrop, logo FROM titles WHERE id = ?1")?
            .query_one(&[Value::Int(title)], |r| {
                Ok([r.opt_int(0)?, r.opt_int(1)?, r.opt_int(2)?])
            })?
            .unwrap_or_default();
        let mut out: Vec<PictureRow> = Vec::new();
        for id in named.into_iter().flatten() {
            if let Some(p) = self.picture(PictureId(id))?
                && p.file.is_none()
                && p.failures < PICTURE_TRIES
                && !out.iter().any(|o| o.id == p.id)
            {
                out.push(p);
            }
        }
        Ok(out)
    }

    /// The pictures in the cache of the titles there and the collections shown, as they are
    /// worth having in memory: the posters, then the backdrops, then the logos, then the rest
    /// (stills, seasons' posters, portraits); of each, those used last first.
    pub fn own_pictures_kept(&mut self) -> Result<Vec<OwnPicture>> {
        Ok(self
            .stmt(concat!(
                "SELECT p.file, p.bytes, CASE WHEN p.id IN (",
                own_pictures!("poster"),
                ") THEN 0 WHEN p.id IN (",
                own_pictures!("backdrop"),
                ") THEN 1 WHEN p.id IN (",
                own_pictures!("logo"),
                ") THEN 2 ELSE 3 END AS which FROM pictures p \
                 WHERE p.file IS NOT NULL AND p.id IN (",
                own_three!(),
                " UNION ",
                own_others!(),
                ") ORDER BY which, coalesce(p.last_used, 0) DESC, p.id"
            ))?
            .query(&[], |r| {
                Ok(OwnPicture {
                    file: r.text(0)?,
                    bytes: super::to_u64(r.int(1)?),
                    which: match r.int(2)? {
                        0 => Which::Poster,
                        1 => Which::Backdrop,
                        2 => Which::Logo,
                        _ => Which::Other,
                    },
                })
            })?)
    }

    /// Where matching stands at `now` in `language` (counts only, for the journal and a
    /// UI): the films' and shows' groups with a file there, matched, unmatched and due
    /// ([`Library::groups_to_match`]'s), and the pictures in the cache and due
    /// ([`Library::pictures_to_fetch`]'s).
    pub fn match_tally(&mut self, now: i64, language: &str) -> Result<MatchTally> {
        let retry = now - to_i64(RETRY_UNMATCHED.as_secs());
        let refresh = now - to_i64(REFRESH_AFTER.as_secs());
        let refresh_retry = now - to_i64(RETRY_REFRESH.as_secs());
        let rows = self
            .stmt(concat!(
                "SELECT g.kind, count(*), coalesce(sum(g.state = 1), 0), \
                 coalesce(sum(g.state = 2), 0), coalesce(sum(",
                group_due!(),
                "), 0) FROM groups g LEFT JOIN titles t ON t.id = g.title WHERE ",
                group_there!(),
                " AND ?4 = ?4 GROUP BY g.kind"
            ))?
            .query(
                &[
                    Value::Int(retry),
                    Value::Int(refresh),
                    Value::Text(language),
                    Value::Int(0),
                    Value::Int(refresh_retry),
                ],
                |r| {
                    let n = |i| {
                        r.int(i)
                            .map(|v| u32::try_from(v.max(0)).unwrap_or(u32::MAX))
                    };
                    Ok((
                        TitleKind::from_code(r.int(0)?),
                        KindTally {
                            total: n(1)?,
                            matched: n(2)?,
                            unmatched: n(3)?,
                            to_do: n(4)?,
                        },
                    ))
                },
            )?;
        let mut tally = MatchTally::default();
        for (kind, t) in rows {
            match kind {
                TitleKind::Film => tally.films = t,
                TitleKind::Show => tally.shows = t,
            }
        }
        let count = |v: Option<i64>| u32::try_from(v.unwrap_or(0).max(0)).unwrap_or(u32::MAX);
        tally.pictures = count(
            self.stmt("SELECT count(*) FROM pictures WHERE file IS NOT NULL")?
                .query_one(&[], |r| r.int(0))?,
        );
        tally.picture_bytes = self.pictures_bytes()?;
        let stale = now - to_i64(REFRESH_AFTER.as_secs());
        tally.pictures_to_fetch = count(
            self.stmt(concat!(
                "SELECT count(*) FROM pictures p WHERE ",
                picture_due!(),
                " AND ?2 = ?2"
            ))?
            .query_one(
                &[Value::Int(PICTURE_TRIES), Value::Int(0), Value::Int(stale)],
                |r| r.int(0),
            )?,
        );
        Ok(tally)
    }

    /// The files fetched before `now` less [`PICTURE_KEPT_AT_MOST`], whatever they are
    /// (TMDB's 6 months: a box off, or away from TMDB, that long); their rows say so already
    /// when this returns (the caller removes the files), as if never fetched: those of the
    /// titles there are fetched anew, any other when asked.
    pub fn drop_old_pictures(&mut self, now: i64) -> Result<Vec<(PictureId, String)>> {
        let oldest = now - to_i64(PICTURE_KEPT_AT_MOST.as_secs());
        let out = self
            .stmt(
                "SELECT id, file FROM pictures WHERE file IS NOT NULL \
                 AND coalesce(fetched, 0) < ?1 ORDER BY id",
            )?
            .query(&[Value::Int(oldest)], |r| {
                Ok((PictureId(r.int(0)?), r.text(1)?))
            })?;
        self.transaction(|lib| {
            for (id, _) in &out {
                lib.picture_forgotten(*id)?;
            }
            Ok(())
        })?;
        Ok(out)
    }

    /// The rows of pictures nothing uses any more dropped: no file, not wanted, named by no
    /// title, season, episode or Explore list, and not in `keep` (those a UI may still ask
    /// for: a chooser's listing, a film's details held in memory). A file's row is left to
    /// [`Library::evict_pictures`] and [`Library::drop_old_pictures`], after which this drops
    /// it. Returns how many went. Ids are never used again (`AUTOINCREMENT`): one a UI kept
    /// names no other picture.
    pub fn drop_unused_pictures(&mut self, keep: &[PictureId]) -> Result<usize> {
        self.transaction(|lib| {
            let unused = lib
                .stmt(concat!(
                    "SELECT id FROM pictures WHERE file IS NULL AND wanted = 0 AND id NOT IN ",
                    pictures_named!(),
                    " ORDER BY id"
                ))?
                .query(&[], |r| r.int(0))?;
            let mut gone = 0;
            for id in unused {
                if keep.contains(&PictureId(id)) {
                    continue;
                }
                gone += lib
                    .stmt("DELETE FROM pictures WHERE id = ?1")?
                    .execute(&[Value::Int(id)])?;
            }
            Ok(gone)
        })
    }

    /// Every title's artwork back to TMDB's default, the picture cache emptied
    /// (`LibraryRequest::ResetArtwork`), in one transaction: the user's choices of a poster
    /// and a backdrop undone (`poster_picked`, `backdrop_picked`), every picture's row gone
    /// (the titles', seasons' and episodes' references to them with them: none until fetched
    /// again), Explore's lists gone (fetched again when asked), and every matched title and
    /// its seasons due to be fetched again at once, at the fetcher's pace, which chooses
    /// their artwork anew and makes rows for it (each fetched as before). The files the rows
    /// named are returned for the caller to remove, and `state` says files are left to
    /// remove ([`Library::artwork_reset_pending`]) until the caller says it has
    /// ([`Library::artwork_reset_swept`]): a stop in between leaves a working library whose
    /// files are removed at the next start. Running it again does the same again.
    pub fn reset_artwork(&mut self) -> Result<ArtworkReset> {
        self.transaction(|lib| {
            let files = lib
                .stmt("SELECT DISTINCT file FROM pictures WHERE file IS NOT NULL ORDER BY file")?
                .query(&[], |r| r.text(0))?;
            let picked = lib
                .stmt(
                    "UPDATE titles SET poster_picked = 0, backdrop_picked = 0 \
                       WHERE poster_picked != 0 OR backdrop_picked != 0",
                )?
                .execute(&[])?;
            lib.stmt("UPDATE titles SET fetched = 0")?.execute(&[])?;
            lib.stmt("UPDATE seasons SET fetched = 0")?.execute(&[])?;
            lib.stmt("UPDATE collections SET fetched = NULL")?
                .execute(&[])?;
            let pictures = lib.stmt("DELETE FROM pictures")?.execute(&[])?;
            lib.stmt("DELETE FROM explore_lists")?.execute(&[])?;
            lib.stmt("UPDATE groups SET tried = NULL WHERE state = 1")?
                .execute(&[])?;
            lib.stmt(
                "INSERT INTO state (key, value) VALUES ('artwork_reset', 'files') \
                 ON CONFLICT (key) DO UPDATE SET value = excluded.value",
            )?
            .execute(&[])?;
            let titles = lib
                .stmt(
                    "SELECT count(DISTINCT t.id) FROM titles t JOIN groups g ON g.title = t.id \
                     WHERE g.state = 1",
                )?
                .query_one(&[], |r| r.int(0))?
                .unwrap_or(0);
            let groups = lib
                .stmt("SELECT id, kind FROM groups WHERE state = 1 ORDER BY id")?
                .query(&[], |r| {
                    Ok((GroupId(r.int(0)?), TitleKind::from_code(r.int(1)?)))
                })?;
            Ok(ArtworkReset {
                titles: u32::try_from(titles).unwrap_or(u32::MAX),
                picked: u32::try_from(picked).unwrap_or(u32::MAX),
                pictures: u32::try_from(pictures).unwrap_or(u32::MAX),
                files,
                groups,
            })
        })
    }

    /// Whether a reset of the artwork left the cache's files to remove
    /// ([`Library::reset_artwork`]).
    pub fn artwork_reset_pending(&mut self) -> Result<bool> {
        Ok(self
            .stmt("SELECT 1 FROM state WHERE key = 'artwork_reset'")?
            .query_one(&[], |r| r.int(0))?
            .is_some())
    }

    /// The cache's files a reset of the artwork left are removed.
    pub fn artwork_reset_swept(&mut self) -> Result<()> {
        self.stmt("DELETE FROM state WHERE key = 'artwork_reset'")?
            .execute(&[])?;
        Ok(())
    }

    /// Whether a picture's row names the cache's `file`.
    pub fn file_named(&mut self, file: &str) -> Result<bool> {
        Ok(self
            .stmt("SELECT 1 FROM pictures WHERE file = ?1 LIMIT 1")?
            .query_one(&[Value::Text(file)], |r| r.int(0))?
            .is_some())
    }

    /// Whether a row other than `id` names the cache's `file` (a file is removed only when
    /// none does).
    pub fn file_shared(&mut self, file: &str, id: PictureId) -> Result<bool> {
        Ok(self
            .stmt("SELECT 1 FROM pictures WHERE file = ?1 AND id != ?2 LIMIT 1")?
            .query_one(&[Value::Text(file), Value::Int(id.0)], |r| r.int(0))?
            .is_some())
    }

    /// The matched shows with a season [`Library::seasons_needed`] has at `now`: their
    /// groups and TMDB ids, at most `limit`.
    pub fn shows_needing_seasons(
        &mut self,
        language: &str,
        now: i64,
        limit: usize,
    ) -> Result<Vec<(GroupId, i64)>> {
        Ok(self
            .stmt(concat!(
                "SELECT DISTINCT g.id, t.tmdb FROM groups g JOIN titles t ON t.id = g.title \
                 JOIN recognised r ON r.grp = g.id JOIN files f ON f.id = r.file \
                 WHERE g.kind = 2 AND g.state = 1 AND f.missing_since IS NULL \
                 AND r.season IS NOT NULL AND NOT EXISTS (SELECT 1 FROM seasons s \
                 WHERE s.title = t.id AND s.number = r.season AND s.language = ?2 AND ",
                season_fresh!(),
                ") ORDER BY g.id LIMIT ?1"
            ))?
            .query(
                &[
                    Value::Int(to_i64(limit as u64)),
                    Value::Text(language),
                    Value::Int(now - to_i64(REFRESH_AFTER.as_secs())),
                    Value::Int(now - to_i64(REFRESH_AIRING.as_secs())),
                    Value::Int(to_i64(AIRED_LATELY.as_secs())),
                ],
                |r| Ok((GroupId(r.int(0)?), r.int(1)?)),
            )?)
    }

    /// A picture fetched into the cache's `file` (`bytes` long), at `now`.
    pub fn picture_fetched(
        &mut self,
        id: PictureId,
        file: &str,
        bytes: u64,
        now: i64,
    ) -> Result<()> {
        self.stmt(
            "UPDATE pictures SET file = ?2, bytes = ?3, fetched = ?4, last_used = ?4, \
             wanted = 0, failures = 0 WHERE id = ?1",
        )?
        .execute(&[
            Value::Int(id.0),
            Value::Text(file),
            Value::Int(to_i64(bytes)),
            Value::Int(now),
        ])?;
        Ok(())
    }

    /// A picture's fetch failed (not wanted any more until asked again).
    pub fn picture_failed(&mut self, id: PictureId) -> Result<()> {
        self.stmt("UPDATE pictures SET failures = failures + 1, wanted = 0 WHERE id = ?1")?
            .execute(&[Value::Int(id.0)])?;
        Ok(())
    }

    /// A picture used at `now` (decoded for a UI); written at most every
    /// [`PICTURE_USED_EVERY`].
    pub fn touch_picture(&mut self, id: PictureId, now: i64) -> Result<()> {
        self.stmt(
            "UPDATE pictures SET last_used = ?2 WHERE id = ?1 AND file IS NOT NULL \
             AND coalesce(last_used, 0) < ?2 - ?3",
        )?
        .execute(&[
            Value::Int(id.0),
            Value::Int(now),
            Value::Int(to_i64(PICTURE_USED_EVERY.as_secs())),
        ])?;
        Ok(())
    }

    /// A picture's file is gone (dropped, or not found): fetched again when asked.
    pub fn picture_dropped(&mut self, id: PictureId) -> Result<()> {
        self.stmt("UPDATE pictures SET file = NULL, bytes = 0 WHERE id = ?1")?
            .execute(&[Value::Int(id.0)])?;
        Ok(())
    }

    /// [`Library::picture_dropped`], as if it had never been fetched: a round fetches it
    /// again by itself once a title there or a collection shown names it.
    fn picture_forgotten(&mut self, id: PictureId) -> Result<()> {
        self.stmt("UPDATE pictures SET file = NULL, bytes = 0, fetched = NULL WHERE id = ?1")?
            .execute(&[Value::Int(id.0)])?;
        Ok(())
    }

    /// The cache's total, in bytes.
    pub fn pictures_bytes(&mut self) -> Result<u64> {
        Ok(super::to_u64(
            self.stmt("SELECT coalesce(sum(bytes), 0) FROM pictures WHERE file IS NOT NULL")?
                .query_one(&[], |r| r.int(0))?
                .unwrap_or(0),
        ))
    }

    /// The files to drop at `now` to bring the cache under `cap` bytes; their rows say so
    /// already when this returns (the caller removes the files). In this order, of each the
    /// used longest ago first: what isn't the library's own (Explore's, a chooser's, those of
    /// titles whose files left: fetched again by itself if a title there names it later); the
    /// titles there's stills, seasons' posters and portraits; and only when they alone are
    /// more than `cap`, the posters, backdrops and logos of the titles there and of the
    /// collections shown (fetched again only when asked, or each round would fetch and drop
    /// them in turn). What isn't the library's own and came or was used in the last
    /// [`PICTURE_SPARED`] stays, `cap` or not: a UI is about to ask for it.
    pub fn evict_pictures(&mut self, cap: u64, now: i64) -> Result<Vec<(PictureId, String)>> {
        let total = self.pictures_bytes()?;
        if total <= cap {
            return Ok(Vec::new());
        }
        let mut over = total - cap;
        // 0 and 1 go first, 2 the library's three, 3 spared
        let rows = self
            .stmt(concat!(
                "SELECT p.id, p.file, p.bytes, CASE WHEN p.id IN (",
                own_three!(),
                ") THEN 2 WHEN p.id IN (",
                own_others!(),
                ") THEN 1 WHEN p.last_used BETWEEN ?1 AND ?2 THEN 3 ELSE 0 END AS own \
                 FROM pictures p WHERE p.file IS NOT NULL \
                 ORDER BY own, coalesce(p.last_used, 0), p.id"
            ))?
            .query(
                &[
                    Value::Int(now - to_i64(PICTURE_SPARED.as_secs())),
                    Value::Int(now),
                ],
                |r| {
                    Ok((
                        PictureId(r.int(0)?),
                        r.text(1)?,
                        super::to_u64(r.int(2)?),
                        r.int(3)?,
                    ))
                },
            )?;
        let three: u64 = rows.iter().filter(|r| r.3 == 2).map(|r| r.2).sum();
        let (first, last): (Vec<_>, Vec<_>) =
            rows.into_iter().filter(|r| r.3 != 3).partition(|r| r.3 < 2);
        let mut out = Vec::new();
        let mut take = |rows: Vec<(PictureId, String, u64, i64)>, over: &mut u64| {
            for row in rows {
                if *over == 0 {
                    break;
                }
                *over = over.saturating_sub(row.2);
                out.push(row);
            }
        };
        take(first, &mut over);
        take(last, &mut over.min(three.saturating_sub(cap)));
        self.transaction(|lib| {
            for (id, _, _, own) in &out {
                if *own > 0 {
                    lib.picture_dropped(*id)?;
                } else {
                    lib.picture_forgotten(*id)?;
                }
            }
            Ok(())
        })?;
        Ok(out.into_iter().map(|(id, file, ..)| (id, file)).collect())
    }

    /// The matched groups whose title or episodes use the picture (to say their items
    /// changed); at most 64.
    pub fn groups_of_picture(&mut self, id: PictureId) -> Result<Vec<GroupId>> {
        Ok(self
            .groups_and_kinds_of_picture(id)?
            .into_iter()
            .map(|(g, _)| g)
            .collect())
    }

    /// [`Library::groups_of_picture`], each with its kind.
    pub fn groups_and_kinds_of_picture(
        &mut self,
        id: PictureId,
    ) -> Result<Vec<(GroupId, TitleKind)>> {
        Ok(self
            .stmt(
                "SELECT DISTINCT g.id, g.kind FROM groups g JOIN titles t ON t.id = g.title \
                 WHERE ?1 IN (t.poster, t.backdrop, t.logo) OR EXISTS (SELECT 1 FROM episodes e \
                 WHERE e.title = t.id AND e.still = ?1) OR EXISTS (SELECT 1 FROM seasons s \
                 WHERE s.title = t.id AND s.poster = ?1) LIMIT 64",
            )?
            .query(&[Value::Int(id.0)], |r| {
                Ok((GroupId(r.int(0)?), TitleKind::from_code(r.int(1)?)))
            })?)
    }
}

#[cfg(test)]
mod tests;
