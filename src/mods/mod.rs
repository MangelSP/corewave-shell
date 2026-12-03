//! Mods (`/mods`): standing instructions the user keeps in
//! `<config dir>/mods/`.
//!
//! A mod is a Markdown file, either `<name>/MOD.md` or `<name>.md`. Its text
//! is added to the prompts of the orchestrator and of the subagents while the
//! mod is enabled (`/mods toggle <name>`; all are off until switched on).
//! An optional `roles:` line (for example `roles: coder, qa_tester`) limits
//! which subagents see it; the orchestrator always does.
//!
//! A mod is only text. It cannot run anything itself, but the models read it
//! and some subagents edit files, so read a mod before enabling it.

use std::path::{Path, PathBuf};

use crate::config::{Config, Role, paths};
use crate::extension::{self, Document, Loaded};

const MAIN_FILE: &str = "MOD.md";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Mod {
    pub name: String,
    pub description: String,
    pub instructions: String,
    /// Empty means every role.
    pub roles: Vec<Role>,
}

impl Mod {
    fn from_document(document: Document) -> Result<Self, String> {
        if document.body.is_empty() {
            return Err("the mod has no text".to_owned());
        }
        let roles = match document.fields.get("roles") {
            Some(list) => parse_roles(list)?,
            None => Vec::new(),
        };
        let description = document
            .fields
            .get("description")
            .filter(|text| !text.is_empty())
            .cloned()
            .unwrap_or_else(|| extension::first_line(&document.body));
        Ok(Self {
            name: document.name,
            description,
            instructions: document.body,
            roles,
        })
    }

    pub fn applies_to(&self, role: Role) -> bool {
        self.roles.is_empty() || self.roles.contains(&role)
    }
}

fn parse_roles(list: &str) -> Result<Vec<Role>, String> {
    let mut roles = Vec::new();
    for word in list.split([',', ' ']).filter(|word| !word.is_empty()) {
        let role: Role = word
            .parse()
            .map_err(|error: crate::config::ParseIdError| format!("in `roles:`: {error}"))?;
        if !roles.contains(&role) {
            roles.push(role);
        }
    }
    Ok(roles)
}

/// Where mods are read from: `mods.dir`, else `<config dir>/mods`.
pub fn dir(config: &Config) -> Option<PathBuf> {
    config
        .mods
        .dir
        .clone()
        .or_else(|| paths::config_dir().map(|dir| dir.join("mods")))
}

pub fn load(dir: &Path) -> Loaded<Mod> {
    let documents = extension::scan(dir, MAIN_FILE);
    let mut loaded = Loaded {
        items: Vec::new(),
        problems: documents.problems,
    };
    for document in documents.items {
        let name = document.name.clone();
        match Mod::from_document(document) {
            Ok(item) => loaded.items.push(item),
            Err(problem) => loaded.problems.push(format!("{name}: {problem}")),
        }
    }
    loaded
}

/// Whether the config has `name` switched on.
pub fn is_enabled(config: &Config, name: &str) -> bool {
    config.mods.enabled.get(name).copied().unwrap_or(false)
}

/// The mods that are switched on, plus a warning for each one that is on but
/// could not be loaded (a standing instruction must not vanish silently).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Active {
    pub mods: Vec<Mod>,
    pub warnings: Vec<String>,
}

pub fn active(config: &Config) -> Active {
    let wanted: Vec<&String> = config
        .mods
        .enabled
        .iter()
        .filter(|(_, on)| **on)
        .map(|(name, _)| name)
        .collect();
    if wanted.is_empty() {
        return Active::default();
    }
    let Some(dir) = dir(config) else {
        return Active {
            mods: Vec::new(),
            warnings: vec!["mods are enabled but no mods directory could be found".to_owned()],
        };
    };

    let loaded = load(&dir);
    let mut active = Active::default();
    for name in wanted {
        match loaded.items.iter().find(|item| &item.name == name) {
            Some(item) => active.mods.push(item.clone()),
            None => {
                let why = loaded
                    .problems
                    .iter()
                    .find(|problem| problem.starts_with(&format!("{name}:")))
                    .map_or("it is not installed".to_owned(), |problem| {
                        problem[name.len() + 1..].trim().to_owned()
                    });
                active.warnings.push(format!(
                    "mod `{name}` is enabled but was not applied: {why}"
                ));
            }
        }
    }
    active
}

/// The mod called `name`, or an error that says what is installed.
pub fn find<'a>(loaded: &'a Loaded<Mod>, name: &str) -> Result<&'a Mod, String> {
    loaded
        .items
        .iter()
        .find(|item| item.name == name)
        .ok_or_else(|| {
            if loaded.items.is_empty() {
                format!("there is no mod called `{name}` (none are installed; see /mods)")
            } else {
                let names: Vec<_> = loaded.items.iter().map(|m| m.name.as_str()).collect();
                format!(
                    "there is no mod called `{name}` (installed: {})",
                    names.join(", ")
                )
            }
        })
}

/// The text of `/mods`.
pub fn describe(dir: Option<&Path>, loaded: &Loaded<Mod>, config: &Config) -> String {
    let mut lines = Vec::new();
    if loaded.items.is_empty() {
        lines.push("No mods installed.".to_owned());
    } else {
        lines.push(format!(
            "{:<20} {:<4} {:<16} DESCRIPTION",
            "MOD", "", "ROLES"
        ));
        for item in &loaded.items {
            let roles = if item.roles.is_empty() {
                "all".to_owned()
            } else {
                item.roles
                    .iter()
                    .map(|role| role.as_str())
                    .collect::<Vec<_>>()
                    .join(",")
            };
            lines.push(format!(
                "{:<20} {:<4} {:<16} {}",
                item.name,
                if is_enabled(config, &item.name) {
                    "on"
                } else {
                    "off"
                },
                roles,
                item.description
            ));
        }
    }

    // Switched on in the config but gone from the directory.
    for name in config
        .mods
        .enabled
        .iter()
        .filter(|(_, on)| **on)
        .map(|(n, _)| n)
    {
        if !loaded.items.iter().any(|item| &item.name == name) {
            lines.push(format!(
                "`{name}` is on in the config but is not installed or is broken."
            ));
        }
    }
    if !loaded.problems.is_empty() {
        lines.push("Skipped:".to_owned());
        lines.extend(
            loaded
                .problems
                .iter()
                .map(|problem| format!("  - {problem}")),
        );
    }
    lines.push(match dir {
        Some(dir) => format!(
            "Mods live in {}: one `<name>/MOD.md` or `<name>.md` each.",
            dir.display()
        ),
        None => "No mods directory could be determined (set mods.dir).".to_owned(),
    });
    lines.push("Switch one with /mods toggle <name>. Mods are instructions the models follow: read one before enabling it.".to_owned());
    lines.join("\n")
}

#[cfg(test)]
mod tests;
