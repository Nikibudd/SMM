//! Mod dependencies (#61): a mod lists the mods it needs in its mod.json,
//!
//! ```json
//! "depends": [{ "id": "smm-ui", "version": "0.1.0", "url": "https://.../smm-ui/smm.json" }]
//! ```
//!
//! `version` is the oldest version that works (optional), `url` the needed
//! mod's feed, to install it from (optional). Switching a mod on switches on
//! what it needs; what isn't installed (or is too old) is downloaded from its
//! feed first; a build stops when a need still isn't met.

use crate::mods::Mod;
use crate::profile::Profile;
use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Dependency {
    pub id: String,
    /// The oldest version that works; empty: any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub version: String,
    /// The needed mod's feed (smm.json), to install it from.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub url: String,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Need {
    /// Not in the library.
    Missing,
    /// Installed, but older than `version` (the installed version).
    TooOld(String),
    /// Installed but not switched on in the profile.
    Off,
}

/// A need of a switched-on mod that the profile doesn't meet.
#[derive(Debug, Clone, PartialEq)]
pub struct Problem {
    /// The mod that needs it.
    pub by: String,
    pub dep: Dependency,
    pub need: Need,
}

/// A needed mod to download: a new one, or an update of an installed one.
#[derive(Debug, Clone, PartialEq)]
pub struct Fetch {
    pub id: String,
    pub url: String,
    pub update: bool,
}

fn find<'a>(mods: &'a [Mod], id: &str) -> Option<&'a Mod> {
    mods.iter().find(|m| m.id() == id)
}

/// A mod's name, or its id if it isn't installed.
pub fn name(mods: &[Mod], id: &str) -> String {
    find(mods, id).map_or_else(|| id.to_owned(), |m| m.manifest.name.clone())
}

fn too_old(dep: &Dependency, m: &Mod) -> bool {
    !dep.version.is_empty() && crate::remote::newer(&dep.version, &m.manifest.version)
}

/// Whether the installed mods meet a need (ignoring the profile).
pub fn installed_need(dep: &Dependency, mods: &[Mod]) -> Option<Need> {
    match find(mods, &dep.id) {
        None => Some(Need::Missing),
        Some(m) if too_old(dep, m) => Some(Need::TooOld(m.manifest.version.clone())),
        Some(_) => None,
    }
}

/// What the profile's switched-on mods need and don't get.
pub fn problems(profile: &Profile, mods: &[Mod]) -> Vec<Problem> {
    let mut out = Vec::new();
    for id in profile.enabled() {
        let Some(m) = find(mods, &id) else { continue };
        for dep in &m.manifest.depends {
            let need = match installed_need(dep, mods) {
                Some(n) => n,
                None if !profile.is_enabled(&dep.id) => Need::Off,
                None => continue,
            };
            out.push(Problem { by: id.clone(), dep: dep.clone(), need });
        }
    }
    out
}

/// Switches on the installed mods that the switched-on mods need (and what
/// those need in turn). A needed mod that isn't in the profile yet goes in
/// just before the first mod that needs it. Returns the ids switched on.
pub fn switch_on_needed(profile: &mut Profile, mods: &[Mod]) -> Vec<String> {
    let mut on = Vec::new();
    loop {
        let next = problems(profile, mods).into_iter().find(|p| p.need != Need::Missing && !profile.is_enabled(&p.dep.id));
        let Some(p) = next else { break };
        if !profile.contains(&p.dep.id) {
            let at = profile.mods.iter().position(|m| *m == p.by).unwrap_or(profile.mods.len());
            profile.mods.insert(at, p.dep.id.clone());
        }
        profile.set_enabled(&p.dep.id, true);
        on.push(p.dep.id);
    }
    on
}

/// The needed mods to download: not installed, or older than needed. An
/// update comes from the installed mod's own feed if the need names none.
/// Needs without any feed are left out (`check` reports them).
pub fn to_fetch<'a>(deps: impl IntoIterator<Item = &'a Dependency>, mods: &[Mod]) -> Vec<Fetch> {
    let mut out: Vec<Fetch> = Vec::new();
    for dep in deps {
        if out.iter().any(|f| f.id == dep.id) {
            continue;
        }
        let Some(need) = installed_need(dep, mods) else { continue };
        let update = need != Need::Missing;
        let url = if !dep.url.is_empty() {
            Some(dep.url.clone())
        } else if update {
            find(mods, &dep.id).and_then(crate::remote::feed_of)
        } else {
            None
        };
        if let Some(url) = url {
            out.push(Fetch { id: dep.id.clone(), url, update });
        }
    }
    out
}

/// What the profile's switched-on mods need to download.
pub fn profile_fetch(profile: &Profile, mods: &[Mod]) -> Vec<Fetch> {
    let problems = problems(profile, mods);
    to_fetch(problems.iter().map(|p| &p.dep), mods)
}

/// The switched-on mods that need `id`, directly or through other mods.
pub fn needed_by(profile: &Profile, mods: &[Mod], id: &str) -> Vec<String> {
    let mut need: BTreeSet<String> = BTreeSet::from([id.to_owned()]);
    let mut out = Vec::new();
    loop {
        let more: Vec<String> = profile
            .enabled()
            .into_iter()
            .filter(|m| !need.contains(m))
            .filter(|m| find(mods, m).is_some_and(|m| m.manifest.depends.iter().any(|d| need.contains(&d.id))))
            .collect();
        if more.is_empty() {
            break;
        }
        for m in more {
            need.insert(m.clone());
            out.push(m);
        }
    }
    out
}

