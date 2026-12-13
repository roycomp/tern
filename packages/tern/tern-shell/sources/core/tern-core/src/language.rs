// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! Language codes: a file's stream tag and the user's preference brought to one form, so
//! `ger`, `deu`, `de` and `de-DE` all compare equal.
//!
//! The one form is ISO 639-2/T (`deu`). Accepted: ISO 639-1 (`de`, and the withdrawn `iw`,
//! `in`, `ji` that Java-made files still carry), ISO 639-2/B (`ger`, also the withdrawn `scc`
//! and `scr`), ISO 639-2/T and any other three-letter code (ISO 639-3, `yue`) as it is, and a
//! BCP 47 tag by its primary subtag (`pt-BR` is `por`). Case doesn't matter. `und`, `mul`,
//! `mis` and `zxx` say nothing about the language, so they match nothing.

/// ISO 639-1 to ISO 639-2/T, every code of ISO 639-1 (`bh` included, withdrawn in 2021) and
/// the three withdrawn ones still found in files.
const ISO_639_1: &[(&str, &str)] = &[
    ("aa", "aar"),
    ("ab", "abk"),
    ("ae", "ave"),
    ("af", "afr"),
    ("ak", "aka"),
    ("am", "amh"),
    ("an", "arg"),
    ("ar", "ara"),
    ("as", "asm"),
    ("av", "ava"),
    ("ay", "aym"),
    ("az", "aze"),
    ("ba", "bak"),
    ("be", "bel"),
    ("bg", "bul"),
    ("bh", "bih"),
    ("bi", "bis"),
    ("bm", "bam"),
    ("bn", "ben"),
    ("bo", "bod"),
    ("br", "bre"),
    ("bs", "bos"),
    ("ca", "cat"),
    ("ce", "che"),
    ("ch", "cha"),
    ("co", "cos"),
    ("cr", "cre"),
    ("cs", "ces"),
    ("cu", "chu"),
    ("cv", "chv"),
    ("cy", "cym"),
    ("da", "dan"),
    ("de", "deu"),
    ("dv", "div"),
    ("dz", "dzo"),
    ("ee", "ewe"),
    ("el", "ell"),
    ("en", "eng"),
    ("eo", "epo"),
    ("es", "spa"),
    ("et", "est"),
    ("eu", "eus"),
    ("fa", "fas"),
    ("ff", "ful"),
    ("fi", "fin"),
    ("fj", "fij"),
    ("fo", "fao"),
    ("fr", "fra"),
    ("fy", "fry"),
    ("ga", "gle"),
    ("gd", "gla"),
    ("gl", "glg"),
    ("gn", "grn"),
    ("gu", "guj"),
    ("gv", "glv"),
    ("ha", "hau"),
    ("he", "heb"),
    ("hi", "hin"),
    ("ho", "hmo"),
    ("hr", "hrv"),
    ("ht", "hat"),
    ("hu", "hun"),
    ("hy", "hye"),
    ("hz", "her"),
    ("ia", "ina"),
    ("id", "ind"),
    ("ie", "ile"),
    ("ig", "ibo"),
    ("ii", "iii"),
    ("ik", "ipk"),
    ("in", "ind"),
    ("io", "ido"),
    ("is", "isl"),
    ("it", "ita"),
    ("iu", "iku"),
    ("iw", "heb"),
    ("ja", "jpn"),
    ("ji", "yid"),
    ("jv", "jav"),
    ("ka", "kat"),
    ("kg", "kon"),
    ("ki", "kik"),
    ("kj", "kua"),
    ("kk", "kaz"),
    ("kl", "kal"),
    ("km", "khm"),
    ("kn", "kan"),
    ("ko", "kor"),
    ("kr", "kau"),
    ("ks", "kas"),
    ("ku", "kur"),
    ("kv", "kom"),
    ("kw", "cor"),
    ("ky", "kir"),
    ("la", "lat"),
    ("lb", "ltz"),
    ("lg", "lug"),
    ("li", "lim"),
    ("ln", "lin"),
    ("lo", "lao"),
    ("lt", "lit"),
    ("lu", "lub"),
    ("lv", "lav"),
    ("mg", "mlg"),
    ("mh", "mah"),
    ("mi", "mri"),
    ("mk", "mkd"),
    ("ml", "mal"),
    ("mn", "mon"),
    ("mr", "mar"),
    ("ms", "msa"),
    ("mt", "mlt"),
    ("my", "mya"),
    ("na", "nau"),
    ("nb", "nob"),
    ("nd", "nde"),
    ("ne", "nep"),
    ("ng", "ndo"),
    ("nl", "nld"),
    ("nn", "nno"),
    ("no", "nor"),
    ("nr", "nbl"),
    ("nv", "nav"),
    ("ny", "nya"),
    ("oc", "oci"),
    ("oj", "oji"),
    ("om", "orm"),
    ("or", "ori"),
    ("os", "oss"),
    ("pa", "pan"),
    ("pi", "pli"),
    ("pl", "pol"),
    ("ps", "pus"),
    ("pt", "por"),
    ("qu", "que"),
    ("rm", "roh"),
    ("rn", "run"),
    ("ro", "ron"),
    ("ru", "rus"),
    ("rw", "kin"),
    ("sa", "san"),
    ("sc", "srd"),
    ("sd", "snd"),
    ("se", "sme"),
    ("sg", "sag"),
    ("si", "sin"),
    ("sk", "slk"),
    ("sl", "slv"),
    ("sm", "smo"),
    ("sn", "sna"),
    ("so", "som"),
    ("sq", "sqi"),
    ("sr", "srp"),
    ("ss", "ssw"),
    ("st", "sot"),
    ("su", "sun"),
    ("sv", "swe"),
    ("sw", "swa"),
    ("ta", "tam"),
    ("te", "tel"),
    ("tg", "tgk"),
    ("th", "tha"),
    ("ti", "tir"),
    ("tk", "tuk"),
    ("tl", "tgl"),
    ("tn", "tsn"),
    ("to", "ton"),
    ("tr", "tur"),
    ("ts", "tso"),
    ("tt", "tat"),
    ("tw", "twi"),
    ("ty", "tah"),
    ("ug", "uig"),
    ("uk", "ukr"),
    ("ur", "urd"),
    ("uz", "uzb"),
    ("ve", "ven"),
    ("vi", "vie"),
    ("vo", "vol"),
    ("wa", "wln"),
    ("wo", "wol"),
    ("xh", "xho"),
    ("yi", "yid"),
    ("yo", "yor"),
    ("za", "zha"),
    ("zh", "zho"),
    ("zu", "zul"),
];

