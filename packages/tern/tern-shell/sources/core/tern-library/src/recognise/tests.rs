// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The recogniser against a table of made-up names (invented titles only), each with what
//! it must give; then the helpers.

use super::*;

/// What a row expects.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Want {
    Is(Recognised),
    Excluded,
}

fn film(title: &str, year: Option<u16>) -> F {
    F(Film {
        title: title.to_string(),
        year,
        edition: None,
        part: None,
        ids: Ids::default(),
    })
}

struct F(Film);

impl F {
    fn ed(mut self, e: &str) -> F {
        self.0.edition = Some(e.to_string());
        self
    }
    fn part(mut self, p: u8) -> F {
        self.0.part = Some(p);
        self
    }
    fn tmdb(mut self, id: u32) -> F {
        self.0.ids.tmdb = Some(id);
        self
    }
    fn imdb(mut self, id: &str) -> F {
        self.0.ids.imdb = Some(id.to_string());
        self
    }
}

fn ep(show: &str, season: Option<u16>, episodes: &[u16]) -> E {
    E(Episode {
        show: show.to_string(),
        year: None,
        season,
        episodes: episodes.to_vec(),
        title_hint: None,
        date: None,
        ids: Ids::default(),
    })
}

struct E(Episode);

impl E {
    fn year(mut self, y: u16) -> E {
        self.0.year = Some(y);
        self
    }
    fn hint(mut self, h: &str) -> E {
        self.0.title_hint = Some(h.to_string());
        self
    }
    fn date(mut self, y: u16, m: u8, d: u8) -> E {
        self.0.date = Some(Date {
            year: y,
            month: m,
            day: d,
        });
        self
    }
    fn tvdb(mut self, id: u32) -> E {
        self.0.ids.tvdb = Some(id);
        self
    }
    fn tmdb(mut self, id: u32) -> E {
        self.0.ids.tmdb = Some(id);
        self
    }
}

impl From<F> for Want {
    fn from(f: F) -> Want {
        Want::Is(Recognised::Film(f.0))
    }
}

impl From<E> for Want {
    fn from(e: E) -> Want {
        Want::Is(Recognised::Episode(e.0))
    }
}

fn unknown(name: &str) -> Want {
    Want::Is(Recognised::Unknown {
        name: name.to_string(),
    })
}

use PlaceKind::{Auto, Films, Shows};

