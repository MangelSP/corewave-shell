//! Searchable, grouped command palette (`Ctrl+P` or `/palette`).

use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

use crate::config::{BUILTIN_THEMES, Config};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PaletteItem {
    pub group: &'static str,
    pub label: String,
    pub command: String,
    pub shortcut: Option<&'static str>,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PaletteAction {
    Continue,
    Close,
    Run(String),
}

pub struct CommandPalette {
    query: String,
    items: Vec<PaletteItem>,
    filtered: Vec<usize>,
    selected: usize,
}

impl CommandPalette {
    pub fn new(config: &Config) -> Self {
        let mut items = Vec::new();
        let entry = |group: &'static str,
                     label: &str,
                     command: &str,
                     shortcut: Option<&'static str>,
                     description: &str| PaletteItem {
            group,
            label: label.to_owned(),
            command: command.to_owned(),
            shortcut,
            description: description.to_owned(),
        };

        // Models & Profiles
        items.push(entry(
            "Models & Profiles",
            "Pick orchestrator or role model",
            "/model",
            None,
            "Open the interactive model picker",
        ));
        items.push(entry(
            "Models & Profiles",
            "List model assignments",
            "/model list",
            None,
            "Show who serves the orchestrator and every role",
        ));
        items.push(entry(
            "Models & Profiles",
            "List model profiles",
            "/profile",
            None,
            "Show saved [profiles.*] snapshots",
        ));
        for (name, profile) in &config.profiles {
            let desc = profile
                .description
                .as_deref()
                .unwrap_or("Apply saved orchestrator and role assignments");
            items.push(PaletteItem {
                group: "Models & Profiles",
                label: format!("Profile: {name}"),
                command: format!("/profile use {name}"),
                shortcut: None,
                description: desc.to_owned(),
            });
        }

        // Appearance
        items.push(entry(
            "Appearance",
            "Show current theme settings",
            "/theme",
            None,
            "Display active theme, surface, card style, and density",
        ));
        for preset in BUILTIN_THEMES {
            items.push(PaletteItem {
                group: "Appearance",
                label: format!("Theme: {preset}"),
                command: format!("/theme {preset}"),
                shortcut: None,
                description: format!("Switch color preset to {preset}"),
            });
        }
        items.push(entry(
            "Appearance",
            "Surface: transparent",
            "/theme surface transparent",
            None,
            "Use terminal default background",
        ));
        items.push(entry(
            "Appearance",
            "Surface: tinted",
            "/theme surface tinted",
            None,
            "Fill background with the theme surface color",
        ));
        items.push(entry(
            "Appearance",
            "Style: rounded",
            "/theme style rounded",
            None,
            "Rounded borders on input and panels",
        ));
        items.push(entry(
            "Appearance",
            "Style: float",
            "/theme style float",
            None,
            "Borderless input with thick left accent bar",
        ));
        items.push(entry(
            "Appearance",
            "Style: plain",
            "/theme style plain",
            None,
            "Classic square box borders",
        ));
        items.push(entry(
            "Appearance",
            "Density: comfortable",
            "/theme density comfortable",
            None,
            "Blank line between user and assistant turns",
        ));
        items.push(entry(
            "Appearance",
            "Density: compact",
            "/theme density compact",
            None,
            "Tighter transcript spacing without blank separators",
        ));
        items.push(entry(
            "Appearance",
            "Rail: on",
            "/theme rail on",
            None,
            "Show live activity rail when terminal is wide",
        ));
        items.push(entry(
            "Appearance",
            "Rail: off",
            "/theme rail off",
            None,
            "Hide live activity rail",
        ));

        // Session & Modes
        for mode in ["auto", "chat", "research", "plan", "execute"] {
            items.push(PaletteItem {
                group: "Session & Modes",
                label: format!("Mode: {mode}"),
                command: format!("/mode {mode}"),
                shortcut: None,
                description: format!("Switch interaction mode to {mode}"),
            });
        }
        for perm in ["ask", "auto", "plan", "skip"] {
            items.push(PaletteItem {
                group: "Session & Modes",
                label: format!("Permissions: {perm}"),
                command: format!("/permissions {perm}"),
                shortcut: None,
                description: format!("Switch permission profile to {perm}"),
            });
        }
        items.push(entry(
            "Session & Modes",
            "Compact conversation",
            "/compact",
            None,
            "Summarize earlier turns to save context tokens",
        ));
        items.push(entry(
            "Session & Modes",
            "Clear conversation",
            "/clear",
            None,
            "Clear the screen and reset conversation history",
        ));
        items.push(entry(
            "Session & Modes",
            "Inspect context budget",
            "/context",
            None,
            "Show how much conversation is sent with each goal",
        ));
        items.push(entry(
            "Session & Modes",
            "Usage & cost",
            "/cost",
            None,
            "Calls and tokens spent per provider",
        ));

        // Tools & Config
        items.push(entry(
            "Tools & Config",
            "Connect a provider",
            "/login",
            None,
            "Store an API key or point to an env var",
        ));
        items.push(entry(
            "Tools & Config",
            "Edit config.toml",
            "/config edit",
            None,
            "Open the embedded configuration editor",
        ));
        items.push(entry(
            "Tools & Config",
            "Show effective config",
            "/config show",
            None,
            "Print merged configuration with secrets masked",
        ));
        items.push(entry(
            "Tools & Config",
            "Detect local AI tools",
            "/detect",
            None,
            "Scan for installed CLI tools (claude, agy, junie)",
        ));
        items.push(entry(
            "Tools & Config",
            "Detect & enable local AI tools",
            "/detect apply",
            None,
            "Enable discovered CLI tools in config.toml",
        ));
        items.push(entry(
            "Tools & Config",
            "List skills",
            "/skills",
            None,
            "Show available prompt template skills",
        ));
        items.push(entry(
            "Tools & Config",
            "List mods",
            "/mods",
            None,
            "Show standing instruction mods",
        ));
        items.push(entry(
            "Tools & Config",
            "List attachments",
            "/attachments",
            None,
            "Inspect or manage prepared media attachments",
        ));
        items.push(entry(
            "Tools & Config",
            "Media setup diagnostics",
            "/media setup",
            None,
            "Inspect local OCR/video tools",
        ));
        items.push(entry(
            "Tools & Config",
            "List MCP servers",
            "/mcp",
            None,
            "Show configured Model Context Protocol servers",
        ));
        items.push(entry(
            "Tools & Config",
            "Git changes viewer (Alt+G)",
            "/changes",
            Some("Alt+G"),
            "Browse uncommitted Git status and diffs lazily",
        ));
        items.push(entry(
            "Tools & Config",
            "Help",
            "/help",
            None,
            "List all slash commands",
        ));

        let filtered: Vec<usize> = (0..items.len()).collect();
        Self {
            query: String::new(),
            items,
            filtered,
            selected: 0,
        }
    }

