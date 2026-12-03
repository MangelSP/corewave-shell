//! Skills (`/skills`): prompt templates the user keeps in
//! `<config dir>/skills/`.
//!
//! A skill is a Markdown file, either `<name>/SKILL.md` or `<name>.md`, with
//! an optional `description:` in its frontmatter. `/skills run <name> [args]`
//! sends its text to the orchestrator as a goal. A `{{args}}` marker in the
//! text is replaced by whatever follows the name; without one the arguments
//! are appended.

use std::path::{Path, PathBuf};

use crate::config::{Config, paths};
use crate::extension::{self, Document, Loaded};

const MAIN_FILE: &str = "SKILL.md";
const ARGS_MARKER: &str = "{{args}}";

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub body: String,
}

impl Skill {
    fn from_document(document: Document) -> Result<Self, String> {
        if document.body.is_empty() {
            return Err("the skill has no text".to_owned());
        }
        let description = document
            .fields
            .get("description")
            .filter(|text| !text.is_empty())
            .cloned()
            .unwrap_or_else(|| extension::first_line(&document.body));
        Ok(Self {
            name: document.name,
            description,
            body: document.body,
        })
    }

    /// The goal to give the orchestrator.
    pub fn prompt(&self, args: &str) -> String {
        let args = args.trim();
        let text = if self.body.contains(ARGS_MARKER) {
            self.body.replace(ARGS_MARKER, args)
        } else if args.is_empty() {
            self.body.clone()
        } else {
            format!("{}\n\nArguments: {args}", self.body)
        };
        format!("Run the user's skill `{}`:\n\n{text}", self.name)
    }
}

/// Where skills are read from: `skills.dir`, else `<config dir>/skills`.
pub fn dir(config: &Config) -> Option<PathBuf> {
    config
        .skills
        .dir
        .clone()
        .or_else(|| paths::config_dir().map(|dir| dir.join("skills")))
}

pub fn load(dir: &Path) -> Loaded<Skill> {
    let documents = extension::scan(dir, MAIN_FILE);
    let mut loaded = Loaded {
        items: Vec::new(),
        problems: documents.problems,
    };
    for document in documents.items {
        let name = document.name.clone();
        match Skill::from_document(document) {
            Ok(skill) => loaded.items.push(skill),
            Err(problem) => loaded.problems.push(format!("{name}: {problem}")),
        }
    }
    loaded
}

/// The skill called `name`, or an error that says what is installed.
pub fn find<'a>(loaded: &'a Loaded<Skill>, name: &str) -> Result<&'a Skill, String> {
    loaded
        .items
        .iter()
        .find(|skill| skill.name == name)
        .ok_or_else(|| {
            if loaded.items.is_empty() {
                format!("there is no skill called `{name}` (none are installed; see /skills)")
            } else {
                let names: Vec<_> = loaded.items.iter().map(|s| s.name.as_str()).collect();
                format!(
                    "there is no skill called `{name}` (installed: {})",
                    names.join(", ")
                )
            }
        })
}

/// The text of `/skills`.
pub fn describe(dir: Option<&Path>, loaded: &Loaded<Skill>) -> String {
    let mut lines = Vec::new();
    if loaded.items.is_empty() {
        lines.push("No skills installed.".to_owned());
    } else {
        lines.push(format!("{:<20} DESCRIPTION", "SKILL"));
        for skill in &loaded.items {
            lines.push(format!("{:<20} {}", skill.name, skill.description));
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
            "Skills live in {}: one `<name>/SKILL.md` or `<name>.md` each.",
            dir.display()
        ),
        None => "No skills directory could be determined (set skills.dir).".to_owned(),
    });
    lines.push("Run one with /skills run <name> [arguments].".to_owned());
    lines.join("\n")
}

#[cfg(test)]
mod tests;
