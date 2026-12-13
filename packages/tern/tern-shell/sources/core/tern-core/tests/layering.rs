// SPDX-License-Identifier: MIT
// Copyright (C) 2026-present Tern (https://github.com/roycomp/tern)

//! The guard for "a core and a UI, apart" (docs/decisions/0011-core-and-ui-apart.md, point 7):
//! reads every crate's Cargo.toml in the workspace as text and fails when
//!
//! - a crate sits in neither `core/` nor `ui/` and isn't the binary (`tern-shell/`), or a path
//!   dependency names a directory that is none of the workspace's crates;
//! - a UI crate (anything under `ui/`) depends on a Tern crate other than `tern-api`;
//! - the text UI, the core's own front end, does the same: it lives in `core/` but is built on
//!   `tern-api` only, like any UI (ADR-0011, point 4);
//! - a core crate depends on a crate under `ui/`;
//! - a core crate other than the text UI depends on the text UI (the binary names the front
//!   end, never the core);
//! - `tern-api` depends on a Tern crate: it is the boundary both sides build on, plain data
//!   with nothing of the core's, its runtime, its devices or a UI (ADR-0011, point 1);
//! - the binary (`tern-shell/`) depends on a Tern crate other than `tern-host`, `tern-api` and
//!   the front ends (the text UI and the crates under `ui/`): it reads its arguments, runs the
//!   core's runtime and names its front end (ADR-0011, points 5 and 10), so what it needs of
//!   the core goes through `tern-host`, and a front end's needs through `tern-api`.
//!
//! A core crate may depend on `tern-api` (the host does: it speaks it to the front end).
//!
//! tern-api's fakes (its feature `fake`: the fake core, sessions, settings and TV) are for
//! tests: a crate enables them under `[dev-dependencies]` only. The test fails a normal or
//! build dependency on tern-api that enables `fake` (its own `features`, or the workspace's
//! entry it takes), a feature of any crate's that enables it (`"tern-api/fake"`, `"x?/fake"`
//! through a renamed dependency), and a feature of tern-api's own that includes it (`default`
//! among them), so no fake is compiled into the program.
//!
//! A front end (the text UI, every crate under `ui/`) and the host's converter
//! (`core/tern-host/src/api.rs`) match enums without a catch-all arm, so a variant the API
//! (or, in the converter, the core) adds stops their build: clippy's `wildcard_enum_match_arm`
//! holds it, and this test fails a front end whose manifest doesn't forbid the lint
//! (`[lints.clippy] wildcard_enum_match_arm = "forbid"`, its own or the workspace's through
//! `lints.workspace = true`), and the converter without
//! `#![forbid(clippy::wildcard_enum_match_arm)]` ([`wildcards`]): forbidden, not denied, as
//! an `allow` in the sources would silently undo a `deny`. The text UI's
//! `tests/wildcards.rs` runs clippy on a planted wildcard to show the lint failing it, and on
//! an `allow` of it to show the `forbid` refusing that. What
//! the lint doesn't see: a wildcard inside a pattern (`Request::Playback(_)` beside
//! `Request::Browse(BrowseRequest::List { .. })` covers every playback request), `if let`,
//! `let … else` and `matches!`, which are catch-alls by nature; the reviewer's to catch.
//!
//! Every kind of dependency counts: `[dependencies]`, `[dev-dependencies]`,
//! `[build-dependencies]` (and the `_` spellings), under `[target.'…']` too, in every form TOML
//! allows: `[dependencies.<name>]` tables, dotted keys, inline tables at any level
//! (`dependencies = { … }`, `target = { 'cfg(…)' = { … } }`), and `workspace = true` through the
//! root's `[workspace.dependencies]`. A Tern crate is any crate found in the workspace, by its
//! package name (or the `package = "…"` of a renamed dependency, or the crate a `path` points
//! at). What it can't read it doesn't pass: a dependency table that isn't a table, or an escape
//! anywhere in a key or in a name or path it reads, is a failure. It also fails when a crate's `lib`, `bin`,
//! `test`, `example` or `bench` path or its `build` script lies outside the crate's own
//! directory (compiling another crate's files with no dependency), and when a symbolic link
//! sits directly in `core/` or `ui/` (cargo would build it as a member). `#[path]` and
//! `include!` in the code are the reviewer's to catch.
//!
//! Where it lives: in tern-core, beside the write guard (`tests/no_writes.rs`). tern-core is the
//! crate every core crate is built on, and it keeps its name and place through every step of
//! ADR-0011, so the workspace's `cargo test` and `cargo test -p tern-core` always run it; and it
//! is on the core's side, which a UI's author never edits in the same commit as `ui/` (ADR-0011,
//! points 7 and 10), so a UI can't loosen the rule it is held to. Not in the binary, whose
//! manifest a new front end edits, nor in `tern-api`, which doesn't exist yet.
//!
//! No exceptions: until ADR-0011's step 10 (the tightening) [`EXCEPTIONS`] listed the
//! dependencies that still broke the rules, each deleted by the step that dropped it; the last
//! two (the text UI demo's dev-dependencies on tern-core and tern-input) went when the demo moved
//! onto tern-api's fake core. The list stays, empty, and fails closed: a line in it is a problem
//! of its own and excuses nothing, so a dev-only crossing fails as a normal one does. A new need
//! across the line is an addition to `tern-api`.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Where the workspace's crates live, relative to `sources/`: `core/<crate>`, `ui/<crate>`,
/// and the binary's directory (its crate has the same name).
const CORE: &str = "core";
const UI: &str = "ui";
const BINARY: &str = "tern-shell";
/// The one Tern crate a UI may depend on: the boundary.
const API: &str = "tern-api";
/// The core's own front end: a core crate by its place, a UI by its dependencies.
const TEXT_UI: &str = "tern-text-ui";
/// The core's runtime, out of the binary since step 3: a core crate, and the one the binary
/// runs.
const HOST: &str = "tern-host";

/// What the binary may depend on, said when it depends on more.
const BINARY_RULE: &str = "the binary depends on tern-host, tern-api and the front ends only";
/// What `tern-api` may depend on, said when it depends on more.
const API_RULE: &str = "tern-api depends on no Tern crate";
/// Clippy's lint against a catch-all arm over an enum.
const WILDCARDS: &str = "wildcard_enum_match_arm";
/// Why a front end and the converter deny it, said when one doesn't.
const WILDCARD_RULE: &str = "a front end matches the API's enums with no catch-all arm, so a \
                             new variant stops its build (forbidden, so no `allow` undoes it)";
/// The host's converter, relative to `sources/`.
const CONVERTER: &str = "core/tern-host/src/api.rs";

/// tern-api's feature that compiles its fakes.
const FAKE: &str = "fake";
/// Where it may be enabled, said when it is enabled elsewhere.
const FAKE_RULE: &str = "the fakes are for tests: enable tern-api's `fake` under \
                         [dev-dependencies] only";

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Normal,
    Dev,
    Build,
}

impl Kind {
    fn table(self) -> &'static str {
        match self {
            Kind::Normal => "[dependencies]",
            Kind::Dev => "[dev-dependencies]",
            Kind::Build => "[build-dependencies]",
        }
    }
}

/// Dependencies that break the rules and are let through: (crate, the Tern crate it depends on,
/// kind). None since step 10, and none may come back: [`check`] reports every line here as a
/// problem and lets nothing through for it.
const EXCEPTIONS: &[(&str, &str, Kind)] = &[];

/// What [`check`] says of a line in [`EXCEPTIONS`].
const NO_EXCEPTIONS: &str = "the layering has no exceptions since ADR-0011's step 10: delete \
                             the line; a need across the line is an addition to tern-api";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Side {
    Core,
    Ui,
    Binary,
    Elsewhere,
}

