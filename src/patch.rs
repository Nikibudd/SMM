//! Patch mods (#4): instead of replacing a whole game file, a mod can ship
//! edits to it, so several mods can change one file and the edits survive
//! game updates.
//!
//! The patch for game file `<path>` is `patches\<path>.patch.json` in the
//! mod folder, e.g. `patches\Survival\Scripts\game\SurvivalGame.lua.patch.json`:
//!
//! ```json
//! { "edits": [
//!     { "append": "dofile( \"$CONTENT_DATA/Scripts/commands.lua\" )" },
//!     { "find": "local a = 1", "replace": "local a = 2" },
//!     { "find": ["function X()", "\tfoo()"], "after": "\tbar()" }
//! ] }
//! ```
//!
//! Every text may be a string or a list of lines. Edits:
//! - `append` / `prepend`: add lines at the end / start. These always fit,
//!   so mods that only add lines (e.g. one that loads their own script,
//!   which wraps the game's functions) never conflict.
//! - `find` with `replace`, `before` or `after`: `find` must occur exactly
//!   once in the file as it is at that point. If not, the patch doesn't fit
//!   (another mod or a game update changed those lines) and the build stops
//!   with an error naming the mod, the file and the mods that changed it
//!   first.
//!
//! Patches apply in load order, on top of the game's file or of the whole
//! file a mod replaces it with. Line endings follow the file (game scripts
//! are CRLF); patch texts may use either.

use anyhow::{bail, Context, Result};
use serde::Deserialize;
use std::path::Path;

/// The suffix of a patch file.
pub const SUFFIX: &str = ".patch.json";

#[derive(Debug, Deserialize)]
#[serde(untagged)]
enum Text {
    One(String),
    Lines(Vec<String>),
}