/// A need for showing: "SMM UI 0.1.0+".
pub fn label(dep: &Dependency, mods: &[Mod]) -> String {
    let n = name(mods, &dep.id);
    if dep.version.is_empty() {
        n
    } else {
        format!("{n} {}+", dep.version)
    }
}

/// One problem in a sentence.
pub fn describe(p: &Problem, mods: &[Mod]) -> String {
    let by = name(mods, &p.by);
    let what = label(&p.dep, mods);
    match &p.need {
        Need::Missing => format!("{by} needs {what}, which isn't installed"),
        Need::TooOld(have) => format!("{by} needs {what} (you have {have})"),
        Need::Off => format!("{by} needs {what}, which is switched off"),
    }
}

/// For a build: an error naming every need that isn't met.
pub fn check(profile: &Profile, mods: &[Mod]) -> Result<()> {
    let problems = problems(profile, mods);
    if problems.is_empty() {
        return Ok(());
    }
    let lines: Vec<String> = problems.iter().map(|p| describe(p, mods)).collect();
    bail!(
        "{}. Install or update it (ADD FROM URL), or switch off the mod that needs it.",
        lines.join("; ")
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mods::Manifest;
    use std::path::PathBuf;

    fn m(id: &str, version: &str, deps: &[(&str, &str, &str)]) -> Mod {
        Mod {
            manifest: Manifest {
                id: id.into(),
                name: id.to_uppercase(),
                version: version.into(),
                author: String::new(),
                description: String::new(),
                game_build: None,
                image_slots: vec![],
                settings: vec![],
                depends: deps.iter().map(|(i, v, u)| Dependency { id: (*i).into(), version: (*v).into(), url: (*u).into() }).collect(),
            },
            dir: PathBuf::new(),
            native: vec![],
        }
    }

    fn profile(mods: &[&str]) -> Profile {
        let mut p = Profile::new("T").unwrap();
        for id in mods {
            p.add(id);
        }
        p
    }

    #[test]
    fn finds_what_is_missing_old_or_off() {
        let mods = [m("engines", "1.0", &[("ui", "0.2.0", "https://x/ui/smm.json"), ("keys", "", "")]), m("ui", "0.1.0", &[])];
        let p = profile(&["engines"]);
        let got = problems(&p, &mods);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].need, Need::TooOld("0.1.0".into()));
        assert_eq!(got[1].need, Need::Missing);
        assert!(check(&p, &mods).unwrap_err().to_string().contains("ENGINES needs UI 0.2.0+ (you have 0.1.0)"));
        assert_eq!(profile_fetch(&p, &mods), vec![Fetch { id: "ui".into(), url: "https://x/ui/smm.json".into(), update: true }]);

        let mods = [m("engines", "1.0", &[("ui", "0.1.0", "")]), m("ui", "0.1.0", &[])];
        assert_eq!(problems(&p, &mods)[0].need, Need::Off);
        assert!(profile_fetch(&p, &mods).is_empty());
    }

    #[test]
    fn switches_on_needs_before_the_mod_that_needs_them() {
        let mods = [m("a", "1", &[]), m("engines", "1", &[("ui", "", "")]), m("ui", "1", &[("base", "", "")]), m("base", "1", &[])];
        let mut p = profile(&["a", "engines"]);
        assert_eq!(switch_on_needed(&mut p, &mods), ["ui", "base"]);
        assert_eq!(p.mods, ["a", "base", "ui", "engines"]);
        assert!(problems(&p, &mods).is_empty());

        // a needed mod that is in the profile but off just goes on
        let mut p = profile(&["ui", "engines", "base"]);
        p.set_enabled("ui", false);
        assert_eq!(switch_on_needed(&mut p, &mods), ["ui"]);
        assert_eq!(p.mods, ["ui", "engines", "base"]);
    }

    #[test]
    fn knows_who_needs_a_mod() {
        let mods = [m("engines", "1", &[("ui", "", "")]), m("ctl", "1", &[("keys", "", "")]), m("keys", "1", &[("ui", "", "")]), m("ui", "1", &[])];
        let p = profile(&["ui", "keys", "ctl", "engines"]);
        assert_eq!(needed_by(&p, &mods, "ui"), ["keys", "engines", "ctl"]);
        assert!(needed_by(&p, &mods, "engines").is_empty());
    }

    #[test]
    fn reads_and_skips_the_field() {
        let j = r#"{"id":"x","name":"X","depends":[{"id":"ui","url":"https://a/smm.json"}]}"#;
        let man: Manifest = serde_json::from_str(j).unwrap();
        assert_eq!(man.depends, [Dependency { id: "ui".into(), version: String::new(), url: "https://a/smm.json".into() }]);
        let man: Manifest = serde_json::from_str(r#"{"id":"x","name":"X"}"#).unwrap();
        assert!(man.depends.is_empty());
        assert!(!serde_json::to_string(&man).unwrap().contains("depends"));
    }
}