/// The side a crate's directory (relative to `sources/`, `/`-separated) puts it on.
fn side(dir: &str) -> Side {
    if dir == BINARY {
        return Side::Binary;
    }
    match dir.split_once('/') {
        Some((CORE, name)) if !name.contains('/') => Side::Core,
        Some((UI, name)) if !name.contains('/') => Side::Ui,
        _ => Side::Elsewhere,
    }
}

/// A dependency entry, as written.
#[derive(Default)]
struct Entry {
    package: Option<String>,
    path: Option<String>,
    workspace: bool,
    /// The features it enables.
    features: Vec<String>,
}

impl Entry {
    fn set(&mut self, key: &[String], value: &str) {
        match key {
            [k] if k == "package" => self.package = Some(unquote(value)),
            [k] if k == "path" => self.path = Some(unquote(value)),
            [k] if k == "workspace" => self.workspace = value.trim() == "true",
            [k] if k == "features" => self.features.extend(strings(value.trim())),
            _ => {}
        }
    }
}

/// What a manifest says that matters here.
#[derive(Default)]
struct Manifest {
    name: Option<String>,
    /// By kind and key; kind `None` for `[workspace.dependencies]`.
    deps: BTreeMap<(Option<Kind>, String), Entry>,
    /// The files it builds from, named in the manifest: (key, path as written).
    files: Vec<(String, String)>,
    /// Its `[features]`: (name, what each enables).
    features: Vec<(String, Vec<String>)>,
    /// The level it gives clippy's `wildcard_enum_match_arm` (`[lints.clippy]`), and for the
    /// root the workspace's (`[workspace.lints.clippy]`).
    wildcards: Option<String>,
    /// `lints.workspace = true`: it takes the workspace's lints.
    lints_workspace: bool,
    /// Statements it can't read: an escape in a key, a name or a path; a dependency table that
    /// is no table.
    unread: Vec<String>,
}

/// A manifest as statements: `[table]` headers and `key = value` pairs, comments dropped and a
/// value that spans lines (an array, a multi-line string) kept whole.
fn statements(text: &str) -> Vec<String> {
    let c: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut depth = 0i32;
    let mut i = 0;
    while i < c.len() {
        let ch = c[i];
        match ch {
            '"' | '\'' => {
                let n = if c.get(i + 1) == Some(&ch) && c.get(i + 2) == Some(&ch) {
                    3
                } else {
                    1
                };
                let end = string_end(&c, i + n, ch, n);
                cur.extend(&c[i..end]);
                i = end;
                continue;
            }
            '#' => {
                while i < c.len() && c[i] != '\n' {
                    i += 1;
                }
                continue;
            }
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            '\n' if depth <= 0 => {
                out.push(cur.trim().to_string());
                cur.clear();
                depth = 0;
            }
            _ => {}
        }
        cur.push(ch);
        i += 1;
    }
    out.push(cur.trim().to_string());
    out.retain(|s| !s.is_empty());
    out
}

/// Just past the string whose body starts at `from`, closed by `n` times `quote`.
fn string_end(c: &[char], from: usize, quote: char, n: usize) -> usize {
    let mut i = from;
    while i < c.len() {
        if quote == '"' && c[i] == '\\' {
            i += 2;
        } else if i + n <= c.len() && c[i..i + n].iter().all(|&x| x == quote) {
            return i + n;
        } else if n == 1 && c[i] == '\n' {
            return i;
        } else {
            i += 1;
        }
    }
    c.len()
}

/// `s` split at each `sep` outside strings, brackets and braces.
fn split_top(s: &str, sep: char) -> Vec<&str> {
    let mut out = Vec::new();
    let (mut quote, mut escaped, mut depth, mut start) = (None, false, 0, 0);
    for (i, ch) in s.char_indices() {
        if let Some(q) = quote {
            if escaped {
                escaped = false;
            } else if q == '"' && ch == '\\' {
                escaped = true;
            } else if ch == q {
                quote = None;
            }
            continue;
        }
        match ch {
            '"' | '\'' => quote = Some(ch),
            '[' | '{' => depth += 1,
            ']' | '}' => depth -= 1,
            _ if ch == sep && depth == 0 => {
                out.push(&s[start..i]);
                start = i + ch.len_utf8();
            }
            _ => {}
        }
    }
    out.push(&s[start..]);
    out
}

fn unquote(s: &str) -> String {
    let s = s.trim();
    for q in ["\"\"\"", "'''", "\"", "'"] {
        if s.len() >= 2 * q.len()
            && let Some(inner) = s.strip_prefix(q).and_then(|t| t.strip_suffix(q))
        {
            // a multi-line string drops the newline right after its opening quotes
            return inner.strip_prefix('\n').unwrap_or(inner).to_string();
        }
    }
    s.to_string()
}

/// A string or an array of strings, as its strings; `true` and `false` have none.
fn strings(v: &str) -> Vec<String> {
    match v.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        Some(inner) => split_top(inner, ',')
            .into_iter()
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(unquote)
            .collect(),
        None if v == "true" || v == "false" => Vec::new(),
        None => vec![unquote(v)],
    }
}

/// `a."b.c".d` as its parts.
fn dotted(s: &str) -> Vec<String> {
    split_top(s, '.').into_iter().map(unquote).collect()
}

/// `[a.b]` or `[[a.b]]` as its key; `None` for a `key = value` statement.
fn header(st: &str) -> Option<Vec<String>> {
    let inner = st.strip_prefix('[')?.strip_suffix(']')?;
    let inner = inner
        .strip_prefix('[')
        .and_then(|t| t.strip_suffix(']'))
        .unwrap_or(inner);
    Some(dotted(inner))
}

fn key_value(st: &str) -> Option<(Vec<String>, &str)> {
    let parts = split_top(st, '=');
    let key = parts.first()?;
    let value = st.get(key.len() + 1..)?;
    Some((dotted(key), value.trim()))
}

/// Where a dependency's key is in a full key: `dependencies.<key>`,
/// `target.<cfg>.dev-dependencies.<key>`, `workspace.dependencies.<key>` (kind `None`).
fn dep_table(key: &[String]) -> Option<(Option<Kind>, usize)> {
    let kind = |s: &str| match s {
        "dependencies" => Some(Kind::Normal),
        "dev-dependencies" | "dev_dependencies" => Some(Kind::Dev),
        "build-dependencies" | "build_dependencies" => Some(Kind::Build),
        _ => None,
    };
    match key {
        [first, ..] if kind(first).is_some() => Some((kind(first), 1)),
        [t, _, third, ..] if t == "target" && kind(third).is_some() => Some((kind(third), 3)),
        [w, d, ..] if w == "workspace" && d == "dependencies" => Some((None, 2)),
        _ => None,
    }
}

/// `key = value` as leaves: an inline table's entries, and those of an array of inline tables,
/// become keys of their own, so `dependencies = { x = { path = "…" } }` reads as
/// `dependencies.x.path = "…"`. An empty table is a leaf.
fn flatten(key: Vec<String>, value: &str, out: &mut Vec<(Vec<String>, Option<String>)>) {
    if let Some(inner) = value.strip_prefix('{').and_then(|t| t.strip_suffix('}')) {
        let parts: Vec<_> = split_top(inner, ',')
            .into_iter()
            .filter_map(|part| key_value(part.trim()))
            .collect();
        if !parts.is_empty() {
            for (k, v) in parts {
                flatten(key.iter().cloned().chain(k).collect(), v, out);
            }
            return;
        }
    } else if let Some(inner) = value.strip_prefix('[').and_then(|t| t.strip_suffix(']')) {
        let tables: Vec<&str> = split_top(inner, ',')
            .into_iter()
            .map(str::trim)
            .filter(|t| t.starts_with('{'))
            .collect();
        if !tables.is_empty() {
            for t in tables {
                flatten(key.clone(), t, out);
            }
            return;
        }
    }
    out.push((key, Some(value.to_string())));
}