/// ISO 639-2/B to /T: the twenty languages whose two forms differ, and the withdrawn
/// bibliographic codes for Serbian and Croatian.
const BIBLIOGRAPHIC: &[(&str, &str)] = &[
    ("alb", "sqi"),
    ("arm", "hye"),
    ("baq", "eus"),
    ("bur", "mya"),
    ("chi", "zho"),
    ("cze", "ces"),
    ("dut", "nld"),
    ("fre", "fra"),
    ("geo", "kat"),
    ("ger", "deu"),
    ("gre", "ell"),
    ("ice", "isl"),
    ("mac", "mkd"),
    ("mao", "mri"),
    ("may", "msa"),
    ("per", "fas"),
    ("rum", "ron"),
    ("scc", "srp"),
    ("scr", "hrv"),
    ("slo", "slk"),
    ("tib", "bod"),
    ("wel", "cym"),
];

/// Codes that name no particular language.
const NO_LANGUAGE: &[&str] = &["und", "mul", "mis", "zxx"];

/// The ISO 639-2/T form of a language tag, or `None` when the tag names no language (empty,
/// `und`, not letters, a two-letter code ISO 639-1 doesn't have).
pub fn canonical(tag: &str) -> Option<String> {
    let primary = tag.trim().split(['-', '_']).next().unwrap_or("");
    if !primary.bytes().all(|b| b.is_ascii_alphabetic()) {
        return None;
    }
    let code = primary.to_ascii_lowercase();
    match code.len() {
        2 => ISO_639_1
            .iter()
            .find(|(two, _)| *two == code)
            .map(|(_, three)| three.to_string()),
        3 if NO_LANGUAGE.contains(&code.as_str()) => None,
        3 => Some(
            BIBLIOGRAPHIC
                .iter()
                .find(|(b, _)| *b == code)
                .map_or(code.clone(), |(_, t)| t.to_string()),
        ),
        _ => None,
    }
}

