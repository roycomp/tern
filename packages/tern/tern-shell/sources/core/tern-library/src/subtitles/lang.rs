// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The languages subtitles are looked for in: our code (ISO 639-2/T, with a region where the
//! provider keeps variants apart, as `tern_api::subtitles::LANGUAGES` has them, which a test of
//! `tern-host` holds equal to [`ALL`]) and OpenSubtitles.com's codes for it.

/// A language: `(our code, its region, the provider's codes)`, the provider's sorted, as its
/// `languages` parameter wants them.
pub type Entry = (&'static str, Option<&'static str>, &'static [&'static str]);

/// Every language asked for.
pub const ALL: [Entry; 70] = [
    ("afr", None, &["af"]),
    ("sqi", None, &["sq"]),
    ("ara", None, &["ar"]),
    ("hye", None, &["hy"]),
    ("aze", None, &["az-az"]),
    ("eus", None, &["eu"]),
    ("bel", None, &["be"]),
    ("ben", None, &["bn"]),
    ("bos", None, &["bs"]),
    ("bre", None, &["br"]),
    ("bul", None, &["bg"]),
    ("mya", None, &["my"]),
    ("cat", None, &["ca"]),
    ("zho", Some("CN"), &["zh-cn"]),
    ("zho", Some("TW"), &["zh-tw"]),
    ("zho", Some("HK"), &["zh-ca"]),
    ("hrv", None, &["hr"]),
    ("ces", None, &["cs"]),
    ("dan", None, &["da"]),
    ("nld", None, &["nl"]),
    ("eng", None, &["en"]),
    ("epo", None, &["eo"]),
    ("est", None, &["et"]),
    ("fin", None, &["fi"]),
    ("fra", None, &["fr"]),
    ("glg", None, &["gl"]),
    ("kat", None, &["ka"]),
    ("deu", None, &["de"]),
    ("ell", None, &["el"]),
    ("heb", None, &["he"]),
    ("hin", None, &["hi"]),
    ("hun", None, &["hu"]),
    ("isl", None, &["is"]),
    ("ind", None, &["id"]),
    ("gle", None, &["ga"]),
    ("ita", None, &["it"]),
    ("jpn", None, &["ja"]),
    ("kan", None, &["kn"]),
    ("kaz", None, &["kk"]),
    ("khm", None, &["km"]),
    ("kor", None, &["ko"]),
    ("lav", None, &["lv"]),
    ("lit", None, &["lt"]),
    ("ltz", None, &["lb"]),
    ("mkd", None, &["mk"]),
    ("msa", None, &["ms"]),
    ("mal", None, &["ml"]),
    ("mon", None, &["mn"]),
    ("nor", None, &["no"]),
    ("oci", None, &["oc"]),
    ("fas", None, &["fa"]),
    ("pol", None, &["pl"]),
    ("por", Some("BR"), &["pt-br"]),
    ("por", Some("PT"), &["pt-pt"]),
    ("ron", None, &["ro"]),
    ("rus", None, &["ru"]),
    ("srp", None, &["sr"]),
    ("sin", None, &["si"]),
    ("slk", None, &["sk"]),
    ("slv", None, &["sl"]),
    // Spanish as such, and Spain's
    ("spa", None, &["es", "sp"]),
    // Latin America's
    ("spa", Some("419"), &["ea"]),
    ("swe", None, &["sv"]),
    ("tgl", None, &["tl"]),
    ("tam", None, &["ta"]),
    ("tel", None, &["te"]),
    ("tha", None, &["th"]),
    ("tur", None, &["tr"]),
    ("ukr", None, &["uk"]),
    ("vie", None, &["vi"]),
];

/// The provider's codes for a language; none for one that isn't offered.
pub fn provider_codes(code: &str, region: Option<&str>) -> Option<&'static [&'static str]> {
    ALL.iter()
        .find(|(c, r, _)| *c == code && *r == region)
        .map(|(_, _, p)| *p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    #[test]
    fn each_language_once_with_codes_of_its_own() {
        let ours: BTreeSet<_> = ALL.iter().map(|(c, r, _)| (*c, *r)).collect();
        assert_eq!(ours.len(), ALL.len());
        let mut theirs = BTreeSet::new();
        for (code, region, provider) in ALL {
            assert_eq!(
                tern_core::language::canonical(code).as_deref(),
                Some(code),
                "ISO 639-2/T"
            );
            let tag = region.map_or(code.to_string(), |r| format!("{code}-{r}"));
            assert!(tern_core::kept::valid_language(&tag), "{tag}");
            assert!(!provider.is_empty() && provider.is_sorted());
            for p in provider {
                assert!(
                    p.bytes().all(|b| b.is_ascii_lowercase() || b == b'-'),
                    "{p}: as a query has it"
                );
                assert!(theirs.insert(*p), "{p} is two languages'");
                // the two-letter codes that are ISO 639-1's say the same language
                if region.is_none() && !matches!(*p, "sp" | "az-az") {
                    assert_eq!(tern_core::language::canonical(p).as_deref(), Some(code));
                }
            }
        }
    }

    #[test]
    fn variants_are_kept_apart() {
        assert_eq!(provider_codes("por", Some("BR")), Some(&["pt-br"][..]));
        assert_eq!(provider_codes("por", Some("PT")), Some(&["pt-pt"][..]));
        assert_eq!(provider_codes("por", None), None);
        assert_eq!(provider_codes("zho", Some("TW")), Some(&["zh-tw"][..]));
        assert_eq!(provider_codes("spa", None), Some(&["es", "sp"][..]));
        assert_eq!(provider_codes("eng", Some("US")), None);
        assert_eq!(provider_codes("xx", None), None);
    }
}