fn read_manifest(text: &str) -> Manifest {
    let mut m = Manifest::default();
    // every header (no value) and every leaf, with its full key
    let mut leaves = Vec::new();
    let mut table = Vec::new();
    for st in statements(text) {
        if let Some(h) = header(&st) {
            table = h;
            leaves.push((table.clone(), None));
        } else if let Some((k, v)) = key_value(&st) {
            flatten(table.iter().cloned().chain(k).collect(), v, &mut leaves);
        }
    }
    for (key, value) in leaves {
        let shown = || format!("`{} = {}`", key.join("."), value.as_deref().unwrap_or("{}"));
        let target = matches!(key.as_slice(), [t, p]
            if p == "path" && ["lib", "bin", "test", "example", "bench"].contains(&t.as_str()));
        // an escape names the same key or path to cargo, and this test doesn't decode them:
        // anywhere in a key, or in a name or a path it reads, it fails
        let read = target || key == ["package", "name"] || key == ["package", "build"];
        if key.iter().any(|k| k.contains('\\'))
            || (read && value.as_deref().is_some_and(|v| v.contains('\\')))
        {
            m.unread.push(shown());
            continue;
        }
        if key == ["package", "name"] {
            m.name = value.as_deref().map(unquote);
            continue;
        }
        if let Some(v) = &value
            && (target || key == ["package", "build"])
        {
            m.files
                .extend(strings(v).into_iter().map(|f| (key.join("."), f)));
        }
        if let ([table, feature], Some(v)) = (key.as_slice(), &value)
            && table == "features"
        {
            m.features.push((feature.clone(), strings(v.trim())));
        }
        let lint = |k: &[String]| match k {
            [l, c, w] | [l, c, w, _] => l == "lints" && c == "clippy" && w == WILDCARDS,
            _ => false,
        };
        let level = match key.as_slice() {
            [w, rest @ ..] if w == "workspace" && lint(rest) => Some(rest),
            rest if lint(rest) => Some(rest),
            _ => None,
        };
        if let (Some(rest), Some(v)) = (level, &value)
            && (rest.len() == 3 || rest[3] == "level")
        {
            m.wildcards = Some(unquote(v));
        }
        if key == ["lints", "workspace"] {
            m.lints_workspace = value.as_deref().is_some_and(|v| v.trim() == "true");
        }
        let Some((kind, at)) = dep_table(&key) else {
            continue;
        };
        let Some(alias) = key.get(at) else {
            // `dependencies = …` that is no table: Cargo refuses it, and so does this test
            if value.as_deref().is_some_and(|v| v.replace(' ', "") != "{}") {
                m.unread.push(shown());
            }
            continue;
        };
        let rest = &key[at + 1..];
        let named = matches!(rest, [k] if k == "package" || k == "path");
        if named && value.as_deref().is_some_and(|v| v.contains('\\')) {
            m.unread.push(shown());
            continue;
        }
        let entry = m.deps.entry((kind, alias.clone())).or_default();
        if let Some(v) = &value {
            entry.set(rest, v);
        }
    }
    m
}

/// `path` from `base`, both relative to `sources/`; one that leaves `sources/` starts `../`, an
/// absolute one stays as it is.
fn join(base: &str, path: &str) -> String {
    if path.starts_with('/') {
        return path.to_string();
    }
    let mut parts: Vec<&str> = base.split('/').filter(|p| !p.is_empty()).collect();
    for p in path.split('/') {
        match p {
            "" | "." => {}
            ".." => {
                if parts.pop().is_none() {
                    return format!("../{path}");
                }
            }
            _ => parts.push(p),
        }
    }
    parts.join("/")
}

/// The rules over a workspace: `root` is `sources/Cargo.toml`, `crates` each crate's directory
/// (relative to `sources/`, `/`-separated) and manifest. Returns what breaks them.
fn check(
    root: &str,
    crates: &[(String, String)],
    exceptions: &[(&str, &str, Kind)],
) -> Vec<String> {
    let root = read_manifest(root);
    let read: Vec<(&str, Manifest)> = crates
        .iter()
        .map(|(dir, text)| (dir.as_str(), read_manifest(text)))
        .collect();
    let mut problems = Vec::new();
    let unread = |dir: &str, what: &String| {
        format!(
            "{dir}: {what}: the test can't read it (an escape, or a dependency table that is no \
             table); write it plainly, as `name = {{ path = \"…\" }}` in a [dependencies] table"
        )
    };
    problems.extend(root.unread.iter().map(|u| unread("Cargo.toml", u)));
    let workspace = root.deps;
    let mut by_name = BTreeMap::new();
    let mut by_dir = BTreeMap::new();
    for (dir, m) in &read {
        problems.extend(m.unread.iter().map(|u| unread(dir, u)));
        let Some(name) = m.name.clone() else {
            problems.push(format!("{dir}/Cargo.toml: no [package] name"));
            continue;
        };
        let s = side(dir);
        if s == Side::Elsewhere {
            problems.push(format!(
                "{dir}: crate `{name}` sits in neither {CORE}/ nor {UI}/ and isn't the binary \
                 ({BINARY}/)"
            ));
        }
        if s == Side::Binary && name != BINARY {
            problems.push(format!(
                "{dir}: the binary's crate is `{BINARY}`, not `{name}`"
            ));
        }
        if (name == API || name == TEXT_UI || name == HOST) && s != Side::Core {
            problems.push(format!("{dir}: `{name}` belongs in {CORE}/"));
        }
        for (key, file) in &m.files {
            if !join(dir, file).starts_with(&format!("{dir}/")) {
                problems.push(format!(
                    "{dir}: `{key} = \"{file}\"` lies outside the crate's directory: a crate \
                     builds its own files only"
                ));
            }
        }
        by_dir.insert(dir.to_string(), name.clone());
        by_name.insert(name, s);
    }
    if by_name.get("tern-core") != Some(&Side::Core)
        || !by_name.values().any(|s| *s == Side::Binary)
    {
        problems.push(format!(
            "no tern-core in {CORE}/ or no binary in {BINARY}/: has the layout moved? Update \
             CORE, UI and BINARY here with ADR-0011"
        ));
    }
    for (c, d, k) in exceptions {
        problems.push(format!(
            "an exception for `{c}` -> `{d}` in {}: {NO_EXCEPTIONS}",
            k.table()
        ));
    }
    for (dir, m) in &read {
        let Some(name) = m.name.as_deref() else {
            continue;
        };
        let from = side(dir);
        // the keys its dependencies on tern-api go by, for its features
        let mut api_aliases = Vec::new();
        for ((kind, key), entry) in &m.deps {
            let Some(kind) = *kind else {
                continue;
            };
            let own = &entry.features;
            let (base, entry) = if entry.workspace {
                match workspace.get(&(None, key.clone())) {
                    Some(w) => ("", w),
                    None => {
                        problems.push(format!(
                            "{dir}: `{key}` has workspace = true, but the root's \
                             [workspace.dependencies] has no `{key}`"
                        ));
                        continue;
                    }
                }
            } else {
                (*dir, entry)
            };
            let mut dep = entry.package.clone().unwrap_or_else(|| key.clone());
            if let Some(path) = &entry.path {
                match by_dir.get(&join(base, path)) {
                    Some(n) => dep = n.clone(),
                    None => {
                        problems.push(format!(
                            "{dir}: `{key}` in {} has path \"{path}\", which is none of the \
                             workspace's crates",
                            kind.table()
                        ));
                        continue;
                    }
                }
            }
            let Some(&to) = by_name.get(&dep) else {
                continue;
            };
            if dep == API {
                api_aliases.push(key.clone());
                let fake = own.iter().chain(&entry.features).any(|f| f == FAKE);
                if fake && kind != Kind::Dev {
                    problems.push(format!(
                        "{dir}: `{name}` enables tern-api's `{FAKE}` in {}: {FAKE_RULE}",
                        kind.table()
                    ));
                }
            }
            let rule = if from == Side::Ui || name == TEXT_UI {
                (dep != API).then_some("a UI depends on no Tern crate but tern-api")
            } else if name == API {
                Some(API_RULE)
            } else if from == Side::Binary {
                // named, not by side: a crate elsewhere, or a core crate but these, fails
                let front_end = dep == TEXT_UI || to == Side::Ui;
                (dep != HOST && dep != API && !front_end).then_some(BINARY_RULE)
            } else if from == Side::Core && to == Side::Ui {
                Some("a core crate depends on no UI crate")
            } else if from == Side::Core && dep == TEXT_UI {
                Some("only the binary depends on the text UI")
            } else {
                None
            };
            if let Some(rule) = rule {
                problems.push(format!(
                    "{dir}: `{name}` has `{dep}` in {}: {rule}",
                    kind.table()
                ));
            }
        }
        for (feature, enables) in &m.features {
            for item in enables {
                let fake = if name == API {
                    feature != FAKE && item == FAKE
                } else {
                    item.split_once('/').is_some_and(|(dep, f)| {
                        f == FAKE && api_aliases.contains(&dep.trim_end_matches('?').to_string())
                    })
                };
                if fake {
                    problems.push(format!(
                        "{dir}: `{name}`'s feature `{feature}` enables tern-api's `{FAKE}` \
                         (`{item}`): {FAKE_RULE}"
                    ));
                }
            }
        }
    }
    problems
}

