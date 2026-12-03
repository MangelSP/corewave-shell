//! Reading, merging and writing config files.

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use toml_edit::{DocumentMut, Item, Table, TableLike};

use super::error::ConfigError;
use super::model::{
    CardStyle, Config, ModelProfile, ProjectOverlay, ProviderId, Role, SurfaceMode, UiDensity,
};
use super::paths;
use super::secret::Secret;

/// Commented template written by `cwsh config init`.
pub const DEFAULT_TEMPLATE: &str = include_str!("../../assets/config.default.toml");

/// A merged configuration plus where it came from.
#[derive(Debug, Clone)]
pub struct Loaded {
    pub config: Config,
    /// Global file path, whether or not it exists yet.
    pub global_path: PathBuf,
    pub global_exists: bool,
    pub project_path: Option<PathBuf>,
}

/// Parses, normalizes and validates a full config document.
pub fn parse_config(text: &str, path: Option<&Path>) -> Result<Config, ConfigError> {
    let mut config: Config = toml::from_str(text).map_err(|error| ConfigError::Parse {
        path: path.map(Path::to_path_buf),
        error,
    })?;
    config.normalize();
    config.validate().map_err(|problems| ConfigError::Invalid {
        path: path.map(Path::to_path_buf),
        problems,
    })?;
    Ok(config)
}

/// Loads the global config (defaults if absent) and applies the nearest
/// project overlay found from `cwd`.
pub fn load(global_path: &Path, cwd: &Path) -> Result<Loaded, ConfigError> {
    let global_exists = global_path.is_file();
    let mut config = if global_exists {
        parse_config(&read(global_path)?, Some(global_path))?
    } else {
        Config::default()
    };

    let project_path = paths::find_project_config(cwd);
    if let Some(project) = &project_path {
        let overlay: ProjectOverlay =
            toml::from_str(&read(project)?).map_err(|error| ConfigError::Parse {
                path: Some(project.clone()),
                error,
            })?;
        config.apply_overlay(overlay);
        config.validate().map_err(|problems| ConfigError::Invalid {
            path: Some(project.clone()),
            problems,
        })?;
    }

    Ok(Loaded {
        config,
        global_path: global_path.to_path_buf(),
        global_exists,
        project_path,
    })
}

/// Writes the commented default template. Refuses to clobber unless `force`.
pub fn init(path: &Path, force: bool) -> Result<(), ConfigError> {
    if path.exists() && !force {
        return Err(ConfigError::AlreadyExists(path.to_path_buf()));
    }
    write_private(path, DEFAULT_TEMPLATE)
}

/// Serializes `config` and writes it atomically with owner-only permissions.
///
/// Rewrites the whole file, so user comments are lost. The shell never does
/// this to a user's file (it edits in place, like [`set_role`]); it exists to
/// build fixtures in tests.
#[cfg(test)]
pub fn save(config: &Config, path: &Path) -> Result<(), ConfigError> {
    write_private(path, &toml::to_string_pretty(config)?)
}

/// How a provider's API key should change.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum KeyUpdate {
    /// Leave whatever is configured.
    #[default]
    Keep,
    /// Store the key in the config file (`api_key`).
    Inline(Secret),
    /// Read the key from this environment variable; any inline key is removed.
    Env(String),
}

/// A partial change to one `[providers.<id>]` table. `None` means "leave it".
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProviderUpdate {
    pub enabled: Option<bool>,
    pub key: KeyUpdate,
    pub command: Option<String>,
    pub base_url: Option<String>,
}

/// Points `role` at `provider`/`model` in the file at `path`, preserving the
/// user's comments and formatting. A missing file starts from the commented
/// template. The result is validated before anything is written, so a bad
/// swap can never leave an invalid config on disk.
pub fn set_role(
    path: &Path,
    role: Role,
    provider: ProviderId,
    model: &str,
) -> Result<(), ConfigError> {
    update(path, |doc| {
        let roles = child_table(doc.as_table_mut(), "roles", "roles", true)?;
        let entry = child_table(roles, role.as_str(), &format!("roles.{role}"), false)?;
        set_string(entry, "provider", provider.as_str());
        set_string(entry, "model", model);
        Ok(())
    })
}

/// Changes `orchestrator.model`, and `orchestrator.provider` when one is
/// given, with the same guarantees as [`set_role`].
pub fn set_orchestrator(
    path: &Path,
    provider: Option<ProviderId>,
    model: &str,
) -> Result<(), ConfigError> {
    update(path, |doc| {
        let table = child_table(doc.as_table_mut(), "orchestrator", "orchestrator", false)?;
        if let Some(provider) = provider {
            set_string(table, "provider", provider.as_str());
        }
        set_string(table, "model", model);
        Ok(())
    })
}