    pub fn query(&self) -> &str {
        &self.query
    }

    pub fn selected(&self) -> usize {
        self.selected
    }

    pub fn visible_items(&self) -> Vec<&PaletteItem> {
        self.filtered.iter().map(|&idx| &self.items[idx]).collect()
    }

    pub fn handle_key(&mut self, key: KeyEvent) -> PaletteAction {
        let is_ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        match key.code {
            KeyCode::Esc => PaletteAction::Close,
            KeyCode::Char('c') | KeyCode::Char('p') if is_ctrl => PaletteAction::Close,
            KeyCode::Up | KeyCode::BackTab => {
                self.move_selection(-1);
                PaletteAction::Continue
            }
            KeyCode::Down | KeyCode::Tab => {
                self.move_selection(1);
                PaletteAction::Continue
            }
            KeyCode::Char('k') if is_ctrl => {
                self.move_selection(-1);
                PaletteAction::Continue
            }
            KeyCode::Char('j') if is_ctrl => {
                self.move_selection(1);
                PaletteAction::Continue
            }
            KeyCode::Enter => match self.filtered.get(self.selected) {
                Some(&idx) => PaletteAction::Run(self.items[idx].command.clone()),
                None => PaletteAction::Close,
            },
            KeyCode::Backspace => {
                self.query.pop();
                self.refilter();
                PaletteAction::Continue
            }
            KeyCode::Char(c) if !is_ctrl && !key.modifiers.contains(KeyModifiers::ALT) => {
                self.query.push(c);
                self.refilter();
                PaletteAction::Continue
            }
            _ => PaletteAction::Continue,
        }
    }