/// The front ends whose manifests don't forbid clippy's `wildcard_enum_match_arm`, and the
/// converter, if its source (`converter`) doesn't: what breaks the wildcard rule.
fn wildcards(root: &str, crates: &[(String, String)], converter: &str) -> Vec<String> {
    let root = read_manifest(root);
    let mut problems = Vec::new();
    for (dir, text) in crates {
        let m = read_manifest(text);
        let Some(name) = m.name.as_deref() else {
            continue;
        };
        if side(dir) != Side::Ui && name != TEXT_UI {
            continue;
        }
        let level = if m.lints_workspace {
            root.wildcards.as_deref()
        } else {
            m.wildcards.as_deref()
        };
        if level != Some("forbid") {
            problems.push(format!(
                "{dir}: `{name}` doesn't forbid clippy's `{WILDCARDS}` (`[lints.clippy] \
                 {WILDCARDS} = \"forbid\"`): {WILDCARD_RULE}"
            ));
        }
    }
    let forbidden = converter
        .lines()
        .map(str::trim)
        .any(|l| l == format!("#![forbid(clippy::{WILDCARDS})]"));
    if !forbidden {
        problems.push(format!(
            "{CONVERTER}: no `#![forbid(clippy::{WILDCARDS})]`: the converter matches the \
             core's and the API's enums with no catch-all arm, so a new variant on either side \
             stops its build"
        ));
    }
    problems
}

/// Every Cargo.toml below `dir` but the workspace's own: (directory relative to `sources`,
/// text). Hidden directories, `target` and symbolic links are left out, except directly in
/// `core/` and `ui/`, where cargo's `*` takes every directory as a member: there a hidden or
/// `target` directory is read too, and a symbolic link is a problem.
fn manifests(
    sources: &Path,
    dir: &Path,
    out: &mut Vec<(String, String)>,
    problems: &mut Vec<String>,
) {
    let rel = |p: &Path| -> String {
        let parts: Vec<String> = p
            .strip_prefix(sources)
            .unwrap_or(p)
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect();
        parts.join("/")
    };
    let members = dir == sources.join(CORE) || dir == sources.join(UI);
    let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("{}: {e}", dir.display()));
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let path = e.path();
        let Ok(kind) = e.file_type() else {
            problems.push(format!("{}: can't tell what it is", rel(&path)));
            continue;
        };
        if kind.is_symlink() && members {
            problems.push(format!(
                "{}: a symbolic link in {CORE}/ or {UI}/, which cargo would build as a member \
                 the test can't place; make it a directory",
                rel(&path)
            ));
        } else if kind.is_dir() && (members || (!name.starts_with('.') && name != "target")) {
            manifests(sources, &path, out, problems);
        } else if kind.is_file() && name == "Cargo.toml" && dir != sources {
            let text =
                fs::read_to_string(&path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
            out.push((rel(dir), text));
        }
    }
}

#[test]
fn core_and_ui_stay_apart() {
    let sources = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sources = sources.canonicalize().unwrap_or(sources);
    let root_path = sources.join("Cargo.toml");
    let root =
        fs::read_to_string(&root_path).unwrap_or_else(|e| panic!("{}: {e}", root_path.display()));
    let (mut crates, mut problems) = (Vec::new(), Vec::new());
    manifests(&sources, &sources, &mut crates, &mut problems);
    crates.sort();
    for (dir, _) in &crates {
        eprintln!("crate {dir}: {:?}", side(dir));
    }
    problems.extend(check(&root, &crates, EXCEPTIONS));
    let converter_path = sources.join(CONVERTER);
    let converter = fs::read_to_string(&converter_path)
        .unwrap_or_else(|e| panic!("{}: {e}", converter_path.display()));
    problems.extend(wildcards(&root, &crates, &converter));
    assert!(
        problems.is_empty(),
        "the workspace breaks ADR-0011's layering (docs/decisions/0011-core-and-ui-apart.md; the \
         rules: tern-core/tests/layering.rs). A UI reaches the core through tern-api only; \
         the core never depends on a UI; the binary on tern-host, tern-api and the front ends \
         only:\n{}",
        problems.join("\n")
    );
}

