//! Mod settings (#18): a mod declares its settings in `mod.json`, the user
//! sets them per profile in SMM, and SMM writes the values into the
//! profile's game copy, where the mod's scripts read them:
//!
//! ```json
//! "settings": [
//!   { "key": "cheats", "type": "toggle", "default": false, "label": "Cheat commands",
//!     "description": "/heal, /time, ... for the host" },
//!   { "key": "radius", "type": "number", "default": 50, "min": 10, "max": 200, "step": 5 },
//!   { "key": "mode", "type": "choice", "default": "group",
//!     "options": [ { "value": "group", "label": "Group" }, "on", "off" ],
//!     "advanced": true, "section": "Commands" },
//!   { "key": "greeting", "type": "text", "default": "Hi" }
//! ]
//! ```
//!
//! `advanced` settings sit in a collapsed "Advanced settings" part of the
//! page; `section` puts a heading above a run of settings.
//!
//! The values (every setting: stored value or default) go to
//! `Survival\SmmSettings\<id>.json` (`{ "cheats": false, ... }`), read with
//! `sm.json.open( "$SURVIVAL_DATA/SmmSettings/<id>.json" )`. The download
//! without SMM ships the same file with the defaults (`smm bake`).

use anyhow::{bail, Result};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Toggle,
    Choice,
    Number,
    Text,
}

/// A choice: `"on"` or `{ "value": "on", "label": "On" }`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Choice {
    Plain(String),
    Labelled { value: String, label: String },
}

impl Choice {
    pub fn value(&self) -> &str {
        match self {
            Choice::Plain(v) | Choice::Labelled { value: v, .. } => v,
        }
    }