impl Text {
    fn get(&self) -> String {
        match self {
            Text::One(s) => s.replace("\r\n", "\n"),
            Text::Lines(l) => l.join("\n").replace("\r\n", "\n"),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Edit {
    #[serde(default)]
    append: Option<Text>,
    #[serde(default)]
    prepend: Option<Text>,
    #[serde(default)]
    find: Option<Text>,
    #[serde(default)]
    replace: Option<Text>,
    #[serde(default)]
    before: Option<Text>,
    #[serde(default)]
    after: Option<Text>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Patch {
    edits: Vec<Edit>,
}

impl Patch {
    pub fn load(path: &Path) -> Result<Patch> {
        let text = std::fs::read_to_string(path).with_context(|| format!("Couldn't read {}", path.display()))?;
        let patch: Patch = serde_json::from_str(text.trim_start_matches('\u{feff}'))
            .with_context(|| format!("{} isn't a valid patch", path.display()))?;
        for (i, e) in patch.edits.iter().enumerate() {
            let n = |t: &Option<Text>| t.is_some() as u8;
            let find_ops = n(&e.replace) + n(&e.before) + n(&e.after);
            let ok = match (e.append.is_some(), e.prepend.is_some(), e.find.is_some()) {
                (true, false, false) | (false, true, false) => find_ops == 0,
                (false, false, true) => find_ops == 1,
                _ => false,
            };
            if !ok {
                bail!(
                    "{}: edit {} needs exactly one of \"append\", \"prepend\", or \"find\" with one of \"replace\", \"before\", \"after\"",
                    path.display(),
                    i + 1
                );
            }
        }
        Ok(patch)
    }

    /// Applies the edits to `text`. `Err` holds why an edit doesn't fit.
    pub fn apply(&self, text: &str) -> std::result::Result<String, String> {
        let crlf = text.contains("\r\n");
        let mut s = text.replace("\r\n", "\n");
        for e in &self.edits {
            if let Some(a) = &e.append {
                if !s.is_empty() && !s.ends_with('\n') {
                    s.push('\n');
                }
                s.push_str(&a.get());
                s.push('\n');
            } else if let Some(p) = &e.prepend {
                s = format!("{}\n{s}", p.get());
            } else if let Some(f) = &e.find {
                let find = f.get();
                let first = find.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
                if find.is_empty() {
                    return Err("an empty \"find\"".into());
                }
                let mut hits = s.match_indices(&find);
                let Some((at, _)) = hits.next() else {
                    return Err(format!("can't find the lines starting with {first:?}"));
                };
                if hits.next().is_some() {
                    return Err(format!("the lines starting with {first:?} occur more than once"));
                }
                let end = at + find.len();
                s = if let Some(r) = &e.replace {
                    format!("{}{}{}", &s[..at], r.get(), &s[end..])
                } else if let Some(b) = &e.before {
                    format!("{}{}\n{}", &s[..at], b.get(), &s[at..])
                } else if let Some(a) = &e.after {
                    format!("{}\n{}{}", &s[..end], a.get(), &s[end..])
                } else {
                    unreachable!("checked in load")
                };
            }
        }
        Ok(if crlf { s.replace('\n', "\r\n") } else { s })
    }
}

/// The game file a patch file is for: `Survival\x.lua.patch.json` ->
/// `Survival\x.lua`; `None` if it isn't named like a patch.
pub fn target(rel: &Path) -> Option<std::path::PathBuf> {
    let s = rel.to_string_lossy();
    let cut = s.len().checked_sub(SUFFIX.len())?;
    (cut > 0 && s.is_char_boundary(cut) && s[cut..].eq_ignore_ascii_case(SUFFIX)).then(|| s[..cut].into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn patch(json: &str) -> Patch {
        let t = crate::testdir::TestDir::new("patch");
        t.write("p.patch.json", json);
        Patch::load(&t.path("p.patch.json")).unwrap()
    }

    #[test]
    fn applies_edits_and_keeps_crlf() {
        let p = patch(
            r#"{ "edits": [
                { "append": "dofile( \"x.lua\" )" },
                { "prepend": ["-- top", "-- two"] },
                { "find": "local a = 1", "replace": "local a = 2" },
                { "find": ["function X()", "\tfoo()"], "after": "\tbar()" },
                { "find": "end", "before": "\t-- last" }
            ] }"#,
        );
        let src = "local a = 1\r\nfunction X()\r\n\tfoo()\r\nend\r\n";
        assert_eq!(
            p.apply(src).unwrap(),
            "-- top\r\n-- two\r\nlocal a = 2\r\nfunction X()\r\n\tfoo()\r\n\tbar()\r\n\t-- last\r\nend\r\ndofile( \"x.lua\" )\r\n"
        );
        assert!(!p.apply(&src.replace("\r\n", "\n")).unwrap().contains('\r'), "LF stays LF");
    }

    #[test]
    fn appends_stack() {
        let a = patch(r#"{ "edits": [ { "append": "a()" } ] }"#);
        let b = patch(r#"{ "edits": [ { "append": "b()" } ] }"#);
        assert_eq!(b.apply(&a.apply("x()").unwrap()).unwrap(), "x()\na()\nb()\n");
    }

    #[test]
    fn reports_edits_that_dont_fit() {
        let p = patch(r#"{ "edits": [ { "find": ["", "  local a = 1"], "replace": "x" } ] }"#);
        assert!(p.apply("local b").unwrap_err().contains("\"local a = 1\""));
        assert!(p.apply("\n  local a = 1\n\n  local a = 1").unwrap_err().contains("more than once"));
    }

    #[test]
    fn rejects_bad_edits() {
        let t = crate::testdir::TestDir::new("patch-bad");
        for (i, bad) in [
            r#"{ "edits": [ { "find": "a" } ] }"#,
            r#"{ "edits": [ { "find": "a", "replace": "b", "after": "c" } ] }"#,
            r#"{ "edits": [ { "append": "a", "replace": "b" } ] }"#,
            r#"{ "edits": [ { "apend": "a" } ] }"#,
        ]
        .iter()
        .enumerate()
        {
            let f = format!("{i}.patch.json");
            t.write(&f, bad);
            assert!(Patch::load(&t.path(&f)).is_err(), "{bad}");
        }
    }

    #[test]
    fn patch_targets() {
        assert_eq!(target(Path::new(r"Survival\a.lua.patch.json")), Some(PathBuf::from(r"Survival\a.lua")));
        assert_eq!(target(Path::new(r"Data\b.json.PATCH.JSON")), Some(PathBuf::from(r"Data\b.json")));
        assert_eq!(target(Path::new(r"Survival\a.lua")), None);
        assert_eq!(target(Path::new(".patch.json")), None);
    }
}