#[test]
fn every_kind_of_crossing_is_caught() {
    let root = r#"
        [workspace]
        members = ["core/*", "ui/*", "tern-shell"]
        [workspace.dependencies]
        core = { package = "tern-core", path = "core/tern-core" }
    "#;
    let krate = |dir: &str, name: &str, deps: &str| {
        (
            dir.to_string(),
            format!("[package]\nname = \"{name}\" # the crate\n{deps}\n"),
        )
    };
    let crates = [
        krate("core/tern-core", "tern-core", ""),
        krate("core/tern-input", "tern-input", ""),
        krate(
            "core/tern-api",
            "tern-api",
            "[dependencies]\ntern-core = { path = \"../tern-core\" }",
        ),
        // a dev-dependency on a UI crate
        krate(
            "core/tern-media",
            "tern-media",
            "[dev-dependencies]\nglass = { package = \"tern-glass-ui\", path = \"../../ui/glass\" }",
        ),
        // the core naming its front end
        krate(
            "core/tern-host",
            "tern-host",
            "[dependencies.tern-text-ui]\npath = \"../tern-text-ui\"",
        ),
        // a dependency an exception names, and one it doesn't: both fail
        krate(
            "core/tern-text-ui",
            TEXT_UI,
            "[dependencies]\ntern-api.path = \"../tern-api\"\ntern-core = { path = \"../tern-core\" }\n\
             [build-dependencies]\ntern-input = { path = \"../tern-input\" }",
        ),
        krate(
            "tern-shell",
            BINARY,
            "[dependencies]\ncore = { workspace = true }\n\
             tern-text-ui = { path = \"../core/tern-text-ui\" }\n\
             tern-glass-ui = { path = \"../ui/glass\" }",
        ),
        // tern-api allowed; a dev-dependency through the workspace, a target's dependency by
        // name, another UI; comments and strings that only look like dependencies
        krate(
            "ui/glass",
            "tern-glass-ui",
            "description = \"\"\"\n[dependencies]\ntern-core = \"1\"\n\"\"\"\n\
             [dependencies]\ntern-api = { path = \"../../core/tern-api\" }\n\
             # tern-input = { path = \"../../core/tern-input\" }\n\
             [dev-dependencies]\ncore.workspace = true\n\
             [target.'cfg(target_os = \"linux\")'.dependencies]\ntern-input = \"0.1\"\n\
             [target.\"aarch64-unknown-linux-gnu\".build-dependencies]\nother = { path = \"../other\" }",
        ),
        krate("ui/other", "tern-other-ui", ""),
        // outside the layout, and a path out of the workspace
        krate(
            "crates/old",
            "tern-old",
            "[dependencies]\nx = { path = \"../../../elsewhere\" }",
        ),
    ];
    let mut problems = check(
        root,
        &crates,
        &[
            (TEXT_UI, "tern-core", Kind::Normal),
            (TEXT_UI, "tern-media", Kind::Normal),
        ],
    );
    let t = TEXT_UI;
    let ui = "a UI depends on no Tern crate but tern-api";
    let mut expected = vec![
        "core/tern-media: `tern-media` has `tern-glass-ui` in [dev-dependencies]: a core crate \
         depends on no UI crate"
            .to_string(),
        format!(
            "core/tern-host: `tern-host` has `{t}` in [dependencies]: only the binary depends on \
             the text UI"
        ),
        format!("core/tern-text-ui: `{t}` has `tern-core` in [dependencies]: {ui}"),
        format!("core/tern-text-ui: `{t}` has `tern-input` in [build-dependencies]: {ui}"),
        format!("ui/glass: `tern-glass-ui` has `tern-core` in [dev-dependencies]: {ui}"),
        format!("ui/glass: `tern-glass-ui` has `tern-input` in [dependencies]: {ui}"),
        format!("ui/glass: `tern-glass-ui` has `tern-other-ui` in [build-dependencies]: {ui}"),
        "crates/old: crate `tern-old` sits in neither core/ nor ui/ and isn't the binary \
         (tern-shell/)"
            .to_string(),
        "crates/old: `x` in [dependencies] has path \"../../../elsewhere\", which is none of the \
         workspace's crates"
            .to_string(),
        format!("core/tern-api: `tern-api` has `tern-core` in [dependencies]: {API_RULE}"),
        // through the workspace, under another name; its text UI and glass are front ends
        format!("tern-shell: `{BINARY}` has `tern-core` in [dependencies]: {BINARY_RULE}"),
        format!("an exception for `{t}` -> `tern-core` in [dependencies]: {NO_EXCEPTIONS}"),
        format!("an exception for `{t}` -> `tern-media` in [dependencies]: {NO_EXCEPTIONS}"),
    ];
    problems.sort();
    expected.sort();
    assert_eq!(problems, expected);
}

/// An exception covered its kind of dependency only (step 9 narrowed the text UI's on tern-core
/// to dev-only); since step 10 one covers nothing, of any kind: the text UI's dev-dependency on
/// tern-core fails as a normal one does, with or without its old line, and the line fails too.
#[test]
fn an_exception_covers_its_kind_only() {
    let root = "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]";
    let krate = |dir: &str, name: &str, deps: &str| {
        (
            dir.to_string(),
            format!("[package]\nname = \"{name}\"\n{deps}\n"),
        )
    };
    let ui = |deps: &str| {
        [
            krate("core/tern-core", "tern-core", ""),
            krate("core/tern-api", API, ""),
            krate("core/tern-text-ui", TEXT_UI, deps),
            krate(BINARY, BINARY, ""),
        ]
    };
    let old = [(TEXT_UI, "tern-core", Kind::Dev)];
    let line = format!(
        "an exception for `{TEXT_UI}` -> `tern-core` in [dev-dependencies]: {NO_EXCEPTIONS}"
    );
    let crossing = |table: &str| {
        format!(
            "core/tern-text-ui: `{TEXT_UI}` has `tern-core` in {table}: a UI depends on no Tern \
             crate but tern-api"
        )
    };
    let dev = ui("[dependencies]\ntern-api = { path = \"../tern-api\" }\n\
                  [dev-dependencies]\ntern-core = { path = \"../tern-core\" }");
    assert_eq!(check(root, &dev, &[]), [crossing("[dev-dependencies]")]);
    let mut problems = check(root, &dev, &old);
    problems.sort();
    assert_eq!(problems, [line.clone(), crossing("[dev-dependencies]")]);
    let normal = ui("[dependencies]\ntern-api = { path = \"../tern-api\" }\n\
                     tern-core = { path = \"../tern-core\" }");
    let mut problems = check(root, &normal, &old);
    problems.sort();
    assert_eq!(problems, [line, crossing("[dependencies]")]);
}

#[test]
fn the_core_s_own_crates_stay_in_core() {
    let root = "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]";
    for name in [API, TEXT_UI, HOST] {
        let crates = [
            ("core/tern-core", "tern-core"),
            (BINARY, BINARY),
            ("ui/x", name),
        ]
        .map(|(d, n)| (d.to_string(), format!("[package]\nname = \"{n}\"")));
        assert_eq!(
            check(root, &crates, &[]),
            [format!("ui/x: `{name}` belongs in core/")]
        );
    }
}

/// A workspace of the core's crates, one UI crate (`ui/glass`) and the binary, `tern-api`'s
/// manifest being `api` followed by its `[package]`; what [`check`] finds in it.
fn check_api(api: &str) -> Vec<String> {
    let root = "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]\n\
                [workspace.dependencies]\nlibc = \"0.2\"\n\
                core = { package = \"tern-core\", path = \"core/tern-core\" }";
    let mut crates: Vec<(String, String)> = [
        ("core/tern-core", "tern-core"),
        ("core/tern-display", "tern-display"),
        ("core/tern-input", "tern-input"),
        ("core/tern-media", "tern-media"),
        ("core/tern-host", HOST),
        ("core/tern-text-ui", TEXT_UI),
        ("ui/glass", "tern-glass-ui"),
        (BINARY, BINARY),
    ]
    .map(|(d, n)| (d.to_string(), format!("[package]\nname = \"{n}\"")))
    .to_vec();
    crates.push((
        "core/tern-api".to_string(),
        format!("{api}\n[package]\nname = \"{API}\""),
    ));
    check(root, &crates, &[])
}

#[test]
fn the_api_depends_on_no_tern_crate() {
    // today's manifest: nothing; and crates from outside, which the rule leaves to the review
    for api in [
        "",
        "[dependencies]\n",
        "[dependencies]\nlibc.workspace = true\n[dev-dependencies]\nlibc = \"0.2\"",
    ] {
        assert_eq!(check_api(api), Vec::<String>::new(), "{api}");
    }
    // every Tern crate, the core's runtime, its front end and a UI among them, in each kind of
    // table: one problem each, the API's
    for dep in [
        "tern-core",
        "tern-display",
        "tern-input",
        "tern-media",
        HOST,
        TEXT_UI,
        "tern-glass-ui",
        BINARY,
    ] {
        for (table, kind) in [
            ("dependencies", Kind::Normal),
            ("dev-dependencies", Kind::Dev),
            ("build-dependencies", Kind::Build),
        ] {
            let api = format!("[{table}]\n{dep} = \"0.1\"");
            let want = format!(
                "core/tern-api: `{API}` has `{dep}` in {}: {API_RULE}",
                kind.table()
            );
            assert_eq!(check_api(&api), [want], "{api}");
        }
    }
    // tern-core through the workspace, under another name
    assert_eq!(
        check_api("[dependencies]\ncore = { workspace = true }"),
        [format!(
            "core/tern-api: `{API}` has `tern-core` in [dependencies]: {API_RULE}"
        )]
    );
}

