// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Languages by name: a track's or a setting's by its ISO 639-2/T code, and those subtitles
//! are searched in online (`tern_api::subtitles::LANGUAGES`), their variants told apart.

use tern_api::subtitles::Language;

/// A code (ISO 639-2/T), its variant's region, its two-letter code (ISO 639-1), its name. A
/// language with variants has its plain name too, for a track that doesn't say which.
const NAMES: [(&str, Option<&str>, &str, &str); 72] = [
    ("afr", None, "af", "Afrikaans"),
    ("sqi", None, "sq", "Albanian"),
    ("ara", None, "ar", "Arabic"),
    ("hye", None, "hy", "Armenian"),
    ("aze", None, "az", "Azerbaijani"),
    ("eus", None, "eu", "Basque"),
    ("bel", None, "be", "Belarusian"),
    ("ben", None, "bn", "Bengali"),
    ("bos", None, "bs", "Bosnian"),
    ("bre", None, "br", "Breton"),
    ("bul", None, "bg", "Bulgarian"),
    ("mya", None, "my", "Burmese"),
    ("cat", None, "ca", "Catalan"),
    ("zho", None, "zh", "Chinese"),
    ("zho", Some("CN"), "zh", "Chinese (simplified)"),
    ("zho", Some("TW"), "zh", "Chinese (traditional)"),
    ("zho", Some("HK"), "zh", "Chinese (Cantonese)"),
    ("hrv", None, "hr", "Croatian"),
    ("ces", None, "cs", "Czech"),
    ("dan", None, "da", "Danish"),
    ("nld", None, "nl", "Dutch"),
    ("eng", None, "en", "English"),
    ("epo", None, "eo", "Esperanto"),
    ("est", None, "et", "Estonian"),
    ("fin", None, "fi", "Finnish"),
    ("fra", None, "fr", "French"),
    ("glg", None, "gl", "Galician"),
    ("kat", None, "ka", "Georgian"),
    ("deu", None, "de", "German"),
    ("ell", None, "el", "Greek"),
    ("heb", None, "he", "Hebrew"),
    ("hin", None, "hi", "Hindi"),
    ("hun", None, "hu", "Hungarian"),
    ("isl", None, "is", "Icelandic"),
    ("ind", None, "id", "Indonesian"),
    ("gle", None, "ga", "Irish"),
    ("ita", None, "it", "Italian"),
    ("jpn", None, "ja", "Japanese"),
    ("kan", None, "kn", "Kannada"),
    ("kaz", None, "kk", "Kazakh"),
    ("khm", None, "km", "Khmer"),
    ("kor", None, "ko", "Korean"),
    ("lav", None, "lv", "Latvian"),
    ("lit", None, "lt", "Lithuanian"),
    ("ltz", None, "lb", "Luxembourgish"),
    ("mkd", None, "mk", "Macedonian"),
    ("msa", None, "ms", "Malay"),
    ("mal", None, "ml", "Malayalam"),
    ("mon", None, "mn", "Mongolian"),
    ("nor", None, "no", "Norwegian"),
    ("oci", None, "oc", "Occitan"),
    ("fas", None, "fa", "Persian"),
    ("pol", None, "pl", "Polish"),
    ("por", None, "pt", "Portuguese"),
    ("por", Some("BR"), "pt", "Portuguese (Brazil)"),
    ("por", Some("PT"), "pt", "Portuguese (Portugal)"),
    ("ron", None, "ro", "Romanian"),
    ("rus", None, "ru", "Russian"),
    ("srp", None, "sr", "Serbian"),
    ("sin", None, "si", "Sinhala"),
    ("slk", None, "sk", "Slovak"),
    ("slv", None, "sl", "Slovenian"),
    ("spa", None, "es", "Spanish"),
    ("spa", Some("419"), "es", "Spanish (Latin America)"),
    ("swe", None, "sv", "Swedish"),
    ("tgl", None, "tl", "Tagalog"),
    ("tam", None, "ta", "Tamil"),
    ("tel", None, "te", "Telugu"),
    ("tha", None, "th", "Thai"),
    ("tur", None, "tr", "Turkish"),
    ("ukr", None, "uk", "Ukrainian"),
    ("vie", None, "vi", "Vietnamese"),
];

/// A language by its code; none for one Home has no name for.
pub fn name(code: &str) -> Option<&'static str> {
    NAMES
        .iter()
        .find(|(c, region, ..)| *c == code && region.is_none())
        .map(|(.., n)| *n)
}

/// A language as it is offered for a search, its variant told: `Portuguese (Brazil)`.
pub fn full(l: &Language) -> String {
    let known = NAMES
        .iter()
        .find(|(c, region, ..)| *c == l.code && *region == l.region.as_deref());
    if let Some((.., n)) = known {
        return n.to_string();
    }
    let n = name(&l.code).unwrap_or(&l.code);
    match &l.region {
        Some(r) => format!("{n} ({r})"),
        None => n.to_string(),
    }
}

/// A tag of a code and a region this names (`por-BR`), as a subtitle got online has it.
pub fn of_tag(tag: &str) -> Option<&'static str> {
    let (code, region) = tag.split_once('-')?;
    NAMES
        .iter()
        .find(|(c, r, ..)| *c == code && *r == Some(region))
        .map(|(.., n)| *n)
}

/// How well `l` is what `locale` (`pt-BR`, `en-US`, `ja`) speaks: none for another language,
/// 2 for its very variant, 1 for the language alone.
pub fn speaks(l: &Language, locale: &str) -> Option<u8> {
    let (two, region) = locale
        .split_once('-')
        .map_or((locale, None), |(l, r)| (l, Some(r)));
    let same = NAMES
        .iter()
        .any(|(c, _, short, _)| *c == l.code && *short == two);
    same.then(|| 1 + u8::from(l.region.is_some() && l.region.as_deref() == region))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;
    use tern_api::subtitles::LANGUAGES;

    #[test]
    fn every_language_offered_has_a_name_of_its_own() {
        let names: BTreeSet<String> = LANGUAGES
            .iter()
            .map(|(c, r)| {
                let l = Language::new(c, *r);
                let known = NAMES.iter().any(|(k, v, ..)| k == c && v == r);
                assert!(known, "{l:?} has no name");
                full(&l)
            })
            .collect();
        assert_eq!(names.len(), LANGUAGES.len());
        // a track's code is named too, whichever its variant
        assert!(LANGUAGES.iter().all(|(c, _)| name(c).is_some()));
        // and one the core may offer later shows as well as it can
        assert_eq!(full(&Language::new("por", Some("AO"))), "Portuguese (AO)");
        assert_eq!(full(&Language::new("xyz", None)), "xyz");
    }

    #[test]
    fn a_tag_and_a_locale_find_their_language() {
        assert_eq!(of_tag("por-BR"), Some("Portuguese (Brazil)"));
        assert_eq!(of_tag("por"), None);
        assert_eq!(of_tag("por-XX"), None);
        let br = Language::new("por", Some("BR"));
        assert_eq!(speaks(&br, "pt-BR"), Some(2));
        assert_eq!(speaks(&br, "pt-PT"), Some(1));
        assert_eq!(speaks(&br, "en-US"), None);
        assert_eq!(speaks(&Language::new("eng", None), "en-US"), Some(1));
        assert_eq!(speaks(&Language::new("jpn", None), "ja"), Some(1));
    }
}