fn table() -> Vec<(&'static str, PlaceKind, Want)> {
    vec![
        // ---- films: title and year ----
        (
            "Lantern Harbour (2011).mkv",
            Auto,
            film("Lantern Harbour", Some(2011)).into(),
        ),
        (
            "Lantern.Harbour.2011.1080p.BluRay.x264-GRP.mkv",
            Auto,
            film("Lantern Harbour", Some(2011)).into(),
        ),
        (
            "Lantern_Harbour_2011_720p.mkv",
            Auto,
            film("Lantern Harbour", Some(2011)).into(),
        ),
        (
            "Lantern Harbour (2011)/Lantern Harbour (2011).mkv",
            Auto,
            film("Lantern Harbour", Some(2011)).into(),
        ),
        (
            "Lantern Harbour (2011)/movie.mkv",
            Auto,
            film("Lantern Harbour", Some(2011)).into(),
        ),
        (
            "Films/Lantern Harbour (2011) [1080p].mkv",
            Auto,
            film("Lantern Harbour", Some(2011)).into(),
        ),
        // the last year counts; numbers in titles stay
        (
            "2001 Nights on Mars 1987.mkv",
            Auto,
            film("2001 Nights on Mars", Some(1987)).into(),
        ),
        ("1898 (2016).mkv", Auto, film("1898", Some(2016)).into()),
        (
            "Orbit Station 2049 (2019).mkv",
            Auto,
            film("Orbit Station 2049", Some(2019)).into(),
        ),
        ("1898.mkv", Auto, film("1898", None).into()),
        (
            "Year Zero (2099).mkv",
            Auto,
            film("Year Zero", Some(2099)).into(),
        ),
        (
            "Year Zero (2100).mkv",
            Auto,
            film("Year Zero (2100)", None).into(),
        ),
        ("Quiet Meadow.mkv", Auto, film("Quiet Meadow", None).into()),
        (
            "quiet.meadow.1080p.web-dl.mkv",
            Auto,
            film("quiet meadow", None).into(),
        ),
        (
            "Ten Lanterns 1080p.mkv",
            Auto,
            film("Ten Lanterns", None).into(),
        ),
        ("Ten Lanterns.mp4", Auto, film("Ten Lanterns", None).into()),
        (
            "Ten Lanterns.1999.2160p.UHD.BluRay.REMUX.HDR.HEVC.TrueHD.Atmos-GRP.mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).into(),
        ),
        (
            "Ten Lanterns (1999) [2160p HDR].mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).into(),
        ),
        (
            "ten_lanterns_1999.mkv",
            Auto,
            film("ten lanterns", Some(1999)).into(),
        ),
        // no year anywhere: the file's own name
        (
            "Movies/Ten Lanterns/ten.lanterns.mkv",
            Auto,
            film("ten lanterns", None).into(),
        ),
        (
            "[Grp] Silver Thread (2015) [1080p].mkv",
            Auto,
            film("Silver Thread", Some(2015)).into(),
        ),
        // punctuation and letters kept
        (
            "The Glass Orchard (1962).mkv",
            Auto,
            film("The Glass Orchard", Some(1962)).into(),
        ),
        (
            "Glass Orchard, The (1962).mkv",
            Auto,
            film("Glass Orchard, The", Some(1962)).into(),
        ),
        (
            "Mr. Pemberton's Kite (1988).mkv",
            Auto,
            film("Mr. Pemberton's Kite", Some(1988)).into(),
        ),
        (
            "Mr.Pemberton's.Kite.1988.mkv",
            Auto,
            film("Mr Pemberton's Kite", Some(1988)).into(),
        ),
        (
            "Night Ferry - The Return (2012).mkv",
            Auto,
            film("Night Ferry - The Return", Some(2012)).into(),
        ),
        (
            "Night Ferry: Return (2012).mkv",
            Auto,
            film("Night Ferry: Return", Some(2012)).into(),
        ),
        (
            "Café Lumière Nights (2008).mkv",
            Auto,
            film("Café Lumière Nights", Some(2008)).into(),
        ),
        (
            "Ölmühle am Fluss (1977).avi",
            Auto,
            film("Ölmühle am Fluss", Some(1977)).into(),
        ),
        (
            "Night Ferry 2 (2014).mkv",
            Auto,
            film("Night Ferry 2", Some(2014)).into(),
        ),
        // with a year, "Part 2" is the title's (a sequel), not a disc
        (
            "Night Ferry Part 2 (2014).mkv",
            Auto,
            film("Night Ferry Part 2", Some(2014)).into(),
        ),
        // greedy numbers are not episodes
        (
            "Station 911 (2018).mkv",
            Auto,
            film("Station 911", Some(2018)).into(),
        ),
        ("Station 103.mkv", Auto, film("Station 103", None).into()),
        (
            "Display Test 1920x1080.mkv",
            Auto,
            film("Display Test 1920x1080", None).into(),
        ),
        // ---- editions ----
        (
            "Quiet Meadow (2004) - Director's Cut.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Director's Cut").into(),
        ),
        (
            "Quiet.Meadow.2004.EXTENDED.1080p.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Extended").into(),
        ),
        (
            "Quiet Meadow (2004) {edition-Final Cut}.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Final Cut").into(),
        ),
        (
            "Quiet Meadow (2004) [edition=Collector's Version].mkv",
            Auto,
            film("Quiet Meadow", Some(2004))
                .ed("Collector's Version")
                .into(),
        ),
        (
            "Quiet Meadow (2004) {edition-directors cut}.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Director's Cut").into(),
        ),
        (
            "Quiet Meadow (2004) {Edition-EXTENDED EDITION} [tmdbid-77].mkv",
            Auto,
            film("Quiet Meadow", Some(2004))
                .ed("Extended")
                .tmdb(77)
                .into(),
        ),
        (
            "Quiet Meadow (2004) {edition-Theatrical Cut}.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Theatrical").into(),
        ),
        (
            "Quiet.Meadow.2004.Open.Matte.1080p.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Open Matte").into(),
        ),
        (
            "Quiet Meadow (2004) Redux 2160p.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Redux").into(),
        ),
        (
            "Quiet Meadow (2004) - Extended Director's Cut.mkv",
            Auto,
            film("Quiet Meadow", Some(2004))
                .ed("Extended Director's Cut")
                .into(),
        ),
        (
            "quiet.meadow.2004.imax.enhanced.2160p.mkv",
            Auto,
            film("quiet meadow", Some(2004)).ed("IMAX Enhanced").into(),
        ),
        (
            "Quiet Meadow (2004) (Rogue Cut).mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Rogue Cut").into(),
        ),
        (
            "Quiet Meadow 2004 COLLECTORS EDITION BluRay.mkv",
            Auto,
            film("Quiet Meadow", Some(2004))
                .ed("Collector's Edition")
                .into(),
        ),
        (
            "Quiet Meadow (2004) - Producer's Cut - 1080p.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Producer's Cut").into(),
        ),
        (
            "Quiet Meadow (2004) (Unrated).mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Unrated").into(),
        ),
        (
            "Quiet Meadow (2004) - 1080p.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).into(),
        ),
        (
            "Quiet Meadow 2004 Remastered.mkv",
            Auto,
            film("Quiet Meadow", Some(2004)).ed("Remastered").into(),
        ),
        (
            "Ten Lanterns (1999)/Ten Lanterns (1999) - Extended Cut.mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).ed("Extended").into(),
        ),
        (
            "Ten Lanterns (1999) - Theatrical.mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).ed("Theatrical").into(),
        ),
        // ---- parts ----
        (
            "Paper Comets (1999) - cd1.avi",
            Auto,
            film("Paper Comets", Some(1999)).part(1).into(),
        ),
        (
            "Paper Comets (1999) part2.avi",
            Auto,
            film("Paper Comets", Some(1999)).part(2).into(),
        ),
        (
            "Paper.Comets.1999.DVDRip.pt3.avi",
            Auto,
            film("Paper Comets", Some(1999)).part(3).into(),
        ),
        (
            "Paper Comets cd2.avi",
            Auto,
            film("Paper Comets", None).part(2).into(),
        ),
        (
            "Paper Comets - partB.avi",
            Auto,
            film("Paper Comets", None).part(2).into(),
        ),
        (
            "Paper Comets (1999)/CD1/paper comets.avi",
            Auto,
            film("Paper Comets", Some(1999)).part(1).into(),
        ),
        (
            "Paper Comets (1999)/Disc 2/movie.mkv",
            Auto,
            film("Paper Comets", Some(1999)).part(2).into(),
        ),
        // ---- ids ----
        (
            "Silver Thread [tmdbid-680].mkv",
            Auto,
            film("Silver Thread", None).tmdb(680).into(),
        ),
        (
            "Silver Thread (2015) {tmdb-680}.mkv",
            Auto,
            film("Silver Thread", Some(2015)).tmdb(680).into(),
        ),
        (
            "Silver Thread (2015) [tmdb=680].mkv",
            Auto,
            film("Silver Thread", Some(2015)).tmdb(680).into(),
        ),
        (
            "Silver Thread (2015) (tmdb-680).mkv",
            Auto,
            film("Silver Thread", Some(2015)).tmdb(680).into(),
        ),
        (
            "Silver Thread (2015) [imdbid-tt0000680].mkv",
            Auto,
            film("Silver Thread", Some(2015)).imdb("tt0000680").into(),
        ),
        (
            "Silver Thread (2015) {IMDB-TT0000680}/Silver Thread.mkv",
            Auto,
            film("Silver Thread", Some(2015)).imdb("tt0000680").into(),
        ),
        (
            "Silver Thread [tmdbid-680]/Silver Thread.mkv",
            Auto,
            film("Silver Thread", None).tmdb(680).into(),
        ),
        (
            "Silver Thread (2015) [TMDBID-12][tmdbid-680].mkv",
            Auto,
            film("Silver Thread", Some(2015)).tmdb(680).into(),
        ),
        // an id that doesn't parse stays text (a tag group, after the year)
        (
            "Silver Thread (2015) [tmdbid-abc].mkv",
            Auto,
            film("Silver Thread", Some(2015)).into(),
        ),
        // ---- episodes: folders first ----
        (
            "Harbour Lights/Season 1/Harbour Lights S01E02.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[2]).into(),
        ),
        (
            "Harbour Lights/Season 01/S01E02 - The Long Night.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[2])
                .hint("The Long Night")
                .into(),
        ),
        (
            "Harbour Lights (2005)/Season 2/Harbour.Lights.S02E10.720p.HDTV.x264.mkv",
            Auto,
            ep("Harbour Lights", Some(2), &[10]).year(2005).into(),
        ),
        (
            "Harbour Lights (2005) [tvdbid-79001]/Season 1/Harbour Lights S01E01.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[1])
                .year(2005)
                .tvdb(79001)
                .into(),
        ),
        (
            "Harbour Lights/Season 1/Harbour Lights S01E02 [tmdbid-55].mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[2]).tmdb(55).into(),
        ),
        (
            "Harbour Lights/Season 2/Harbour Lights S03E01.mkv",
            Auto,
            ep("Harbour Lights", Some(3), &[1]).into(),
        ),
        (
            "Harbour Lights/Series 2/Harbour Lights 2x03.mkv",
            Auto,
            ep("Harbour Lights", Some(2), &[3]).into(),
        ),
        (
            "Harbour Lights/S03/Harbour Lights E01.mkv",
            Auto,
            ep("Harbour Lights", Some(3), &[1]).into(),
        ),
        (
            "Harbour Lights/Season 1/E05 Undertow.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[5]).hint("Undertow").into(),
        ),
        (
            "Harbour Lights/Season 1/Episode 6.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[6]).into(),
        ),
        (
            "Harbour Lights/Season 3/03 - Breakwater.mkv",
            Auto,
            ep("Harbour Lights", Some(3), &[3])
                .hint("Breakwater")
                .into(),
        ),
        (
            "Harbour Lights/Season 1/Harbour Lights - 07.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[7]).into(),
        ),
        (
            "Harbour Lights/Specials/Harbour Lights S00E01.mkv",
            Auto,
            ep("Harbour Lights", Some(0), &[1]).into(),
        ),
        (
            "Harbour Lights/Specials/Making Of.mkv",
            Auto,
            ep("Harbour Lights", Some(0), &[]).hint("Making Of").into(),
        ),
        (
            "Harbour Lights/Season 1/Harbour Lights - Part 2.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[2]).into(),
        ),
        (
            "Harbour Lights/Season 1/Harbour Lights Pt. VI.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[6]).into(),
        ),
        (
            "Harbour Lights/Season 1/Behind the Wall.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[])
                .hint("Behind the Wall")
                .into(),
        ),
        // ---- episodes: the name ----
        (
            "Harbour.Lights.S01E02.Quiet.Waters.1080p.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[2])
                .hint("Quiet Waters")
                .into(),
        ),
        (
            "Harbour Lights s01.e03.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[3]).into(),
        ),
        (
            "Harbour Lights S01 - E04.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[4]).into(),
        ),
        (
            "Harbour Lights S01xE05.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[5]).into(),
        ),
        (
            "Harbour Lights S01EP08.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[8]).into(),
        ),
        (
            "Harbour Lights 1x06.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[6]).into(),
        ),
        (
            "Harbour Lights - 1x07 - Low Tide.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[7]).hint("Low Tide").into(),
        ),
        (
            "Harbour Lights (2005) S02E01.mkv",
            Auto,
            ep("Harbour Lights", Some(2), &[1]).year(2005).into(),
        ),
        // several episodes in one file
        (
            "Harbour Lights S01E01E02.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[1, 2]).into(),
        ),
        (
            "Harbour Lights S01E01-E03.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[1, 2, 3]).into(),
        ),
        (
            "Harbour Lights S01E01-02.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[1, 2]).into(),
        ),
        (
            "Harbour Lights 1x01x02.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[1, 2]).into(),
        ),
        // a release tag after the number isn't another episode
        (
            "Harbour Lights S01E01-720p.mkv",
            Auto,
            ep("Harbour Lights", Some(1), &[1]).into(),
        ),
        // the show from the folder when the name has none
        (
            "Harbour Lights/Harbour Lights S02E03.mkv",
            Auto,
            ep("Harbour Lights", Some(2), &[3]).into(),
        ),
        (
            "Harbour Lights/S02E04.mkv",
            Auto,
            ep("Harbour Lights", Some(2), &[4]).into(),
        ),
        // ---- dates ----
        (
            "Evening Bulletin/Evening Bulletin 2021.03.14.mkv",
            Auto,
            ep("Evening Bulletin", None, &[]).date(2021, 3, 14).into(),
        ),
        (
            "Evening Bulletin/Evening Bulletin 2021-03-15 Guests.mkv",
            Auto,
            ep("Evening Bulletin", None, &[])
                .date(2021, 3, 15)
                .hint("Guests")
                .into(),
        ),
        (
            "Evening.Bulletin.03.16.2021.mkv",
            Auto,
            ep("Evening Bulletin", None, &[]).date(2021, 3, 16).into(),
        ),
        // not a real day: a film's title and year
        (
            "Evening Bulletin 2021.13.40.mkv",
            Auto,
            film("Evening Bulletin", Some(2021)).into(),
        ),
        // ---- the place's kind ----
        (
            "Harbour Lights/Harbour Lights E07.mkv",
            Shows,
            ep("Harbour Lights", None, &[7]).into(),
        ),
        (
            "Ten Lanterns (1999).mkv",
            Shows,
            unknown("Ten Lanterns (1999)"),
        ),
        // in a place of films an episode's pattern is part of the title
        (
            "Harbour Lights S01E02.mkv",
            Films,
            film("Harbour Lights S01E02", None).into(),
        ),
        // in a place of films a season folder means nothing
        (
            "Harbour Lights/Season 1/Harbour Lights (2005).mkv",
            Films,
            film("Harbour Lights", Some(2005)).into(),
        ),
        // ---- a list or track number leading a name: an index, the folder the title ----
        (
            "Ten Lanterns/1. Ten Lanterns.mkv",
            Auto,
            film("Ten Lanterns", None).into(),
        ),
        (
            "Ten Lanterns/1. The Lake at Night.mkv",
            Auto,
            film("Ten Lanterns", None).into(),
        ),
        (
            "Ten Lanterns (1999)/01 - The Lake at Night.mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).into(),
        ),
        (
            "Ten Lanterns (1999)/03. Ten Lanterns (1999).mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).into(),
        ),
        (
            "Ten Lanterns/03. Ten Lanterns (1999) 1080p.mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).into(),
        ),
        (
            "Ten Lanterns {tmdb-321}/2) Ten Lanterns.mkv",
            Auto,
            film("Ten Lanterns", None).tmdb(321).into(),
        ),
        // a collection's files with their own years are their own films
        (
            "Paper Boat Trilogy/2. Paper Boat Returns (2014).mkv",
            Auto,
            film("Paper Boat Returns", Some(2014)).into(),
        ),
        // at a place's top: the index goes
        (
            "01 - Quiet Meadow.mkv",
            Auto,
            film("Quiet Meadow", None).into(),
        ),
        (
            "1. Quiet Meadow (2004).mkv",
            Films,
            film("Quiet Meadow", Some(2004)).into(),
        ),
        // a title's own number stays
        (
            "10 Cloverfield Way (2016).mkv",
            Auto,
            film("10 Cloverfield Way", Some(2016)).into(),
        ),
        (
            "3-Iron Gate (2004).mkv",
            Auto,
            film("3-Iron Gate", Some(2004)).into(),
        ),
        (
            "10.Cloverfield.Way.2016.1080p.mkv",
            Auto,
            film("10 Cloverfield Way", Some(2016)).into(),
        ),
        // in a season folder, or a show's folder in a place of shows: the episode's number
        (
            "Harbour Lights/Season 2/03. Low Tide.mkv",
            Auto,
            ep("Harbour Lights", Some(2), &[3]).hint("Low Tide").into(),
        ),
        (
            "Harbour Lights/01 - Pilot.mkv",
            Shows,
            ep("Harbour Lights", None, &[1]).hint("Pilot").into(),
        ),
        // ---- failures: unknown, under its own name ----        // ---- failures: unknown, under its own name ----
        // absolute numbering is a per-show choice, never a guess
        (
            "Harbour Lights/Harbour Lights - 137 [Grp].mkv",
            Shows,
            unknown("Harbour Lights - 137 [Grp]"),
        ),
        (
            "[Grp] Star Kites - 137 [1080p].mkv",
            Auto,
            unknown("[Grp] Star Kites - 137 [1080p]"),
        ),
        ("[Grp] [1080p].mkv", Auto, unknown("[Grp] [1080p]")),
        ("1080p.mkv", Auto, unknown("1080p")),
        // an episode with no show anywhere
        ("S01E02.mkv", Auto, unknown("S01E02")),
        (
            "Season 1/03 - Breakwater.mkv",
            Auto,
            unknown("03 - Breakwater"),
        ),
        // ---- kept out ----
        (
            "Ten Lanterns (1999)/Extras/Interview.mkv",
            Auto,
            Want::Excluded,
        ),
        (
            "Ten Lanterns (1999)/Ten Lanterns (1999)-trailer.mkv",
            Auto,
            Want::Excluded,
        ),
        // `sample` as a word: by its name alone a film (the scanner keeps it out when it is
        // small beside the film: scan's tests)
        (
            "Ten.Lanterns.1999.sample.mkv",
            Auto,
            film("Ten Lanterns", Some(1999)).into(),
        ),
        ("Ten Lanterns (1999)/Sample/tl.mkv", Auto, Want::Excluded),
        (
            "Ten Lanterns (1999)/VIDEO_TS/VTS_01_1.VOB",
            Auto,
            Want::Excluded,
        ),
        (
            "Ten Lanterns (1999)/BDMV/STREAM/00001.m2ts",
            Auto,
            Want::Excluded,
        ),
        (
            "Ten Lanterns (1999)/Shorts/Paper Boat.mkv",
            Auto,
            Want::Excluded,
        ),
        (
            "Harbour Lights/Season 1/Subs/Harbour Lights S01E01.mkv",
            Auto,
            Want::Excluded,
        ),
        ("@eaDir/Ten Lanterns (1999).mkv", Auto, Want::Excluded),
        (
            "Ten Lanterns (1999)/Ten Lanterns (1999)-featurette.mkv",
            Auto,
            Want::Excluded,
        ),
        // "sample" as a word in a title: a film (the decision of 2026-12-15)
        (
            "The Sample Collector (2010).mkv",
            Auto,
            film("The Sample Collector", Some(2010)).into(),
        ),
        // at a place's top "Shorts" is a user's own folder
        (
            "Shorts/Paper Boat (2009).mkv",
            Auto,
            film("Paper Boat", Some(2009)).into(),
        ),
    ]
}