/// Whether a stream's tag is the language `wanted` (already canonical).
pub fn matches(tag: &str, wanted: &str) -> bool {
    canonical(tag).is_some_and(|c| c == wanted)
}

/// A preference list as the setting gives it (`eng,ger`): canonical codes, earliest first,
/// without repeats. Empty, or only `any`, is no preference (an empty list). `Err` names the
/// first entry that is no language code.
pub fn parse_preferences(value: &str) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for entry in value.split(',').map(str::trim).filter(|e| !e.is_empty()) {
        if entry.eq_ignore_ascii_case("any") {
            continue;
        }
        match canonical(entry) {
            Some(code) => {
                if !out.contains(&code) {
                    out.push(code);
                }
            }
            None => return Err(entry.to_string()),
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_form_of_a_language_is_one_code() {
        for tag in ["ger", "deu", "de", "DE", "Ger", "de-DE", "de_AT", " deu "] {
            assert_eq!(canonical(tag).as_deref(), Some("deu"), "{tag}");
        }
        for tag in ["fre", "fra", "fr", "fr-CA"] {
            assert_eq!(canonical(tag).as_deref(), Some("fra"), "{tag}");
        }
        assert_eq!(canonical("eng").as_deref(), Some("eng"));
        assert_eq!(canonical("en-US").as_deref(), Some("eng"));
        assert_eq!(canonical("chi").as_deref(), Some("zho"));
        assert_eq!(canonical("zh-Hans").as_deref(), Some("zho"));
        assert_eq!(canonical("iw").as_deref(), Some("heb"));
        assert_eq!(canonical("scc").as_deref(), Some("srp"));
        // three-letter codes outside the table stay as they are
        assert_eq!(canonical("yue").as_deref(), Some("yue"));
        assert_eq!(canonical("fil").as_deref(), Some("fil"));
    }

    #[test]
    fn tags_that_name_no_language() {
        for tag in [
            "", "und", "UND", "mul", "zxx", "mis", "xx", "e", "engl", "e1g", "12",
        ] {
            assert_eq!(canonical(tag), None, "{tag:?}");
        }
    }

    #[test]
    fn the_tables_are_consistent() {
        // two-letter keys are unique and every target is a three-letter code
        for (i, (two, three)) in ISO_639_1.iter().enumerate() {
            assert_eq!(two.len(), 2);
            assert_eq!(three.len(), 3);
            assert!(
                ISO_639_1[i + 1..].iter().all(|(t, _)| t != two),
                "{two} twice"
            );
            assert!(
                BIBLIOGRAPHIC.iter().all(|(b, _)| b != three),
                "{two} maps to a B code"
            );
        }
        assert_eq!(ISO_639_1.len(), 184 + 3);
        for (b, t) in BIBLIOGRAPHIC {
            assert!(
                ISO_639_1.iter().any(|(_, three)| three == t),
                "{b} -> {t} has no ISO 639-1 code"
            );
        }
    }

    #[test]
    fn preferences_are_read_in_order() {
        assert_eq!(
            parse_preferences("eng").unwrap_or_default(),
            vec!["eng".to_string()]
        );
        assert_eq!(
            parse_preferences(" GER, en ,fra,deu").unwrap_or_default(),
            vec!["deu".to_string(), "eng".to_string(), "fra".to_string()]
        );
        assert_eq!(parse_preferences(""), Ok(Vec::new()));
        assert_eq!(parse_preferences("any"), Ok(Vec::new()));
        assert_eq!(parse_preferences("ANY"), Ok(Vec::new()));
        assert_eq!(parse_preferences("english"), Err("english".to_string()));
        assert_eq!(parse_preferences("eng,xx"), Err("xx".to_string()));
        assert!(matches("ger", "deu") && matches("de", "deu") && !matches("und", "deu"));
    }
}