/// Switches a mod on or off in `[mods.enabled]`, with the same guarantees as
/// [`set_role`]. This is what `/mods toggle` saves.
pub fn set_mod_enabled(path: &Path, name: &str, enabled: bool) -> Result<(), ConfigError> {
    update(path, |doc| {
        let mods = child_table(doc.as_table_mut(), "mods", "mods", false)?;
        let table = child_table(mods, "enabled", "mods.enabled", false)?;
        set_value(table, name, toml_edit::Value::from(enabled));
        Ok(())
    })
}

/// Partial update to `[ui]`. `None` leaves the existing value untouched.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UiUpdate {
    pub theme: Option<String>,
    pub surface: Option<SurfaceMode>,
    pub card_style: Option<CardStyle>,
    pub density: Option<UiDensity>,
    pub show_rail: Option<bool>,
}

/// Updates `[ui]` in the file at `path`, preserving user comments and
/// formatting, and validating before anything is written.
pub fn set_ui(path: &Path, change: &UiUpdate) -> Result<(), ConfigError> {
    update(path, |doc| {
        let ui = child_table(doc.as_table_mut(), "ui", "ui", false)?;
        if let Some(theme) = &change.theme {
            set_string(ui, "theme", theme);
        }
        if let Some(surface) = change.surface {
            set_string(ui, "surface", surface.as_str());
        }
        if let Some(card_style) = change.card_style {
            set_string(ui, "card_style", card_style.as_str());
        }
        if let Some(density) = change.density {
            set_string(ui, "density", density.as_str());
        }
        if let Some(show_rail) = change.show_rail {
            set_value(ui, "show_rail", toml_edit::Value::from(show_rail));
        }
        Ok(())
    })
}

/// Saves or updates `[profiles.<name>]` in `path`, preserving comments and
/// validating before anything is written.
pub fn save_profile(path: &Path, name: &str, profile: &ModelProfile) -> Result<(), ConfigError> {
    update(path, |doc| {
        let profiles = child_table(doc.as_table_mut(), "profiles", "profiles", true)?;
        profiles.remove(name);
        let entry = child_table(profiles, name, &format!("profiles.{name}"), false)?;
        if let Some(desc) = &profile.description {
            set_string(entry, "description", desc);
        }
        if let Some(orch) = &profile.orchestrator {
            let orch_table = child_table(
                entry,
                "orchestrator",
                &format!("profiles.{name}.orchestrator"),
                false,
            )?;
            set_string(orch_table, "provider", orch.provider.as_str());
            set_string(orch_table, "model", &orch.model);
        }
        if !profile.roles.is_empty() {
            let roles_table = child_table(entry, "roles", &format!("profiles.{name}.roles"), true)?;
            for (role, assignment) in &profile.roles {
                let role_table = child_table(
                    roles_table,
                    role.as_str(),
                    &format!("profiles.{name}.roles.{role}"),
                    false,
                )?;
                set_string(role_table, "provider", assignment.provider.as_str());
                set_string(role_table, "model", &assignment.model);
            }
        }
        Ok(())
    })
}

/// Deletes `[profiles.<name>]` from `path`.
pub fn delete_profile(path: &Path, name: &str) -> Result<(), ConfigError> {
    update(path, |doc| {
        if let Some(profiles) = doc
            .as_table_mut()
            .get_mut("profiles")
            .and_then(Item::as_table_like_mut)
        {
            profiles.remove(name);
        }
        Ok(())
    })
}

/// Applies `profile`'s orchestrator and role assignments to `path` in one
/// atomic config write.
pub fn apply_profile(path: &Path, profile: &ModelProfile) -> Result<(), ConfigError> {
    update(path, |doc| {
        if let Some(orch) = &profile.orchestrator {
            let table = child_table(doc.as_table_mut(), "orchestrator", "orchestrator", false)?;
            set_string(table, "provider", orch.provider.as_str());
            set_string(table, "model", &orch.model);
        }
        if !profile.roles.is_empty() {
            let roles = child_table(doc.as_table_mut(), "roles", "roles", true)?;
            for (role, assignment) in &profile.roles {
                let entry = child_table(roles, role.as_str(), &format!("roles.{role}"), false)?;
                set_string(entry, "provider", assignment.provider.as_str());
                set_string(entry, "model", &assignment.model);
            }
        }
        Ok(())
    })
}