#[test]
fn the_table() {
    let rows = table();
    assert!(rows.len() >= 80, "{} rows", rows.len());
    let mut wrong = Vec::new();
    for (path, kind, want) in &rows {
        let got = if is_excluded(path) {
            Want::Excluded
        } else {
            Want::Is(recognise(path, *kind))
        };
        if got != *want {
            wrong.push(format!(
                "{path} ({kind:?}):\n   got {got:?}\n  want {want:?}"
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} of {} rows wrong:\n{}",
        wrong.len(),
        rows.len(),
        wrong.join("\n")
    );
}

#[test]
fn season_folders() {
    for (name, want) in [
        ("Season 1", Some(1)),
        ("season 01", Some(1)),
        ("Season.2", Some(2)),
        ("Season_10", Some(10)),
        ("Series 3", Some(3)),
        ("S04", Some(4)),
        ("s5", Some(5)),
        ("Specials", Some(0)),
        ("Staffel 2", Some(2)),
        ("Season 1 (2010)", Some(1)),
        ("Seasonal", None),
        ("Season", None),
        ("S04 Extras", None),
        ("Summer", None),
        ("Season 12345", None),
    ] {
        assert_eq!(season_folder(name), want, "{name}");
    }
}

#[test]
fn id_tags() {
    let (rest, ids, ed) =
        take_tags("A [tmdbid-1] {imdb-tt0000002} (tvdb=3) [edition-Long One] [x-y]");
    assert_eq!(
        ids,
        Ids {
            tmdb: Some(1),
            imdb: Some("tt0000002".to_string()),
            tvdb: Some(3)
        }
    );
    assert_eq!(ed.as_deref(), Some("Long One"));
    assert!(rest.contains("[x-y]"), "{rest}");
    assert!(!rest.contains("tmdb"), "{rest}");
    // too long for a u32, not tt-digits, empty: left as text
    let (rest, ids, ed) = take_tags("[tmdb-99999999999] [imdb-680] [tvdb-] [edition=]");
    assert!(ids.is_empty() && ed.is_none(), "{ids:?} {ed:?}");
    assert_eq!(rest, "[tmdb-99999999999] [imdb-680] [tvdb-] [edition=]");
}

#[test]
fn exclusions() {
    assert!(is_excluded_dir("Extras", 0));
    assert!(is_excluded_dir("Behind The Scenes", 3));
    assert!(!is_excluded_dir("Shorts", 0));
    assert!(is_excluded_dir("Shorts", 1));
    assert!(is_excluded_dir(".hidden", 0));
    assert!(is_excluded_file("._Ten Lanterns.mkv"));
    assert!(is_excluded_file("Ten Lanterns-deleted.mkv"));
    assert!(is_excluded_file("Ten Lanterns_trailer.mkv"));
    assert!(!is_excluded_file("Ten Lanterns short.mkv"));
    assert!(!is_excluded_file("Trailer Park Nights (2001).mkv"));
    assert!(!is_excluded_file("Samples of Rain (2001).mkv"));
    assert!(!is_excluded_file("x sample.mkv"), "the sizes decide");
    assert!(has_sample_word("x sample.mkv"));
    assert!(has_sample_word("Ten.Lanterns.1999.SAMPLE.mkv"));
    assert!(has_sample_word("Ten Lanterns-sample.mkv"));
    assert!(has_sample_word("The Sample Collector (2010).mkv"));
    assert!(!has_sample_word("Samples of Rain (2001).mkv"));
    assert!(!has_sample_word("Resampled (2001).mkv"));
    assert!(is_excluded(""));
}

#[test]
fn dates_are_checked() {
    assert_eq!(
        date(2024, 2, 29).map(|d| d.iso()).as_deref(),
        Some("2024-02-29")
    );
    assert_eq!(date(2023, 2, 29), None);
    assert_eq!(date(2100, 1, 1), None);
    assert_eq!(date(2000, 4, 31), None);
    assert_eq!(
        Date::from_iso("2021-03-14"),
        Some(Date {
            year: 2021,
            month: 3,
            day: 14
        })
    );
    assert_eq!(Date::from_iso("2021-03"), None);
    assert_eq!(Date::from_iso("2021-03-14-1"), None);
}

#[test]
fn odd_paths_never_panic() {
    for p in [
        "",
        "/",
        "//x",
        ".mkv",
        "-.mkv",
        "(.mkv",
        "[[[[.mkv",
        "s.mkv",
        "s1e.mkv",
        "x/Season 1/.mkv",
        "Season 1/S01E99999.mkv",
        "a - 1x.mkv",
        "Part .mkv",
        "İstanbul Gecesi (2003).mkv",
        "ß S01E01.mkv",
        "名前 (2010).mkv",
        "S01E01-E99999.mkv",
        "x S01E05-02.mkv",
    ] {
        for kind in [Auto, Films, Shows] {
            let _ = recognise(p, kind);
            let _ = is_excluded(p);
        }
    }
    // a range that runs backwards stops at its start
    match recognise("x S01E05-02.mkv", Auto) {
        Recognised::Episode(e) => assert_eq!(e.episodes, [5]),
        other => panic!("{other:?}"),
    }
}

#[test]
fn place_kinds_round_trip() {
    for k in [Auto, Films, Shows] {
        assert_eq!(PlaceKind::from_code(k.code()), k);
    }
    assert_eq!(PlaceKind::from_code(9), Auto);
}

#[test]
fn generated_names_never_panic() {
    const PIECES: &[&str] = &[
        "S",
        "s01",
        "E",
        "e02",
        "x",
        "1x",
        "-",
        " - ",
        ".",
        "_",
        "(",
        ")",
        "[",
        "]",
        "{",
        "}",
        "2021",
        "1999",
        "03",
        "14",
        "Part",
        "pt",
        "VI",
        "cd",
        "dvd",
        "tmdbid-",
        "imdb=tt",
        "9",
        "Season 1/",
        "Specials/",
        "/",
        "Extras/",
        "sample",
        "1080p",
        "Ä",
        "ß",
        "İ",
        "名",
        " ",
        "Episode",
        "special",
        "edition-",
        "Director's",
        "Cut",
        ".mkv",
        "~",
        "'",
    ];
    let mut seed: u64 = 0x5eed;
    for _ in 0..5000 {
        let mut name = String::new();
        seed = seed
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        let n = (seed >> 59) as usize + 1;
        for _ in 0..n {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            name.push_str(PIECES[(seed >> 33) as usize % PIECES.len()]);
        }
        for kind in [Auto, Films, Shows] {
            let _ = recognise(&name, kind);
        }
        let _ = is_excluded(&name);
    }
}

#[test]
fn a_titles_extras_folder_is_kept_out_by_how_its_name_ends() {
    for rel in [
        "Fog (2004) Season 4/Fog S04 Extras/A Recap.mkv",
        "Fog (2004) Season 4/Fog S04 Extras/Hidden Extras/Bloopers.mkv",
        "Paper Boat (2019)/Paper Boat Bonus Features/Making Of.mkv",
        "Paper Boat (2019)/Special Features/Making Of.mkv",
    ] {
        assert!(is_excluded(rel), "{rel}");
    }
    // not at a place's top, and not a name that only holds the word
    for rel in [
        "Hidden Extras/Paper Boat (2019).mkv",
        "The Extras Club (2010)/The Extras Club (2010).mkv",
        "Films/Bonus Round (2011)/Bonus Round (2011).mkv",
    ] {
        assert!(!is_excluded(rel), "{rel}");
    }
}

#[test]
fn the_folders_above_a_file_name_it_too() {
    assert_eq!(
        folder_titles("harbour_lights_ii_2000/Harbour.Lights.2.2000.UHD.Remux.2160p.mkv"),
        vec![("harbour lights ii".to_string(), Some(2000))]
    );
    // the nearest first; a season folder says nothing
    let t = folder_titles("fog_2013/Fog.S01.1080p.BluRay.x264-GRP/Season 1/fog.s01e01.mkv");
    assert_eq!(t.last(), Some(&("fog".to_string(), Some(2013))));
    assert!(folder_titles("Paper Boat (2019).mkv").is_empty());
}
