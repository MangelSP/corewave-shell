//! Slash commands: what the user can type after `/`.

use thiserror::Error;

use crate::config::{
    BUILTIN_THEMES, CardStyle, ParseIdError, ProviderId, Role, SurfaceMode, UiDensity,
    is_builtin_theme,
};
use crate::policy::{InteractionMode, PermissionMode};

/// One line of `/help` and one entry of the completion popup.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommandInfo {
    pub name: &'static str,
    pub usage: &'static str,
    pub summary: &'static str,
}

const fn info(name: &'static str, usage: &'static str, summary: &'static str) -> CommandInfo {
    CommandInfo {
        name,
        usage,
        summary,
    }
}

pub const COMMANDS: &[CommandInfo] = &[
    info("help", "/help", "List the commands"),
    info(
        "login",
        "/login",
        "Connect a provider: store its API key or point to an env var",
    ),
    info(
        "config",
        "/config [show|path|edit]",
        "Show the configuration, or edit it here",
    ),
    info(
        "model",
        "/model [list | [provider] <name>]",
        "Pick a provider and model with the keyboard; or `list`, or name them to set the orchestrator",
    ),
    info(
        "swap",
        "/swap <role> <provider> <model>",
        "Hot-swap the subagent for a role",
    ),
    info(
        "clear",
        "/clear",
        "Clear the screen and forget the conversation",
    ),
    info(
        "compact",
        "/compact",
        "Have Opus summarize the conversation to save tokens",
    ),
    info(
        "context",
        "/context",
        "How much conversation is sent along with each goal",
    ),
    info("cost", "/cost", "Calls and tokens spent per provider"),
    info(
        "skills",
        "/skills [run <name> [args]]",
        "List skills, or run one as a goal",
    ),
    info(
        "mods",
        "/mods [toggle <name>]",
        "List mods, or switch one on or off",
    ),
    info(
        "detect",
        "/detect [apply]",
        "Find the AI tools installed here, or enable the ones cwsh can use",
    ),
    info("mcp", "/mcp", "List configured MCP servers"),
    info("chat", "/chat", "Switch to normal conversation mode"),
    info("research", "/research", "Switch to read-only research mode"),
    info("plan", "/plan", "Switch to read-only planning mode"),
    info("execute", "/execute", "Switch to task execution mode"),
    info("auto", "/auto", "Switch to automatic intent mode"),
    info(
        "mode",
        "/mode [chat|research|plan|execute|auto]",
        "Show or change the interaction mode",
    ),
    info(
        "permissions",
        "/permissions [ask|auto|plan|skip|status|reset]",
        "Show or change the permission profile",
    ),
    info("cancel", "/cancel", "Cancel the running or pending task"),
    info(
        "attach",
        "/attach [file|image|video|folder|url|clipboard] [target]",
        "Attach a file, image, video, folder, URL, or clipboard item",
    ),
    info(
        "attachments",
        "/attachments [list|clear|remove <id>|inspect <id>]",
        "Manage or inspect prepared attachments",
    ),
    info(
        "media",
        "/media [setup]",
        "Inspect local OCR/video tools (no automatic installation)",
    ),
    info(
        "theme",
        "/theme [list | <preset> | surface <transparent|tinted> | style <rounded|float|plain> | density <comfortable|compact> | rail <on|off>]",
        "Switch color theme, surface, card style, density or rail",
    ),
    info(
        "changes",
        "/changes",
        "Browse uncommitted Git changes (Alt+G)",
    ),
    info(
        "palette",
        "/palette",
        "Open the searchable command palette (Ctrl+P)",
    ),
    info(
        "profile",
        "/profile [list | use <name> | save <name> | delete <name>]",
        "List, apply, save, or delete model profiles",
    ),
    info("quit", "/quit", "Leave cwsh"),
];

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigAction {
    /// Where the config lives and what is wrong with it.
    Summary,
    /// The effective configuration, keys masked.
    Show,
    Path,
    Edit,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkillsAction {
    List,
    Run { name: String, args: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DetectAction {
    /// List what was found and what `Apply` would change.
    Show,
    Apply,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModsAction {
    List,
    Toggle(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachTarget {
    File(String),
    Folder(String),
    Url(String),
    Clipboard,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AttachmentsAction {
    List,
    Clear,
    Remove(String),
    Inspect(String),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PermissionsAction {
    Status,
    Set(PermissionMode),
    Reset,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ThemeAction {
    List,
    SetPreset(String),
    SetSurface(SurfaceMode),
    SetCardStyle(CardStyle),
    SetDensity(UiDensity),
    SetShowRail(bool),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileAction {
    List,
    Use(String),
    Save(String),
    Delete(String),
}

/// What `/model <name>` or `/model <provider> <name>` asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChange {
    /// `None` keeps the orchestrator's current provider.
    pub provider: Option<ProviderId>,
    pub model: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    Help,
    Login,
    Config(ConfigAction),
    /// No arguments: open the picker.
    Model(Option<ModelChange>),
    /// `/model list`: the table of who serves what.
    ModelList,
    Swap {
        role: Role,
        provider: ProviderId,
        model: String,
    },
    Clear,
    Compact,
    Context,
    Cost,
    Skills(SkillsAction),
    Mods(ModsAction),
    Detect(DetectAction),
    Mcp,
    Mode(Option<InteractionMode>),
    Permissions(PermissionsAction),
    Attach(AttachTarget),
    Attachments(AttachmentsAction),
    MediaSetup,
    Theme(ThemeAction),
    Changes,
    Palette,
    Profile(ProfileAction),
    Cancel,
    Quit,
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ParseError {
    #[error("unknown command `/{0}` (try /help)")]
    Unknown(String),

    #[error("usage: {0}")]
    Usage(&'static str),

    #[error("{0}")]
    Invalid(String),
}

fn usage_of(name: &str) -> &'static str {
    COMMANDS
        .iter()
        .find(|command| command.name == name)
        .map_or("/help", |command| command.usage)
}

/// Parses a line that starts with `/`.
pub fn parse(line: &str) -> Result<Command, ParseError> {
    let body = line.trim().trim_start_matches('/');
    let (name, rest) = match body.split_once(char::is_whitespace) {
        Some((name, rest)) => (name, rest.trim()),
        None => (body, ""),
    };
    let name = name.to_lowercase();
    let args: Vec<&str> = rest.split_whitespace().collect();

    let no_args = |command: Command, name: &str| {
        if args.is_empty() {
            Ok(command)
        } else {
            Err(ParseError::Usage(usage_of(name)))
        }
    };

    match name.as_str() {
        "help" | "?" => no_args(Command::Help, "help"),
        "login" => no_args(Command::Login, "login"),
        "clear" => no_args(Command::Clear, "clear"),
        "compact" => no_args(Command::Compact, "compact"),
        "context" => no_args(Command::Context, "context"),
        "cost" => no_args(Command::Cost, "cost"),
        "skills" => parse_skills(rest),
        "mods" => match args.as_slice() {
            [] => Ok(Command::Mods(ModsAction::List)),
            ["toggle", target] => Ok(Command::Mods(ModsAction::Toggle(checked_name(
                target, "mod",
            )?))),
            _ => Err(ParseError::Usage(usage_of("mods"))),
        },
        "detect" => match args.as_slice() {
            [] => Ok(Command::Detect(DetectAction::Show)),
            ["apply"] => Ok(Command::Detect(DetectAction::Apply)),
            _ => Err(ParseError::Usage(usage_of("detect"))),
        },
        "mcp" => no_args(Command::Mcp, "mcp"),
        "chat" => no_args(Command::Mode(Some(InteractionMode::Chat)), "chat"),
        "research" => no_args(Command::Mode(Some(InteractionMode::Research)), "research"),
        "plan" => no_args(Command::Mode(Some(InteractionMode::Plan)), "plan"),
        "execute" => no_args(Command::Mode(Some(InteractionMode::Execute)), "execute"),
        "auto" => no_args(Command::Mode(Some(InteractionMode::Auto)), "auto"),
        "mode" => match args.as_slice() {
            [] => Ok(Command::Mode(None)),
            [mode] => mode
                .parse::<InteractionMode>()
                .map(|m| Command::Mode(Some(m)))
                .map_err(ParseError::Invalid),
            _ => Err(ParseError::Usage(usage_of("mode"))),
        },
        "permissions" => match args.as_slice() {
            [] | ["status"] => Ok(Command::Permissions(PermissionsAction::Status)),
            ["reset"] => Ok(Command::Permissions(PermissionsAction::Reset)),
            [perm] => perm
                .parse::<PermissionMode>()
                .map(|p| Command::Permissions(PermissionsAction::Set(p)))
                .map_err(ParseError::Invalid),
            _ => Err(ParseError::Usage(usage_of("permissions"))),
        },
        "cancel" => no_args(Command::Cancel, "cancel"),
        "attach" => parse_attach(rest),
        "attachments" => match args.as_slice() {
            [] | ["list"] => Ok(Command::Attachments(AttachmentsAction::List)),
            ["clear"] => Ok(Command::Attachments(AttachmentsAction::Clear)),
            ["remove", id] => Ok(Command::Attachments(AttachmentsAction::Remove(
                (*id).to_owned(),
            ))),
            ["inspect", id] => Ok(Command::Attachments(AttachmentsAction::Inspect(
                (*id).to_owned(),
            ))),
            _ => Err(ParseError::Usage(usage_of("attachments"))),
        },
        "media" => match args.as_slice() {
            [] | ["setup"] => Ok(Command::MediaSetup),
            _ => Err(ParseError::Usage(usage_of("media"))),
        },
        "theme" => parse_theme(&args),
        "changes" => no_args(Command::Changes, "changes"),
        "palette" => no_args(Command::Palette, "palette"),
        "profile" => parse_profile(&args),
        "quit" | "exit" => no_args(Command::Quit, "quit"),
        "config" => match args.as_slice() {
            [] => Ok(Command::Config(ConfigAction::Summary)),
            ["show"] => Ok(Command::Config(ConfigAction::Show)),
            ["path"] => Ok(Command::Config(ConfigAction::Path)),
            ["edit"] => Ok(Command::Config(ConfigAction::Edit)),
            _ => Err(ParseError::Usage(usage_of("config"))),
        },
        "model" => match args.as_slice() {
            [] => Ok(Command::Model(None)),
            ["list"] => Ok(Command::ModelList),
            [model] => Ok(Command::Model(Some(ModelChange {
                provider: None,
                model: (*model).to_owned(),
            }))),
            [provider, model] => Ok(Command::Model(Some(ModelChange {
                provider: Some(
                    provider
                        .parse()
                        .map_err(|error: ParseIdError| ParseError::Invalid(error.to_string()))?,
                ),
                model: (*model).to_owned(),
            }))),
            _ => Err(ParseError::Usage(usage_of("model"))),
        },
        "swap" => match args.as_slice() {
            [role, provider, model] => Ok(Command::Swap {
                role: role
                    .parse()
                    .map_err(|error: ParseIdError| ParseError::Invalid(error.to_string()))?,
                provider: provider
                    .parse()
                    .map_err(|error: ParseIdError| ParseError::Invalid(error.to_string()))?,
                model: (*model).to_owned(),
            }),
            _ => Err(ParseError::Usage(usage_of("swap"))),
        },
        other => Err(ParseError::Unknown(other.to_owned())),
    }
}

fn parse_theme(args: &[&str]) -> Result<Command, ParseError> {
    match args {
        [] | ["list"] => Ok(Command::Theme(ThemeAction::List)),
        ["surface", val] => val
            .parse::<SurfaceMode>()
            .map(|s| Command::Theme(ThemeAction::SetSurface(s)))
            .map_err(|e: ParseIdError| ParseError::Invalid(e.to_string())),
        ["style", val] => val
            .parse::<CardStyle>()
            .map(|c| Command::Theme(ThemeAction::SetCardStyle(c)))
            .map_err(|e: ParseIdError| ParseError::Invalid(e.to_string())),
        ["density", val] => val
            .parse::<UiDensity>()
            .map(|d| Command::Theme(ThemeAction::SetDensity(d)))
            .map_err(|e: ParseIdError| ParseError::Invalid(e.to_string())),
        ["rail", val] => match val.to_ascii_lowercase().as_str() {
            "on" | "true" => Ok(Command::Theme(ThemeAction::SetShowRail(true))),
            "off" | "false" => Ok(Command::Theme(ThemeAction::SetShowRail(false))),
            _ => Err(ParseError::Invalid(format!(
                "unknown rail value `{val}` (expected: on, off)"
            ))),
        },
        [preset] => {
            let lower = preset.to_ascii_lowercase();
            if is_builtin_theme(&lower) {
                Ok(Command::Theme(ThemeAction::SetPreset(lower)))
            } else {
                Err(ParseError::Invalid(format!(
                    "unknown theme `{preset}` (expected one of: {})",
                    BUILTIN_THEMES.join(", ")
                )))
            }
        }
        _ => Err(ParseError::Usage(usage_of("theme"))),
    }
}

fn parse_profile(args: &[&str]) -> Result<Command, ParseError> {
    match args {
        [] | ["list"] => Ok(Command::Profile(ProfileAction::List)),
        ["use", name] => Ok(Command::Profile(ProfileAction::Use(checked_name(
            name, "profile",
        )?))),
        ["save", name] => Ok(Command::Profile(ProfileAction::Save(checked_name(
            name, "profile",
        )?))),
        ["delete", name] => Ok(Command::Profile(ProfileAction::Delete(checked_name(
            name, "profile",
        )?))),
        [name] => Ok(Command::Profile(ProfileAction::Use(checked_name(
            name, "profile",
        )?))),
        _ => Err(ParseError::Usage(usage_of("profile"))),
    }
}

fn parse_attach(rest: &str) -> Result<Command, ParseError> {
    if rest.is_empty() {
        return Err(ParseError::Usage(usage_of("attach")));
    }
    let (head, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let tail = tail.trim();
    match head {
        "clipboard" if tail.is_empty() => Ok(Command::Attach(AttachTarget::Clipboard)),
        "folder" if !tail.is_empty() => Ok(Command::Attach(AttachTarget::Folder(tail.to_owned()))),
        "url" if !tail.is_empty() => Ok(Command::Attach(AttachTarget::Url(tail.to_owned()))),
        "file" | "image" | "video" if !tail.is_empty() => {
            Ok(Command::Attach(AttachTarget::File(tail.to_owned())))
        }
        _ if !rest.is_empty() => Ok(Command::Attach(AttachTarget::File(rest.to_owned()))),
        _ => Err(ParseError::Usage(usage_of("attach"))),
    }
}

fn parse_skills(rest: &str) -> Result<Command, ParseError> {
    if rest.is_empty() {
        return Ok(Command::Skills(SkillsAction::List));
    }
    let (word, tail) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
    let tail = tail.trim();
    if word != "run" || tail.is_empty() {
        return Err(ParseError::Usage(usage_of("skills")));
    }
    // Keep the arguments exactly as typed.
    let (name, args) = tail.split_once(char::is_whitespace).unwrap_or((tail, ""));
    Ok(Command::Skills(SkillsAction::Run {
        name: checked_name(name, "skill")?,
        args: args.trim().to_owned(),
    }))
}

fn checked_name(name: &str, what: &str) -> Result<String, ParseError> {
    if crate::extension::valid_name(name) {
        Ok(name.to_owned())
    } else {
        Err(ParseError::Invalid(format!(
            "`{name}` is not a valid {what} name (lowercase letters, digits, `-` and `_`)"
        )))
    }
}

/// Commands whose name starts with what has been typed so far. Empty once the
/// user has typed a space (they are into the arguments) or when the line is
/// not a slash command.
pub fn completions(input: &str) -> Vec<&'static CommandInfo> {
    let Some(prefix) = input.strip_prefix('/') else {
        return Vec::new();
    };
    if prefix.contains(char::is_whitespace) {
        return Vec::new();
    }
    let prefix = prefix.to_lowercase();
    COMMANDS
        .iter()
        .filter(|command| command.name.starts_with(&prefix))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_listed_command_is_recognised() {
        for command in COMMANDS {
            let line = format!("/{}", command.name);
            // Some need arguments; none may be reported as unknown.
            assert!(
                !matches!(parse(&line), Err(ParseError::Unknown(_))),
                "{line} should be known"
            );
        }
    }

    #[test]
    fn parses_swap_with_typed_role_and_provider() {
        assert_eq!(
            parse("/swap coder openai gpt-4o"),
            Ok(Command::Swap {
                role: Role::Coder,
                provider: ProviderId::Openai,
                model: "gpt-4o".into(),
            })
        );
    }

    #[test]
    fn swap_explains_a_bad_role_or_provider() {
        let role = parse("/swap boss openai gpt-4o").unwrap_err();
        assert!(role.to_string().contains("unknown role `boss`"), "{role}");

        let provider = parse("/swap coder acme x").unwrap_err();
        assert!(
            provider.to_string().contains("unknown provider"),
            "{provider}"
        );
    }

    #[test]
    fn swap_needs_all_three_arguments() {
        assert_eq!(
            parse("/swap coder openai"),
            Err(ParseError::Usage("/swap <role> <provider> <model>"))
        );
    }

    #[test]
    fn config_has_four_forms() {
        assert_eq!(parse("/config"), Ok(Command::Config(ConfigAction::Summary)));
        assert_eq!(
            parse("/config edit"),
            Ok(Command::Config(ConfigAction::Edit))
        );
        assert_eq!(
            parse("/config show"),
            Ok(Command::Config(ConfigAction::Show))
        );
        assert_eq!(
            parse("/config path"),
            Ok(Command::Config(ConfigAction::Path))
        );
        assert!(matches!(parse("/config nope"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn model_with_and_without_a_name() {
        assert_eq!(parse("/model"), Ok(Command::Model(None)));
        assert_eq!(
            parse("/model claude-opus-5-6"),
            Ok(Command::Model(Some(ModelChange {
                provider: None,
                model: "claude-opus-5-6".into()
            })))
        );
        assert!(matches!(parse("/model a b c"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn model_list_shows_the_table() {
        assert_eq!(parse("/model list"), Ok(Command::ModelList));
    }

    #[test]
    fn model_can_name_the_provider_too() {
        assert_eq!(
            parse("/model claude_code claude-opus-5-5"),
            Ok(Command::Model(Some(ModelChange {
                provider: Some(ProviderId::ClaudeCode),
                model: "claude-opus-5-5".into()
            })))
        );
        assert!(matches!(
            parse("/model nope claude-opus-5-5"),
            Err(ParseError::Invalid(_))
        ));
    }

    #[test]
    fn detect_lists_or_applies() {
        assert_eq!(parse("/detect"), Ok(Command::Detect(DetectAction::Show)));
        assert_eq!(
            parse("/detect apply"),
            Ok(Command::Detect(DetectAction::Apply))
        );
        assert!(matches!(parse("/detect now"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn skills_list_or_run_with_arguments_kept_as_typed() {
        assert_eq!(parse("/skills"), Ok(Command::Skills(SkillsAction::List)));
        assert_eq!(
            parse("/skills run review"),
            Ok(Command::Skills(SkillsAction::Run {
                name: "review".into(),
                args: String::new()
            }))
        );
        assert_eq!(
            parse("/skills run review  src/lib.rs   --strict "),
            Ok(Command::Skills(SkillsAction::Run {
                name: "review".into(),
                args: "src/lib.rs   --strict".into()
            }))
        );
    }

    #[test]
    fn skills_run_needs_a_valid_name() {
        assert!(matches!(parse("/skills run"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("/skills go review"),
            Err(ParseError::Usage(_))
        ));
        let error = parse("/skills run ../etc/passwd").unwrap_err();
        assert!(
            error.to_string().contains("not a valid skill name"),
            "{error}"
        );
    }

    #[test]
    fn mods_list_or_toggle_one() {
        assert_eq!(parse("/mods"), Ok(Command::Mods(ModsAction::List)));
        assert_eq!(
            parse("/mods toggle tests-first"),
            Ok(Command::Mods(ModsAction::Toggle("tests-first".into())))
        );
        assert!(matches!(parse("/mods toggle"), Err(ParseError::Usage(_))));
        assert!(matches!(
            parse("/mods toggle a b"),
            Err(ParseError::Usage(_))
        ));
        assert!(matches!(
            parse("/mods toggle Not_Valid"),
            Err(ParseError::Invalid(_))
        ));
    }

    #[test]
    fn commands_without_arguments_reject_extras() {
        assert!(matches!(parse("/clear now"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn names_are_case_insensitive_and_have_aliases() {
        assert_eq!(parse("/HELP"), Ok(Command::Help));
        assert_eq!(parse("/exit"), Ok(Command::Quit));
    }

    #[test]
    fn unknown_commands_say_so() {
        assert_eq!(
            parse("/frobnicate"),
            Err(ParseError::Unknown("frobnicate".into()))
        );
        assert_eq!(parse("/"), Err(ParseError::Unknown(String::new())));
    }

    #[test]
    fn completions_match_by_prefix() {
        let names: Vec<_> = completions("/co").iter().map(|c| c.name).collect();
        assert_eq!(names, ["config", "compact", "context", "cost"]);
    }

    #[test]
    fn a_lone_slash_lists_everything() {
        assert_eq!(completions("/").len(), COMMANDS.len());
    }

    #[test]
    fn no_completions_for_plain_text_or_arguments() {
        assert!(completions("build a thing").is_empty());
        assert!(completions("/swap co").is_empty());
        assert!(completions("/zzz").is_empty());
    }

    #[test]
    fn parses_theme_commands_and_rejects_invalid_ones() {
        assert_eq!(parse("/theme"), Ok(Command::Theme(ThemeAction::List)));
        assert_eq!(parse("/theme list"), Ok(Command::Theme(ThemeAction::List)));
        assert_eq!(
            parse("/theme GENTLE-NEON"),
            Ok(Command::Theme(ThemeAction::SetPreset("gentle-neon".into())))
        );
        assert_eq!(
            parse("/theme surface tinted"),
            Ok(Command::Theme(ThemeAction::SetSurface(SurfaceMode::Tinted)))
        );
        assert_eq!(
            parse("/theme style float"),
            Ok(Command::Theme(ThemeAction::SetCardStyle(CardStyle::Float)))
        );
        assert_eq!(
            parse("/theme density compact"),
            Ok(Command::Theme(ThemeAction::SetDensity(UiDensity::Compact)))
        );
        assert!(matches!(
            parse("/theme nonexistent"),
            Err(ParseError::Invalid(_))
        ));
        assert!(matches!(
            parse("/theme surface glass"),
            Err(ParseError::Invalid(_))
        ));
        assert!(matches!(parse("/theme a b c"), Err(ParseError::Usage(_))));
    }

    #[test]
    fn parses_palette_profile_and_gentle_themes() {
        assert_eq!(parse("/palette"), Ok(Command::Palette));
        assert_eq!(
            parse("/theme gentle"),
            Ok(Command::Theme(ThemeAction::SetPreset("gentle".into())))
        );
        assert_eq!(
            parse("/theme gentle-sexy"),
            Ok(Command::Theme(ThemeAction::SetPreset("gentle-sexy".into())))
        );
        assert_eq!(parse("/profile"), Ok(Command::Profile(ProfileAction::List)));
        assert_eq!(
            parse("/profile list"),
            Ok(Command::Profile(ProfileAction::List))
        );
        assert_eq!(
            parse("/profile use fast"),
            Ok(Command::Profile(ProfileAction::Use("fast".into())))
        );
        assert_eq!(
            parse("/profile fast"),
            Ok(Command::Profile(ProfileAction::Use("fast".into())))
        );
        assert_eq!(
            parse("/profile save fast"),
            Ok(Command::Profile(ProfileAction::Save("fast".into())))
        );
        assert_eq!(
            parse("/profile delete fast"),
            Ok(Command::Profile(ProfileAction::Delete("fast".into())))
        );
        assert!(matches!(
            parse("/profile save BadName"),
            Err(ParseError::Invalid(_))
        ));
        assert_eq!(parse("/changes"), Ok(Command::Changes));
        assert_eq!(
            parse("/theme rail off"),
            Ok(Command::Theme(ThemeAction::SetShowRail(false)))
        );
        assert_eq!(
            parse("/theme rail on"),
            Ok(Command::Theme(ThemeAction::SetShowRail(true)))
        );
    }
}