/// A workspace of the core's crates, one UI crate (`ui/glass`) and the binary, whose manifest is
/// `binary` followed by its `[package]`; what [`check`] finds in it.
fn check_binary(binary: &str) -> Vec<String> {
    let root = "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]\n\
                [workspace.dependencies]\nlibc = \"0.2\"\n\
                core = { package = \"tern-core\", path = \"core/tern-core\" }\n\
                host = { package = \"tern-host\", path = \"core/tern-host\" }";
    let mut crates: Vec<(String, String)> = [
        ("core/tern-core", "tern-core"),
        ("core/tern-display", "tern-display"),
        ("core/tern-input", "tern-input"),
        ("core/tern-media", "tern-media"),
        ("core/tern-host", HOST),
        ("core/tern-api", API),
        ("core/tern-text-ui", TEXT_UI),
        ("ui/glass", "tern-glass-ui"),
    ]
    .map(|(d, n)| (d.to_string(), format!("[package]\nname = \"{n}\"")))
    .to_vec();
    crates.push((
        BINARY.to_string(),
        format!("{binary}\n[package]\nname = \"{BINARY}\""),
    ));
    check(root, &crates, &[])
}

#[test]
fn the_binary_depends_on_the_host_the_api_and_front_ends_only() {
    // today's manifest: the host alone; and everything the binary may have, in every table
    let allowed = [
        "[dependencies]\ntern-host = { path = \"../core/tern-host\" }".to_string(),
        "[dependencies]\nhost.workspace = true\ntern-api = { path = \"../core/tern-api\" }\n\
         tern-text-ui = { path = \"../core/tern-text-ui\" }\n\
         glass = { package = \"tern-glass-ui\", path = \"../ui/glass\" }\nlibc.workspace = true\n\
         [dev-dependencies]\ntern-text-ui = \"0.1\"\n[build-dependencies]\nlibc = \"0.2\"\n\
         [target.'cfg(unix)'.dependencies]\ntern-api.path = \"../core/tern-api\""
            .to_string(),
    ];
    for (i, binary) in allowed.iter().enumerate() {
        assert_eq!(
            check_binary(binary),
            Vec::<String>::new(),
            "allowed {i}:\n{binary}"
        );
    }
    // every other crate of the core, in each kind of table and form: one problem each
    for dep in ["tern-core", "tern-display", "tern-input", "tern-media"] {
        let p = format!("path = \"../core/{dep}\"");
        let forms = [
            (format!("[dependencies]\n{dep} = {{ {p} }}"), Kind::Normal),
            (
                format!("[dependencies.x]\npackage = \"{dep}\"\n{p}"),
                Kind::Normal,
            ),
            (format!("[dev-dependencies]\n{dep} = \"0.1\""), Kind::Dev),
            (
                format!("build-dependencies = {{ {dep} = {{ {p} }} }}"),
                Kind::Build,
            ),
            (
                format!("[target.'cfg(unix)'.dependencies]\n{dep}.{p}"),
                Kind::Normal,
            ),
        ];
        for (binary, kind) in forms {
            let want = format!(
                "tern-shell: `{BINARY}` has `{dep}` in {}: {BINARY_RULE}",
                kind.table()
            );
            assert_eq!(check_binary(&binary), [want], "{binary}");
        }
    }
    // tern-core through the workspace under another name, beside the host
    assert_eq!(
        check_binary("[dependencies]\nhost.workspace = true\ncore = { workspace = true }"),
        [format!(
            "tern-shell: `{BINARY}` has `tern-core` in [dependencies]: {BINARY_RULE}"
        )]
    );
    // a Tern crate outside the layout: its own problem, and not one the binary may have
    let root = "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\", \"crates/*\"]";
    let crates = [
        ("core/tern-core", "[package]\nname = \"tern-core\""),
        ("crates/old", "[package]\nname = \"tern-old\""),
        (
            BINARY,
            "[package]\nname = \"tern-shell\"\n[dependencies]\nold = { path = \"../crates/old\" }",
        ),
    ]
    .map(|(d, t)| (d.to_string(), t.to_string()));
    let mut found = check(root, &crates, &[]);
    found.sort();
    assert_eq!(
        found,
        [
            "crates/old: crate `tern-old` sits in neither core/ nor ui/ and isn't the binary \
             (tern-shell/)"
                .to_string(),
            format!("tern-shell: `{BINARY}` has `tern-old` in [dependencies]: {BINARY_RULE}"),
        ]
    );
}

/// A workspace of tern-core, tern-api, the binary and one UI crate, `ui/glass`, whose manifest
/// is `glass`; what [`check`] finds in it.
fn check_glass(glass: &str) -> Vec<String> {
    let root = "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]\n\
                [workspace.dependencies]\ncore = { package = \"tern-core\", path = \"core/tern-core\" }";
    let crates = [
        ("core/tern-core", "[package]\nname = \"tern-core\""),
        ("core/tern-api", "[package]\nname = \"tern-api\""),
        ("tern-shell", "[package]\nname = \"tern-shell\""),
        ("ui/glass", glass),
    ]
    .map(|(d, t)| (d.to_string(), t.to_string()));
    check(root, &crates, &[])
}

#[test]
fn every_form_of_a_dependency_is_read() {
    let pkg = "[package]\nname = \"tern-glass-ui\"\n";
    let p = "path = \"../../core/tern-core\"";
    let forms = [
        (
            format!("{pkg}[dependencies]\ntern-core = {{ {p} }}"),
            Kind::Normal,
        ),
        (format!("{pkg}[dependencies]\ntern-core.{p}"), Kind::Normal),
        (format!("{pkg}[dependencies.tern-core]\n{p}"), Kind::Normal),
        (
            format!("dependencies = {{ tern-core = {{ {p} }} }}\n{pkg}"),
            Kind::Normal,
        ),
        (
            format!("dev-dependencies = {{ tern-core = {{ {p} }} }}\n{pkg}"),
            Kind::Dev,
        ),
        (
            format!("build-dependencies.tern-core = {{ {p} }}\n{pkg}"),
            Kind::Build,
        ),
        (
            format!("{pkg}[target.'cfg(unix)'.dependencies]\ntern-core = {{ {p} }}"),
            Kind::Normal,
        ),
        (
            format!("{pkg}[target.'cfg(unix)']\ndependencies = {{ tern-core = {{ {p} }} }}"),
            Kind::Normal,
        ),
        (
            format!("{pkg}[target.'cfg(target_os = \"linux\")']\ndev-dependencies.tern-core.{p}"),
            Kind::Dev,
        ),
        (
            format!(
                "target = {{ 'cfg(unix)' = {{ build-dependencies = {{ tern-core = {{ {p} }} }} }} }}\n{pkg}"
            ),
            Kind::Build,
        ),
        (
            format!("{pkg}[target]\n\"cfg(unix)\".dependencies.tern-core = \"0.1\""),
            Kind::Normal,
        ),
        (
            format!(
                "{pkg}[target.\"aarch64-unknown-linux-gnu\".build-dependencies.tern-core]\n{p}"
            ),
            Kind::Build,
        ),
        (
            format!("{pkg}[dependencies]\ncore = {{ package = \"tern-core\", {p} }}"),
            Kind::Normal,
        ),
        (
            format!("{pkg}[dev-dependencies]\ncore = {{ workspace = true }}"),
            Kind::Dev,
        ),
        (
            format!("{pkg}[dev_dependencies]\ntern-core = \"0.1\""),
            Kind::Dev,
        ),
        (
            format!("{pkg}[dependencies]\ntern-core = {{\n  {p}, # TOML 1.1\n}}"),
            Kind::Normal,
        ),
        (
            format!("{pkg}[build_dependencies]\n\"tern-core\" = {{ version = \"0.1\" }}"),
            Kind::Build,
        ),
        (
            format!("{pkg}[dependencies]\nx = {{ package = \"\"\"tern-core\"\"\" }}"),
            Kind::Normal,
        ),
    ];
    for (i, (glass, kind)) in forms.iter().enumerate() {
        let want = format!(
            "ui/glass: `tern-glass-ui` has `tern-core` in {}: a UI depends on no Tern crate but \
             tern-api",
            kind.table()
        );
        assert_eq!(check_glass(glass), [want], "form {i}:\n{glass}");
    }
}