/// Applies `change` to `[providers.<id>]`, with the same guarantees as
/// [`set_role`]. This is how `/login` stores a key.
pub fn set_provider(
    path: &Path,
    id: ProviderId,
    change: &ProviderUpdate,
) -> Result<(), ConfigError> {
    update(path, |doc| {
        let providers = child_table(doc.as_table_mut(), "providers", "providers", true)?;
        let existed = providers.contains_key(id.as_str());
        let table = child_table(providers, id.as_str(), &format!("providers.{id}"), false)?;
        if !existed {
            // A table that is present but short is not topped up from the
            // defaults when the file is read, so a new one starts complete.
            seed_defaults(table, id);
        }

        if let Some(enabled) = change.enabled {
            set_value(table, "enabled", toml_edit::Value::from(enabled));
        }
        match &change.key {
            KeyUpdate::Keep => {}
            KeyUpdate::Inline(key) => set_string(table, "api_key", key.expose()),
            KeyUpdate::Env(name) => {
                set_string(table, "api_key_env", name);
                table.remove("api_key");
            }
        }
        if let Some(command) = &change.command {
            set_string(table, "command", command);
        }
        if let Some(base_url) = &change.base_url {
            set_string(table, "base_url", base_url);
        }
        Ok(())
    })
}

/// Writes the built-in settings of `id` (URL, key variable, command, limit)
/// into a freshly created `[providers.<id>]` table.
fn seed_defaults(table: &mut dyn TableLike, id: ProviderId) {
    let Some(defaults) = Config::default().providers.remove(&id) else {
        return;
    };
    set_value(table, "enabled", toml_edit::Value::from(defaults.enabled));
    for (key, value) in [
        ("api_key_env", defaults.api_key_env),
        ("base_url", defaults.base_url),
        ("command", defaults.command),
    ] {
        if let Some(value) = value {
            set_string(table, key, &value);
        }
    }
    if let Some(limit) = defaults.max_concurrency.and_then(|n| i64::try_from(n).ok()) {
        set_value(table, "max_concurrency", toml_edit::Value::from(limit));
    }
}

/// Text to show in an editor: the file, or the commented template when the
/// file does not exist yet.
pub fn read_for_edit(path: &Path) -> Result<String, ConfigError> {
    if path.is_file() {
        read(path)
    } else {
        Ok(DEFAULT_TEMPLATE.to_owned())
    }
}

/// Validates `text` as a full config and, only if it is valid, writes it
/// (atomically, owner-only). Used by the embedded `/config edit` editor.
pub fn write_validated(path: &Path, text: &str) -> Result<Config, ConfigError> {
    let config = parse_config(text, Some(path))?;
    write_private(path, text)?;
    Ok(config)
}

/// Loads the file for editing, lets `apply` change it, validates the result
/// and writes it. Nothing is written unless every step succeeds.
fn update(
    path: &Path,
    apply: impl FnOnce(&mut DocumentMut) -> Result<(), String>,
) -> Result<(), ConfigError> {
    let mut doc: DocumentMut = read_for_edit(path)?
        .parse()
        .map_err(|error| ConfigError::Edit {
            path: path.to_path_buf(),
            error,
        })?;

    apply(&mut doc).map_err(|reason| ConfigError::EditShape {
        path: path.to_path_buf(),
        reason,
    })?;

    let edited = doc.to_string();
    parse_config(&edited, Some(path))?;
    write_private(path, &edited)
}

/// Finds or creates the table `name` under `parent`. `label` is the dotted
/// path used in the error when the key exists but is not a table.
fn child_table<'a>(
    parent: &'a mut dyn TableLike,
    name: &str,
    label: &str,
    implicit: bool,
) -> Result<&'a mut dyn TableLike, String> {
    parent
        .entry(name)
        .or_insert_with(|| {
            let mut table = Table::new();
            table.set_implicit(implicit);
            Item::Table(table)
        })
        .as_table_like_mut()
        .ok_or_else(|| format!("`{label}` is not a table"))
}

/// Replaces a string value, keeping its surrounding whitespace and comment.
fn set_string(table: &mut dyn TableLike, key: &str, value: &str) {
    set_value(table, key, toml_edit::Value::from(value));
}

fn set_value(table: &mut dyn TableLike, key: &str, mut new: toml_edit::Value) {
    if let Some(old) = table.get(key).and_then(Item::as_value) {
        *new.decor_mut() = old.decor().clone();
    }
    table.insert(key, Item::Value(new));
}

fn read(path: &Path) -> Result<String, ConfigError> {
    fs::read_to_string(path).map_err(|error| ConfigError::Io {
        path: path.to_path_buf(),
        error,
    })
}

/// Write to a sibling temp file, then rename, so a crash never leaves a
/// half-written config. The file is created 0600 on Unix because it may hold
/// API keys.
fn write_private(path: &Path, contents: &str) -> Result<(), ConfigError> {
    let io_err = |error| ConfigError::Io {
        path: path.to_path_buf(),
        error,
    };

    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(io_err)?;
    }

    let tmp = path.with_extension("toml.tmp");
    let mut options = fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }

    let result = options
        .open(&tmp)
        .and_then(|mut file| {
            file.write_all(contents.as_bytes())
                .and_then(|()| file.sync_all())
        })
        .and_then(|()| fs::rename(&tmp, path));

    if let Err(error) = result {
        let _ = fs::remove_file(&tmp);
        return Err(io_err(error));
    }
    Ok(())
}
