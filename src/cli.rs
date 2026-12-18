//! Command-line interface (until the window can do it all):
//!
//! ```text
//! smm status                       game folder, build, data folder, Steam
//! smm mods                         installed mods
//! smm import <zip or folder>       install a mod into the library
//! smm add-url <url>                install a mod from a link: a feed
//!                                  (smm.json, keeps it updatable) or a zip
//! smm update [<mod>]               update mods installed from a feed
//! smm profiles                     profiles and their mods
//! smm new <profile>                create an empty profile
//! smm enable <profile> <mod>...    add mods / switch them on (and what they
//!                                  need: installed from its feed if missing)
//! smm disable <profile> <mod>...   switch mods off (they stay in the profile)
//! smm build <profile>              build or update the profile's instance
//! smm launch <profile>             build it and start Scrap Mechanic from it
//! smm watch <profile> <pid>         make mods' images while that game runs
//!                                  (started by launch)
//! ```

use crate::dirs::Dirs;
use crate::profile::Profile;
use crate::{game, instance, mods};
use anyhow::{bail, Result};

const USAGE: &str = "Usage:
  smm status
  smm mods
  smm import <zip or folder>
  smm add-url <url>
  smm update [<mod>]
  smm profiles
  smm new <profile>
  smm enable <profile> <mod>...
  smm disable <profile> <mod>...
  smm build <profile>
  smm launch <profile>
  smm settings <profile> <mod> [key=value... | reset]
  smm bake <mod folder>   (patches applied to the game's files, into <mod folder>\\standalone)";

pub fn run(args: &[String]) -> Result<()> {
    let dirs = Dirs::from_env()?;
    let arg = |i: usize| args.get(i).map(String::as_str);
    match (arg(0), arg(1)) {
        (Some("status"), None) => status(&dirs),
        (Some("import"), Some(path)) if args.len() == 2 => {
            let got = crate::library::import(&dirs, std::path::Path::new(path), true)?;
            println!("{} {} ({})", if got.replaced { "Updated" } else { "Installed" }, got.name, got.id);
            Ok(())
        }
        (Some("add-url"), Some(url)) if args.len() == 2 => {
            let d = crate::remote::download(url)?;
            let got = crate::remote::install(&dirs, &d, true)?;
            let from = if d.feed.is_some() { " (updates from its feed)" } else { "" };
            println!("{} {} ({}){from}", if got.replaced { "Updated" } else { "Installed" }, got.name, got.id);
            Ok(())
        }
        (Some("update"), only) if args.len() <= 2 => {
            let mut any = false;
            for m in mods::list(&dirs.mods())? {
                if only.is_some_and(|id| id != m.id()) {
                    continue;
                }
                let Some(url) = crate::remote::feed_of(&m) else { continue };
                any = true;
                match crate::remote::check(&m) {
                    Ok(Some(f)) => {
                        let got = crate::remote::install(&dirs, &crate::remote::download(&url)?, true)?;
                        println!("{}: updated {} -> {}", got.id, m.manifest.version, f.version);
                    }
                    Ok(None) => println!("{}: up to date ({})", m.id(), m.manifest.version),
                    Err(e) => println!("{}: couldn't check: {e:#}", m.id()),
                }
            }
            if !any {
                println!("No mods installed from a feed{}", only.map(|id| format!(" with the id {id:?}")).unwrap_or_default());
            }
            Ok(())
        }
        (Some("mods"), None) => {
            let mods = mods::list(&dirs.mods())?;
            if mods.is_empty() {
                println!("No mods in {}", dirs.mods().display());
            }
            let game = game::find().ok();
            let all = mods.clone();
            for m in mods {
                let files = m.files()?.len();
                println!("{:<24} {} {} ({files} files)", m.id(), m.manifest.name, m.manifest.version);
                if !m.manifest.depends.is_empty() {
                    let needs: Vec<String> = m.manifest.depends.iter().map(|d| crate::depends::label(d, &all)).collect();
                    println!("{:<24} needs {}", "", needs.join(", "));
                }
                if let Some(game) = &game {
                    print_update_changes(game, &m);
                }
            }
            Ok(())
        }
        (Some("profiles"), None) => {
            let names = crate::profile::list(&dirs.profiles())?;
            if names.is_empty() {
                println!("No profiles yet: smm new <profile>");
            }
            for name in names {
                let p = Profile::load(&dirs.profiles(), &name)?;
                println!("{name}: {}", summary(&p));
            }
            Ok(())
        }
        (Some("new"), Some(name)) if args.len() == 2 => {
            if crate::profile::list(&dirs.profiles())?.iter().any(|n| n == name) {
                bail!("Profile {name:?} already exists");
            }
            Profile::new(name)?.save(&dirs.profiles())?;
            println!("Created profile {name:?}");
            Ok(())
        }
        (Some(cmd @ ("enable" | "disable")), Some(name)) if args.len() > 2 => {
            let mut p = Profile::load(&dirs.profiles(), name)?;
            let installed = mods::list(&dirs.mods())?;
            for id in &args[2..] {
                if cmd == "enable" {
                    if !installed.iter().any(|m| m.id() == id) {
                        bail!("No mod with the id {id:?} (see smm mods)");
                    }
                    if !p.enable(id) {
                        println!("{id} was already enabled");
                    }
                } else if !p.disable(id) {
                    println!("{id} wasn't enabled");
                }
            }
            if cmd == "enable" {
                meet_needs(&dirs, &mut p)?;
            }
            p.save(&dirs.profiles())?;
            println!("{name}: {}", summary(&p));
            Ok(())
        }
        (Some(cmd @ ("build" | "launch")), Some(name)) if args.len() == 2 => {
            let game = game::find()?;
            let mut p = Profile::load(&dirs.profiles(), name)?;
            let mods = meet_needs(&dirs, &mut p)?;
            p.save(&dirs.profiles())?;
            if game::process_running("ScrapMechanic.exe") {
                bail!("Scrap Mechanic is running. Close it first.");
            }
            if cmd == "launch" && !game::process_running("steam.exe") {
                bail!("Start Steam first: the game needs it.");
            }
            if !instance::missing_cache_files(&game, &dirs)?.is_empty() {
                println!("Copying the game's Cache folder (only needed once per game update)...");
            }
            let report = instance::build(&game, &dirs, &p, &mods)?;
            if report.full {
                println!("Built {} ({} game files linked)", dirs.instance(name).display(), report.linked);
            }
            if report.cache_copied > 0 {
                println!("Copied {} cache files", report.cache_copied);
            }
            if report.copied > 0 {
                println!("{} game files copied instead of linked (they were once changed through a link)", report.copied);
            }
            println!("{} files from mods", report.overrides);
            if report.patched > 0 {
                println!("{} files patched", report.patched);
            }
            if report.bundle_reset && report.overrides + report.patched > 0 {
                println!("Mod files changed: the next start re-reads scripts and text (takes a bit longer once)");
            }
            for (rel, ids) in &report.conflicts {
                println!("Conflict: {} is changed by {} ({} wins)", rel.display(), ids.join(", "), ids.last().unwrap());
            }
            for m in mods.iter().filter(|m| p.is_enabled(m.id())) {
                print_update_changes(&game, m);
            }
            if cmd == "launch" {
                let slots = crate::images::slot_specs(mods.iter().filter(|m| p.is_enabled(m.id())));
                crate::launch::start(&dirs, &game, name, &slots)?;
                println!("Started Scrap Mechanic with profile {name:?}");
            }
            Ok(())
        }
        (Some("settings"), Some(name)) if args.len() >= 3 => {
            let mut p = Profile::load(&dirs.profiles(), name)?;
            let id = &args[2];
            let m = mods::list(&dirs.mods())?.into_iter().find(|m| m.id() == id).ok_or_else(|| anyhow::anyhow!("No mod with the id {id:?}"))?;
            let specs = &m.manifest.settings;
            if specs.is_empty() {
                bail!("{id} has no settings");
            }
            for arg in &args[3..] {
                if arg == "reset" {
                    p.reset_settings(id);
                    continue;
                }
                let (key, text) = arg.split_once('=').ok_or_else(|| anyhow::anyhow!("Use key=value (or reset), not {arg:?}"))?;
                let s = specs.iter().find(|s| s.key == key).ok_or_else(|| anyhow::anyhow!("{id} has no setting {key:?}"))?;
                let v = crate::settings::parse_cli(s, text).ok_or_else(|| anyhow::anyhow!("{text:?} doesn't fit {key} ({:?})", s.kind))?;
                p.set_setting(id, key, v, &s.default);
            }
            if args.len() > 3 {
                p.save(&dirs.profiles())?;
            }
            let values = crate::settings::resolve(specs, p.settings.get(id.as_str()));
            for s in specs {
                let changed = p.settings.get(id.as_str()).is_some_and(|m| m.contains_key(&s.key));
                println!("{} = {}{}", s.key, values[&s.key], if changed { "" } else { "  (default)" });
            }
            Ok(())
        }
        (Some("bake"), Some(dir)) if args.len() == 2 => {
            let game = game::find()?;
            let m = mods::Mod::load(std::path::Path::new(dir))?;
            let files = instance::bake(&game, &m)?;
            for rel in &files {
                println!("standalone\\{}", rel.display());
            }
            println!("Baked {} patched files of {} for game build {}", files.len(), m.id(), game.build_id);
            Ok(())
        }
        (Some("watch"), Some(name)) if args.len() == 3 => {
            let pid: u32 = args[2].parse().map_err(|_| anyhow::anyhow!("{USAGE}"))?;
            // the game started just before this (launch::start)
            let since = std::time::SystemTime::now() - std::time::Duration::from_secs(5);
            crate::images::watch_game(&dirs.instance(name), pid);
            check_install(&dirs, name, since);
            Ok(())
        }
        _ => bail!("{USAGE}"),
    }
}

fn status(dirs: &Dirs) -> Result<()> {
    match game::find() {
        Ok(g) => println!("Game:     {} (build {})", g.dir.display(), g.build_id),
        Err(e) => println!("Game:     not found: {e:#}"),
    }
    println!("Data:     {}", dirs.root.display());
    println!("Steam:    {}", if game::process_running("steam.exe") { "running" } else { "not running" });
    println!("Game running: {}", if game::process_running("ScrapMechanic.exe") { "yes" } else { "no" });
    if let Some(r) = crate::guard::report(dirs) {
        println!("Warning: while {} ran, {} files in the real game install changed:", r.profile, r.files.len());
        for f in &r.files {
            println!("  {}", f.display());
        }
        println!("{}", crate::guard::REPAIR);
    }
    Ok(())
}

/// After a session: did anything change the real install (`guard`)? Logged
/// to the instance's `Logs\smm-guard.log`.
fn check_install(dirs: &Dirs, profile: &str, since: std::time::SystemTime) {
    let line = match game::find() {
        Ok(g) => match crate::guard::after_session(dirs, &g.dir, profile, since) {
            Ok(files) if files.is_empty() => "the game closed; the real install is unchanged".to_owned(),
            Ok(files) => {
                let list: Vec<String> = files.iter().map(|f| f.display().to_string()).collect();
                format!("the game closed; {} files in the real install changed: {}", files.len(), list.join(", "))
            }
            Err(e) => format!("couldn't check the real install: {e:#}"),
        },
        Err(e) => format!("couldn't find the game to check its install: {e:#}"),
    };
    use std::io::Write;
    let dir = dirs.instance(profile).join("Logs");
    if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(dir.join("smm-guard.log")) {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        let _ = writeln!(f, "[{secs}] {line}");
    }
}

/// Game files `m` replaces that a game update changed (see `baseline`).
fn print_update_changes(game: &game::Game, m: &mods::Mod) {
    match crate::baseline::changed_files(game, m) {
        Ok(files) => {
            for rel in files {
                println!("Game update: {} changed {}; the mod still replaces it with its older copy", m.id(), rel.display());
            }
        }
        Err(e) => println!("{}: couldn't check its files against the game: {e:#}", m.id()),
    }
}

/// "a, b (off), c" or "no mods".
/// What the profile's switched-on mods need: downloads what's missing or
/// too old from its feed and switches it on. Returns the mods after that.
fn meet_needs(dirs: &Dirs, p: &mut Profile) -> Result<Vec<mods::Mod>> {
    let mut mods = mods::list(&dirs.mods())?;
    let mut tried = std::collections::BTreeSet::new();
    loop {
        // switched on first: their own needs show up in the next round
        let on = crate::depends::switch_on_needed(p, &mods);
        for id in &on {
            println!("Switched on {} (another mod needs it)", crate::depends::name(&mods, id));
        }
        let fetch: Vec<_> = crate::depends::profile_fetch(p, &mods).into_iter().filter(|f| tried.insert(f.id.clone())).collect();
        if on.is_empty() && fetch.is_empty() {
            return Ok(mods);
        }
        for f in fetch {
            let got = crate::remote::install(dirs, &crate::remote::download(&f.url)?, true)?;
            println!("{} {} (another mod needs it)", if f.update { "Updated" } else { "Installed" }, got.name);
        }
        mods = mods::list(&dirs.mods())?;
    }
}

fn summary(p: &Profile) -> String {
    if p.mods.is_empty() {
        return "no mods".into();
    }
    let names: Vec<String> =
        p.mods.iter().map(|m| if p.is_enabled(m) { m.clone() } else { format!("{m} (off)") }).collect();
    names.join(", ")
}