    pub fn label(&self) -> &str {
        match self {
            Choice::Plain(v) => v,
            Choice::Labelled { label, .. } => label,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    #[serde(rename = "type")]
    pub kind: Kind,
    pub default: Value,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub label: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub min: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<Choice>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub advanced: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

impl Setting {
    /// The label, or the key when there's none.
    pub fn title(&self) -> &str {
        if self.label.is_empty() {
            &self.key
        } else {
            &self.label
        }
    }

    /// `value` as this setting stores it, or `None` if it doesn't fit
    /// (wrong type, not one of the options). Numbers are clamped and
    /// snapped to `step`.
    pub fn accept(&self, value: &Value) -> Option<Value> {
        match self.kind {
            Kind::Toggle => value.as_bool().map(Value::Bool),
            Kind::Text => value.as_str().map(|s| Value::String(s.to_owned())),
            Kind::Choice => value
                .as_str()
                .filter(|v| self.options.iter().any(|o| o.value() == *v))
                .map(|v| Value::String(v.to_owned())),
            Kind::Number => {
                let mut n = value.as_f64()?;
                if let Some(step) = self.step.filter(|s| *s > 0.0) {
                    let base = self.min.unwrap_or(0.0);
                    n = base + ((n - base) / step).round() * step;
                }
                if let Some(min) = self.min {
                    n = n.max(min);
                }
                if let Some(max) = self.max {
                    n = n.min(max);
                }
                Some(number(n))
            }
        }
    }
}

/// A JSON number, as an integer when it is one (so Lua and people see 50,
/// not 50.0).
pub fn number(n: f64) -> Value {
    if n.fract() == 0.0 && n.abs() < 1e15 {
        Value::from(n as i64)
    } else {
        serde_json::Number::from_f64(n).map_or(Value::Null, Value::Number)
    }
}

/// Checks a mod's settings: unique keys, defaults that fit, options for
/// choices.
pub fn validate(id: &str, settings: &[Setting]) -> Result<()> {
    let mut keys = std::collections::BTreeSet::new();
    for s in settings {
        if s.key.is_empty() || !s.key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.') {
            bail!("Mod {id}: setting key {:?} must be letters, digits, _ - .", s.key);
        }
        if !keys.insert(s.key.as_str()) {
            bail!("Mod {id}: two settings use the key {:?}", s.key);
        }
        if s.kind == Kind::Choice && s.options.is_empty() {
            bail!("Mod {id}: setting {:?} is a choice without options", s.key);
        }
        if s.accept(&s.default).as_ref() != Some(&s.default) {
            bail!("Mod {id}: the default of setting {:?} doesn't fit its type, options or range", s.key);
        }
    }
    Ok(())
}

/// Every setting's value: the stored one if it still fits, else the
/// default. Stored values of settings the mod no longer has are dropped.
pub fn resolve(settings: &[Setting], stored: Option<&Map<String, Value>>) -> Map<String, Value> {
    settings
        .iter()
        .map(|s| {
            let v = stored.and_then(|m| m.get(&s.key)).and_then(|v| s.accept(v)).unwrap_or_else(|| s.default.clone());
            (s.key.clone(), v)
        })
        .collect()
}

/// Where the values go, relative to the game folder.
pub fn file(id: &str) -> PathBuf {
    PathBuf::from(format!(r"Survival\SmmSettings\{id}.json"))
}

/// The file's contents.
pub fn render(values: &Map<String, Value>) -> String {
    let mut s = serde_json::to_string_pretty(values).unwrap_or_else(|_| "{}".into());
    s.push('\n');
    s
}

/// Parses `key=value` from the command line for `setting`: `true`/`false`,
/// numbers, choices and text as written.
pub fn parse_cli(setting: &Setting, text: &str) -> Option<Value> {
    let v = match setting.kind {
        Kind::Toggle => match text.to_ascii_lowercase().as_str() {
            "true" | "on" | "yes" | "1" => Value::Bool(true),
            "false" | "off" | "no" | "0" => Value::Bool(false),
            _ => return None,
        },
        Kind::Number => number(text.parse().ok()?),
        Kind::Choice | Kind::Text => Value::String(text.to_owned()),
    };
    setting.accept(&v)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn specs() -> Vec<Setting> {
        serde_json::from_value(json!([
            { "key": "cheats", "type": "toggle", "default": false, "label": "Cheat commands" },
            { "key": "radius", "type": "number", "default": 50, "min": 10, "max": 200, "step": 5 },
            { "key": "tp", "type": "choice", "default": "group",
              "options": [ { "value": "group", "label": "Group" }, "on", "off" ], "advanced": true, "section": "Commands" },
            { "key": "hello", "type": "text", "default": "Hi" }
        ]))
        .unwrap()
    }

    #[test]
    fn parses_and_validates() {
        let s = specs();
        validate("m", &s).unwrap();
        assert!(s[2].advanced && s[2].section.as_deref() == Some("Commands"));
        assert_eq!(s[2].options[0].label(), "Group");
        assert_eq!(s[2].options[1].label(), "on");
        assert_eq!(s[1].title(), "radius");
        let bad = |v: Value| validate("m", &serde_json::from_value::<Vec<Setting>>(v).unwrap()).is_err();
        assert!(bad(json!([{ "key": "a", "type": "toggle", "default": 1 }])));
        assert!(bad(json!([{ "key": "a", "type": "number", "default": 500, "max": 200 }])));
        assert!(bad(json!([{ "key": "a", "type": "choice", "default": "x", "options": ["y"] }])));
        assert!(bad(json!([{ "key": "a", "type": "choice", "default": "x" }])));
        assert!(bad(json!([{ "key": "a", "type": "text", "default": "" }, { "key": "a", "type": "text", "default": "" }])));
        assert!(bad(json!([{ "key": "a b", "type": "text", "default": "" }])));
    }

    #[test]
    fn resolves_stored_values_and_falls_back_to_defaults() {
        let s = specs();
        let stored = json!({ "cheats": true, "radius": 73, "tp": "sideways", "gone": 1 });
        let v = resolve(&s, stored.as_object());
        assert_eq!(Value::Object(v.clone()), json!({ "cheats": true, "radius": 75, "tp": "group", "hello": "Hi" }));
        assert_eq!(Value::Object(resolve(&s, None)), json!({ "cheats": false, "radius": 50, "tp": "group", "hello": "Hi" }));
        assert!(render(&v).ends_with("}\n"));
    }

    #[test]
    fn numbers_clamp_and_snap() {
        let s = &specs()[1];
        assert_eq!(s.accept(&json!(1000)), Some(json!(200)));
        assert_eq!(s.accept(&json!(3)), Some(json!(10)));
        assert_eq!(s.accept(&json!(12.4)), Some(json!(10)));
        assert_eq!(s.accept(&json!("12")), None);
        assert_eq!(number(0.25), json!(0.25));
    }

    #[test]
    fn command_line_values() {
        let s = specs();
        assert_eq!(parse_cli(&s[0], "on"), Some(json!(true)));
        assert_eq!(parse_cli(&s[0], "maybe"), None);
        assert_eq!(parse_cli(&s[1], "100"), Some(json!(100)));
        assert_eq!(parse_cli(&s[2], "off"), Some(json!("off")));
        assert_eq!(parse_cli(&s[2], "nope"), None);
        assert_eq!(parse_cli(&s[3], "Hello there"), Some(json!("Hello there")));
    }
}