    fn move_selection(&mut self, delta: isize) {
        let len = self.filtered.len();
        if len == 0 {
            self.selected = 0;
            return;
        }
        let len_isize = isize::try_from(len).unwrap_or(isize::MAX);
        let current = isize::try_from(self.selected).unwrap_or(0);
        self.selected = usize::try_from((current + delta).rem_euclid(len_isize)).unwrap_or(0);
    }

    fn refilter(&mut self) {
        let q = self.query.trim();
        if q.is_empty() {
            self.filtered = (0..self.items.len()).collect();
            self.selected = 0;
            return;
        }
        let mut scored: Vec<(u32, usize)> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(idx, item)| {
                let best = [
                    score_match(q, &item.label),
                    score_match(q, &item.command),
                    score_match(q, item.group),
                    score_match(q, &item.description),
                ]
                .into_iter()
                .flatten()
                .max()?;
                Some((best, idx))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
        self.filtered = scored.into_iter().map(|(_, idx)| idx).collect();
        self.selected = 0;
    }
}

/// Case-insensitive fuzzy scorer: prefix > substring > subsequence.
pub fn score_match(query: &str, text: &str) -> Option<u32> {
    let q = query.trim().to_ascii_lowercase();
    if q.is_empty() {
        return Some(1);
    }
    let t = text.to_ascii_lowercase();
    if t == q {
        return Some(1_000);
    }
    if t.starts_with(&q) {
        return Some(800);
    }
    if let Some(pos) = t.find(&q) {
        let penalty = u32::try_from(pos).unwrap_or(200).min(200);
        return Some(600 - penalty);
    }

    // Subsequence match
    let mut t_chars = t.chars();
    let mut matched = 0u32;
    let mut gaps = 0u32;
    for qc in q.chars() {
        let mut found = false;
        for tc in t_chars.by_ref() {
            if tc == qc {
                found = true;
                matched += 1;
                break;
            }
            gaps = gaps.saturating_add(1);
        }
        if !found {
            return None;
        }
    }
    Some(
        300u32
            .saturating_add(matched * 5)
            .saturating_sub(gaps.min(250)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::{ModelProfile, ProviderId, RoleAssignment};

    fn key_char(c: char) -> KeyEvent {
        KeyEvent::new(KeyCode::Char(c), KeyModifiers::NONE)
    }

    fn key_code(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    #[test]
    fn score_match_ranks_prefix_above_substring_above_subsequence() {
        let exact = score_match("theme", "theme").unwrap();
        let prefix = score_match("theme", "theme: gentle").unwrap();
        let substr = score_match("theme", "switch theme").unwrap();
        let subseq = score_match("thm", "theme").unwrap();
        assert!(exact > prefix);
        assert!(prefix > substr);
        assert!(substr > subseq);
        assert_eq!(score_match("zzz", "theme"), None);
    }

    #[test]
    fn typing_filters_and_enter_returns_command() {
        let config = Config::default();
        let mut palette = CommandPalette::new(&config);
        let initial_len = palette.visible_items().len();
        assert!(initial_len > 10);

        for c in "gentle-sexy".chars() {
            assert_eq!(palette.handle_key(key_char(c)), PaletteAction::Continue);
        }
        assert!(palette.visible_items().len() < initial_len);
        assert_eq!(
            palette.handle_key(key_code(KeyCode::Enter)),
            PaletteAction::Run("/theme gentle-sexy".to_owned())
        );
    }

    #[test]
    fn esc_closes_palette_and_profiles_appear_in_catalog() {
        let mut config = Config::default();
        config.profiles.insert(
            "fast".to_owned(),
            ModelProfile {
                description: Some("Fast coding".to_owned()),
                orchestrator: Some(RoleAssignment::new(
                    ProviderId::ClaudeCode,
                    "claude-sonnet-4-6",
                )),
                roles: Default::default(),
            },
        );
        let mut palette = CommandPalette::new(&config);
        assert!(
            palette
                .visible_items()
                .iter()
                .any(|item| item.command == "/profile use fast")
        );
        assert_eq!(
            palette.handle_key(key_code(KeyCode::Esc)),
            PaletteAction::Close
        );
    }
}