#[test]
fn what_it_cannot_read_fails() {
    let pkg = "[package]\nname = \"tern-glass-ui\"\n";
    let p = "path = \"../../core/tern-core\"";
    // TOML escapes (\u0065 is e, \u0061 a, \u002f /) in a table's name, a key, a path, a name
    let e = |t: &str| t.replace('~', "\\");
    let cases = [
        (
            e(&format!(
                "{pkg}[\"dep~u0065ndencies\"]\ntern-core = {{ {p} }}"
            )),
            "can't read",
        ),
        (
            e(&format!(
                "{pkg}[\"dep~u0065ndencies\"]\nx = {{ package = \"tern-core\", {p} }}"
            )),
            "can't read",
        ),
        (
            e(&format!(
                "{pkg}[\"t~u0061rget\".\"cfg(unix)\".dependencies]\ntern-core = {{ {p} }}"
            )),
            "can't read",
        ),
        (
            e(&format!(
                "{pkg}[dependencies]\nx = {{ \"p~u0061ckage\" = \"tern-core\", \"p~u0061th\" = \
                 \"../../core/tern-core\" }}"
            )),
            "can't read",
        ),
        (
            e(&format!(
                "{pkg}[lib]\npath = \"..~u002f..~u002fcore/tern-core/src/lib.rs\""
            )),
            "can't read",
        ),
        (
            e(&format!(
                "{pkg}[lib]\n\"p~u0061th\" = \"../../core/tern-core/src/lib.rs\""
            )),
            "can't read",
        ),
        (e("[package]\nname = \"tern-gl~u0061ss-ui\""), "can't read"),
        (
            format!("{pkg}[dependencies]\n\"tern\\u002dcore\" = \"0.1\""),
            "can't read",
        ),
        (
            format!("{pkg}[dependencies]\nx = {{ package = \"tern\\u002dcore\" }}"),
            "can't read",
        ),
        (format!("dependencies = \"tern-core\"\n{pkg}"), "can't read"),
        (
            format!("{pkg}[target.'cfg(unix)']\ndependencies = \"tern-core\""),
            "can't read",
        ),
        (
            format!("{pkg}[lib]\npath = \"../../core/tern-core/src/lib.rs\""),
            "outside",
        ),
        (format!("{pkg}build = \"../other/build.rs\""), "outside"),
        (
            format!("{pkg}[[bin]]\nname = \"x\"\npath = \"/elsewhere/main.rs\""),
            "outside",
        ),
        (
            format!("bin = [{{ name = \"x\", path = \"../../tern-shell/src/main.rs\" }}]\n{pkg}"),
            "outside",
        ),
    ];
    for (i, (glass, what)) in cases.iter().enumerate() {
        let found = check_glass(glass);
        assert!(
            found.iter().any(|f| f.contains(what))
                && found.iter().all(|f| f.starts_with("ui/glass")),
            "case {i}, {what}: {found:?}\n{glass}"
        );
    }
    // and what is fine: an empty table, a build script that isn't one, files of its own
    let fine = format!(
        "dependencies = {{}}\n{pkg}build = false\n[lib]\npath = \"./src/lib.rs\"\n\
         [[test]]\nname = \"t\"\npath = \"tests/t.rs\"\n[dependencies.tern-api]\n\
         path = \"../../core/tern-api/\""
    );
    assert_eq!(check_glass(&fine), Vec::<String>::new());
}

#[test]
fn a_member_the_walk_cannot_place_fails() {
    let top = std::env::temp_dir().join(format!("tern-layering-{}", std::process::id()));
    let made = (|| -> std::io::Result<()> {
        fs::create_dir_all(top.join("core/real"))?;
        fs::create_dir_all(top.join("ui/.hidden"))?;
        fs::write(
            top.join("core/real/Cargo.toml"),
            "[package]\nname = \"real\"\n",
        )?;
        fs::write(
            top.join("ui/.hidden/Cargo.toml"),
            "[package]\nname = \"hidden\"\n",
        )?;
        std::os::unix::fs::symlink("../core/real", top.join("ui/link"))
    })();
    let (mut crates, mut problems) = (Vec::new(), Vec::new());
    if made.is_ok() {
        manifests(&top, &top, &mut crates, &mut problems);
    }
    let _ = fs::remove_dir_all(&top);
    assert!(made.is_ok(), "{}: {made:?}", top.display());
    crates.sort();
    let dirs: Vec<&str> = crates.iter().map(|(d, _)| d.as_str()).collect();
    assert_eq!(dirs, ["core/real", "ui/.hidden"]);
    assert!(
        problems.len() == 1 && problems[0].starts_with("ui/link: a symbolic link"),
        "{problems:?}"
    );
}

/// A workspace of tern-core, tern-api (its manifest `api` after its `[package]`), the binary
/// and the text UI (`text` after its); the root's `[workspace.dependencies]` has `workspace`.
fn check_fake(text: &str, api: &str, workspace: &str) -> Vec<String> {
    let root = format!(
        "[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]\n\
         [workspace.dependencies]\n{workspace}"
    );
    let crates = [
        (
            "core/tern-core",
            "[package]\nname = \"tern-core\"".to_string(),
        ),
        (
            "core/tern-api",
            format!("[package]\nname = \"{API}\"\n{api}"),
        ),
        (BINARY, format!("[package]\nname = \"{BINARY}\"")),
        (
            "core/tern-text-ui",
            format!("[package]\nname = \"{TEXT_UI}\"\n{text}"),
        ),
    ]
    .map(|(d, t)| (d.to_string(), t));
    check(&root, &crates, &[])
}

#[test]
fn the_fakes_are_for_tests_only() {
    let api = "[features]\nfake = []";
    let normal = "[dependencies]\ntern-api = { path = \"../tern-api\" }\n";
    let dev_fake =
        "[dev-dependencies]\ntern-api = { path = \"../tern-api\", features = [\"fake\"] }";
    let ws = "tern-api = { path = \"core/tern-api\" }";
    // what may be: the fakes for the tests and examples, in a dev-dependency of either form
    for text in [
        format!("{normal}{dev_fake}"),
        format!(
            "{normal}[target.'cfg(unix)'.dev-dependencies]\ntern-api = {{ path = \"../tern-api\", features = [\"fake\"] }}"
        ),
        format!(
            "{normal}[dev-dependencies]\ntern-api = {{ workspace = true, features = [\"fake\"] }}"
        ),
        format!("{normal}[features]\nother = [\"tern-api/x\", \"fake\", \"dep:tern-api\"]"),
    ] {
        assert_eq!(check_fake(&text, api, ws), Vec::<String>::new(), "{text}");
    }
    // a normal or build dependency that enables them, in every form: one problem each
    let t = TEXT_UI;
    let dir = "core/tern-text-ui";
    let dep =
        |table: &str| format!("{dir}: `{t}` enables tern-api's `fake` in {table}: {FAKE_RULE}");
    let cases = [
        (
            "[dependencies]\ntern-api = { path = \"../tern-api\", features = [\"fake\"] }".to_string(),
            ws,
            dep("[dependencies]"),
        ),
        (
            "[dependencies.tern-api]\npath = \"../tern-api\"\nfeatures = [\n  \"other\", # a comment\n  \"fake\",\n]".to_string(),
            ws,
            dep("[dependencies]"),
        ),
        (
            "[dependencies]\napi = { package = \"tern-api\", path = \"../tern-api\", features = [\"fake\"] }".to_string(),
            ws,
            dep("[dependencies]"),
        ),
        (
            "[target.'cfg(unix)'.dependencies]\ntern-api.path = \"../tern-api\"\ntern-api.features = [\"fake\"]".to_string(),
            ws,
            dep("[dependencies]"),
        ),
        (
            format!("{normal}[build-dependencies]\ntern-api = {{ path = \"../tern-api\", features = [\"fake\"] }}"),
            ws,
            dep("[build-dependencies]"),
        ),
        (
            "[dependencies]\ntern-api = { workspace = true, features = [\"fake\"] }".to_string(),
            ws,
            dep("[dependencies]"),
        ),
        (
            format!("[dependencies]\ntern-api.workspace = true\n{dev_fake}"),
            "tern-api = { path = \"core/tern-api\", features = [\"fake\"] }",
            dep("[dependencies]"),
        ),
        // a feature of the crate's that enables them, by the dependency's name or alias
        (
            format!("{normal}[features]\ntesting = [\"tern-api/fake\"]"),
            ws,
            format!("{dir}: `{t}`'s feature `testing` enables tern-api's `fake` (`tern-api/fake`): {FAKE_RULE}"),
        ),
        (
            "[dependencies]\napi = { package = \"tern-api\", path = \"../tern-api\", optional = true }\n\
             [features]\ndefault = [\"api?/fake\"]".to_string(),
            ws,
            format!("{dir}: `{t}`'s feature `default` enables tern-api's `fake` (`api?/fake`): {FAKE_RULE}"),
        ),
        (
            // through its dev-dependency too: a feature is on in the program's build
            format!("{dev_fake}\n[features]\ndefault = [\"tern-api/fake\"]"),
            ws,
            format!("{dir}: `{t}`'s feature `default` enables tern-api's `fake` (`tern-api/fake`): {FAKE_RULE}"),
        ),
    ];
    for (text, ws, want) in &cases {
        assert_eq!(
            check_fake(text, api, ws),
            std::slice::from_ref(want),
            "{text}"
        );
    }
    // tern-api's own features: none but `fake` may include it, `default` least of all
    for (api, feature) in [
        ("[features]\nfake = []\ndefault = [\"fake\"]", "default"),
        ("[features]\nall = [\"fake\"]\nfake = []", "all"),
    ] {
        assert_eq!(
            check_fake(normal, api, ws),
            [format!(
                "core/tern-api: `{API}`'s feature `{feature}` enables tern-api's `fake` (`fake`): \
                 {FAKE_RULE}"
            )],
            "{api}"
        );
    }
}

#[test]
fn front_ends_and_the_converter_deny_wildcard_arms() {
    let root = |lints: &str| {
        format!("[workspace]\nmembers = [\"core/*\", \"ui/*\", \"tern-shell\"]\n{lints}")
    };
    let converter = "//! The converter.\n#![forbid(clippy::wildcard_enum_match_arm)]\n\nuse x;\n";
    let krate = |dir: &str, name: &str, lints: &str| {
        (
            dir.to_string(),
            format!("[package]\nname = \"{name}\"\n{lints}"),
        )
    };
    let lints = "[lints.clippy]\nwildcard_enum_match_arm = \"forbid\"";
    let workspace = |lints: &str| {
        [
            krate("core/tern-core", "tern-core", ""),
            krate("core/tern-host", HOST, ""),
            krate(BINARY, BINARY, ""),
            krate("core/tern-text-ui", TEXT_UI, lints),
            krate("ui/glass", "tern-glass-ui", lints),
        ]
    };
    // forbidden, in each form: nothing to say; the core's other crates need nothing
    for (root_lints, lints) in [
        ("", lints.to_string()),
        (
            "",
            "[lints.clippy]\nwildcard_enum_match_arm = { level = \"forbid\", priority = 1 }"
                .to_string(),
        ),
        (
            "",
            "[lints]\nclippy.wildcard_enum_match_arm = \"forbid\"".to_string(),
        ),
        (
            "[workspace.lints.clippy]\nwildcard_enum_match_arm = \"forbid\"",
            "[lints]\nworkspace = true".to_string(),
        ),
    ] {
        assert_eq!(
            wildcards(&root(root_lints), &workspace(&lints), converter),
            Vec::<String>::new(),
            "{root_lints}\n{lints}"
        );
    }
    // not forbidden (a `deny` among them, which an `allow` undoes): each front end said
    let not = |dir: &str, name: &str| {
        format!(
            "{dir}: `{name}` doesn't forbid clippy's `{WILDCARDS}` (`[lints.clippy] \
             {WILDCARDS} = \"forbid\"`): {WILDCARD_RULE}"
        )
    };
    for (root_lints, lints) in [
        ("", ""),
        ("", "[lints.clippy]\nwildcard_enum_match_arm = \"deny\""),
        (
            "",
            "[lints.clippy]\nwildcard_enum_match_arm = { level = \"deny\", priority = 1 }",
        ),
        (
            "[workspace.lints.clippy]\nwildcard_enum_match_arm = \"deny\"",
            "[lints]\nworkspace = true",
        ),
        ("", "[lints.clippy]\nwildcard_enum_match_arm = \"warn\""),
        (
            "",
            "[lints.clippy]\nwildcard_enum_match_arm = { level = \"allow\" }",
        ),
        ("", "[lints.clippy]\nother = \"forbid\""),
        ("", "# wildcard_enum_match_arm = \"forbid\""),
        (
            "[workspace.lints.clippy]\nwildcard_enum_match_arm = \"warn\"",
            "[lints]\nworkspace = true",
        ),
        ("", "[lints]\nworkspace = true"),
    ] {
        assert_eq!(
            wildcards(&root(root_lints), &workspace(lints), converter),
            [
                not("core/tern-text-ui", TEXT_UI),
                not("ui/glass", "tern-glass-ui")
            ],
            "{root_lints}\n{lints}"
        );
    }
    // the converter: the attribute, not a comment or another level
    let missing = format!("{CONVERTER}: no `#![forbid(clippy::{WILDCARDS})]`");
    for source in [
        "use x;\n",
        "// #![forbid(clippy::wildcard_enum_match_arm)]\nuse x;\n",
        "#![deny(clippy::wildcard_enum_match_arm)]\n",
        "#![warn(clippy::wildcard_enum_match_arm)]\n",
        "#![allow(clippy::wildcard_enum_match_arm)]\n",
        "#![forbid(clippy::wildcard_in_or_patterns)]\n",
    ] {
        let found = wildcards(&root(""), &workspace(lints), source);
        assert!(
            found.len() == 1 && found[0].starts_with(&missing),
            "{source}: {found:?}"
        );
    }
    assert_eq!(
        wildcards(
            &root(""),
            &workspace(lints),
            "#![forbid(clippy::wildcard_enum_match_arm)]"
        ),
        Vec::<String>::new()
    );
}
