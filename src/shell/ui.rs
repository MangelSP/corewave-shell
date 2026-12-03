//! Drawing. Reads the [`App`] and paints it; changes nothing but the scroll
//! position, which can only be clamped once the wrapped height is known.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::app::{App, ConfirmModal, Entry, Kind, LiveTaskState, Mode};
use super::changes::ChangesViewer;
use super::editor::ConfigEditor;
use super::login::{LoginWizard, Method, Step};
use super::palette::CommandPalette;
use super::picker::{self, ModelPicker, ModelRow};
use super::slash::CommandInfo;
use super::text::{approx_tokens, truncate, wrap};
use super::theme::Theme;
use crate::config::{CardStyle, Role, SurfaceMode, UiConfig, UiDensity};
use crate::runtime::{
    format_compact_tokens, format_live_cost, format_usd, is_subscription_provider, summarize,
};

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const MAX_INPUT_LINES: u16 = 6;
const MAX_POPUP_ROWS: usize = 8;

pub fn draw(frame: &mut Frame, app: &mut App) {
    let theme = Theme::resolve(&app.config.ui.theme);
    let ui_cfg = app.config.ui.clone();

    if ui_cfg.surface == SurfaceMode::Tinted {
        frame.render_widget(
            Block::new().style(theme.base_style(ui_cfg.surface)),
            frame.area(),
        );
    }

    let [header, body, status] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_header(frame, app, header, &theme);
    match &app.mode {
        Mode::Chat => draw_chat(frame, app, body, &theme, &ui_cfg),
        Mode::Login(wizard) => draw_login(frame, wizard, body, &theme, &ui_cfg),
        Mode::ModelPicker(picker) => draw_picker(frame, picker, body, &theme, &ui_cfg),
        Mode::Editor(editor) => draw_editor(frame, editor, body, &theme, &ui_cfg),
        Mode::Palette(palette) => {
            draw_palette(frame, palette, body, &theme, &ui_cfg);
        }
        Mode::Confirm(modal) => {
            draw_confirm(frame, modal, body, &theme, &ui_cfg);
        }
        Mode::Changes(viewer) => {
            draw_changes(frame, viewer, body, &theme, &ui_cfg);
        }
    }
    draw_status(frame, app, status, &theme);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let location = shorten_home(&app.ctx.cwd);
    let title = Line::from(vec![
        Span::styled(
            format!(" cwsh {} ", app.ctx.version),
            Style::new().fg(theme.accent_fg).bg(theme.accent).bold(),
        ),
        Span::styled(format!(" {location}"), theme.dim_style()),
    ]);

    // One chip per role, ok when its provider works, err when it does not.
    let mut chips = vec![Span::raw(" ")];
    let mut used = 1;
    let orchestrator = (
        if app.config.orchestrator.model.contains("opus") {
            "opus"
        } else {
            "orch"
        }
        .to_owned(),
        app.config.orchestrator.provider,
        app.config.orchestrator.model.clone(),
    );
    let roles = Role::ALL.into_iter().filter_map(|role| {
        let assignment = app.config.roles.get(&role)?;
        Some((
            short_role(role).to_owned(),
            assignment.provider,
            assignment.model.clone(),
        ))
    });
    for (name, provider, _model) in std::iter::once(orchestrator).chain(roles) {
        let color = if app.unavailable.contains_key(&provider) {
            theme.err
        } else {
            theme.ok
        };
        let chip = format!("{name} {provider}");
        let width = chip.width() + 3;
        if used + width > usize::from(area.width) {
            break;
        }
        used += width;
        chips.push(Span::styled("● ", Style::new().fg(color)));
        chips.push(Span::styled(chip, Style::new().fg(theme.text)));
        chips.push(Span::raw("  "));
    }

    frame.render_widget(Paragraph::new(vec![title, Line::from(chips)]), area);
}

fn short_role(role: Role) -> &'static str {
    match role {
        Role::Coder => "coder",
        Role::Architect => "architect",
        Role::BlenderScript => "blender",
        Role::QaTester => "qa",
        Role::LocalBg => "local",
    }
}

fn shorten_home(path: &std::path::Path) -> String {
    if let Some(home) = dirs::home_dir()
        && let Ok(rest) = path.strip_prefix(&home)
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

// --- chat ---------------------------------------------------------------

fn draw_chat(frame: &mut Frame, app: &mut App, body: Rect, theme: &Theme, ui_cfg: &UiConfig) {
    let show_rail =
        ui_cfg.show_rail && body.width >= 100 && (!app.live_tasks.is_empty() || app.busy.is_some());
    let chat_area = if show_rail {
        let [left, right] =
            Layout::horizontal([Constraint::Min(50), Constraint::Length(34)]).areas(body);
        draw_rail(frame, app, right, theme, ui_cfg);
        left
    } else {
        body
    };

    let input_lines = u16::try_from(app.input.lines().len())
        .unwrap_or(MAX_INPUT_LINES)
        .clamp(1, MAX_INPUT_LINES);
    let border_rows: u16 = if ui_cfg.card_style == CardStyle::Float {
        0
    } else {
        2
    };
    let [transcript, input] = Layout::vertical([
        Constraint::Min(1),
        Constraint::Length(input_lines + border_rows),
    ])
    .areas(chat_area);

    draw_transcript(frame, app, transcript, theme, ui_cfg.density);

    let busy = app.is_busy();
    let mut block = theme.input_block(ui_cfg.card_style, ui_cfg.surface, !busy);
    if ui_cfg.card_style != CardStyle::Float {
        block = block.title(Span::styled(
            if busy { " next goal " } else { " goal " },
            theme.dim_style(),
        ));
    }
    let inner = block.inner(input);
    frame.render_widget(block, input);
    frame.render_widget(&app.input, inner);

    let popup = app.completions();
    if !popup.is_empty() {
        draw_popup(frame, &popup, app.completion, input, theme, ui_cfg);
    }
}

fn draw_transcript(
    frame: &mut Frame,
    app: &mut App,
    area: Rect,
    theme: &Theme,
    density: UiDensity,
) {
    let width = usize::from(area.width).saturating_sub(1).max(8);
    let lines = transcript_lines(&app.transcript, width, theme, density);

    let height = usize::from(area.height);
    let hidden = lines.len().saturating_sub(height);
    app.scroll = app.scroll.min(hidden);
    let end = lines.len() - app.scroll;
    let start = end.saturating_sub(height);

    frame.render_widget(Paragraph::new(lines[start..end].to_vec()), area);
}

/// Wraps every entry to `width` and marks who said it.
fn transcript_lines(
    entries: &[Entry],
    width: usize,
    theme: &Theme,
    density: UiDensity,
) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for entry in entries {
        let (first, rest, style) = match entry.kind {
            Kind::User => ("❯ ", "  ", Style::new().fg(theme.user_badge).bold()),
            Kind::Assistant => ("◆ ", "  ", Style::new().fg(theme.assistant_badge).bold()),
            Kind::System => ("· ", "  ", theme.dim_style()),
            Kind::Error => ("✗ ", "  ", Style::new().fg(theme.err)),
            Kind::Progress => ("  ↳ ", "    ", theme.dim_style()),
        };
        if density == UiDensity::Comfortable
            && !lines.is_empty()
            && matches!(entry.kind, Kind::User | Kind::Assistant)
        {
            lines.push(Line::default());
        }

        let body_style = match entry.kind {
            Kind::Progress | Kind::System => theme.dim_style(),
            Kind::Error => Style::new().fg(theme.err),
            _ => Style::new().fg(theme.text),
        };
        let available = width.saturating_sub(first.width()).max(4);
        for (index, text) in wrap(&entry.text, available).into_iter().enumerate() {
            let prefix = if index == 0 { first } else { rest };
            lines.push(Line::from(vec![
                Span::styled(prefix, style),
                Span::styled(text, body_style),
            ]));
        }
    }
    lines
}

fn draw_popup(
    frame: &mut Frame,
    commands: &[&CommandInfo],
    selected: usize,
    input: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let rows = commands.len().min(MAX_POPUP_ROWS);
    let height = u16::try_from(rows).unwrap_or(0) + 2;
    if input.y < height {
        return;
    }
    let area = Rect {
        x: input.x,
        y: input.y - height,
        width: input.width.min(76),
        height,
    };

    let selected = selected.min(commands.len() - 1);
    let start = (selected + 1).saturating_sub(rows);
    let lines: Vec<Line> = commands[start..start + rows]
        .iter()
        .enumerate()
        .map(|(offset, command)| {
            let is_selected = start + offset == selected;
            let style = if is_selected {
                Style::new().fg(theme.accent_fg).bg(theme.accent)
            } else {
                theme.base_style(ui_cfg.surface)
            };
            Line::from(vec![
                Span::styled(
                    format!(" /{:<9}", command.name),
                    style.add_modifier(Modifier::BOLD),
                ),
                Span::styled(format!(" {}", command.summary), style),
            ])
        })
        .collect();

    frame.render_widget(Clear, area);
    let block = theme.panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border_muted);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(lines), inner);
}

// --- /login -------------------------------------------------------------

fn draw_login(
    frame: &mut Frame,
    wizard: &LoginWizard,
    body: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let height = match wizard.step() {
        Step::Provider => 12,
        Step::Method => 9,
        Step::Value => 11,
    };
    let area = centered(body, 76, height);
    frame.render_widget(Clear, area);
    let block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border)
        .title(" /login ");
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(block, area);

    match wizard.step() {
        Step::Provider => {
            let mut lines = vec![
                Line::from("Which provider do you want to connect?"),
                Line::default(),
            ];
            for (index, (id, state)) in wizard.rows().into_iter().enumerate() {
                let marker = if index == wizard.selected() {
                    "▸ "
                } else {
                    "  "
                };
                let style = if index == wizard.selected() {
                    Style::new().fg(theme.accent).bold()
                } else {
                    Style::new().fg(theme.text)
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{marker}{id:<10}"), style),
                    Span::styled(state, theme.dim_style()),
                ]));
            }
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Step::Method => {
            let option = |method: Method, text: &str| {
                let chosen = wizard.method() == method;
                Line::from(Span::styled(
                    format!("{}{text}", if chosen { "▸ " } else { "  " }),
                    if chosen {
                        Style::new().fg(theme.accent).bold()
                    } else {
                        Style::new().fg(theme.text)
                    },
                ))
            };
            let lines = vec![
                Line::from(format!(
                    "How should cwsh get the {} key?",
                    wizard.provider()
                )),
                Line::default(),
                option(
                    Method::Key,
                    "Paste it (saved in your config file, owner-only)",
                ),
                option(
                    Method::Env,
                    "Read it from an environment variable (nothing saved)",
                ),
            ];
            frame.render_widget(Paragraph::new(lines), inner);
        }
        Step::Value => {
            let prompt = wizard.prompt();
            let [text, field, message] = Layout::vertical([
                Constraint::Length(3),
                Constraint::Length(3),
                Constraint::Min(1),
            ])
            .areas(inner);
            frame.render_widget(
                Paragraph::new(vec![
                    Line::from(Span::styled(prompt.title, Style::new().bold())),
                    Line::from(Span::styled(prompt.hint, theme.dim_style())),
                ])
                .wrap(ratatui::widgets::Wrap { trim: true }),
                text,
            );
            let block = theme.panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border);
            let field_inner = block.inner(field);
            frame.render_widget(block, field);
            frame.render_widget(wizard.input(), field_inner);
            if let Some(error) = wizard.error() {
                frame.render_widget(
                    Paragraph::new(Span::styled(error, Style::new().fg(theme.err))),
                    message,
                );
            }
        }
    }
}

/// A line of a list: a marker, the text, and a dim note after it.
fn list_row(
    selected: bool,
    text: String,
    note: String,
    enabled: bool,
    theme: &Theme,
) -> Line<'static> {
    let marker = if selected { "▸ " } else { "  " };
    let style = match (selected, enabled) {
        (true, true) => Style::new().fg(theme.accent).bold(),
        (true, false) => Style::new().fg(theme.err),
        (false, true) => Style::new().fg(theme.text),
        (false, false) => theme.dim_style(),
    };
    Line::from(vec![
        Span::styled(format!("{marker}{text}"), style),
        Span::styled(note, theme.dim_style()),
    ])
}

fn draw_picker(
    frame: &mut Frame,
    picker: &ModelPicker,
    body: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let mut lines: Vec<Line> = Vec::new();
    let title = match picker.step() {
        picker::Step::Target => {
            lines.push(Line::from("What do you want to change?"));
            lines.push(Line::default());
            for (index, (target, assignment)) in picker.target_rows().into_iter().enumerate() {
                lines.push(list_row(
                    index == picker.selected(),
                    format!("{:<15}", target.label()),
                    format!("{}/{}", assignment.provider, assignment.model),
                    true,
                    theme,
                ));
            }
            " /model "
        }
        picker::Step::Provider => {
            lines.push(Line::from(format!(
                "Which provider serves the {}?",
                picker.target().label()
            )));
            lines.push(Line::default());
            for (index, row) in picker.provider_rows().iter().enumerate() {
                let note = match (&row.problem, row.current) {
                    (Some(problem), _) => problem.clone(),
                    (None, true) => "current".to_owned(),
                    (None, false) => String::new(),
                };
                lines.push(list_row(
                    index == picker.selected(),
                    format!("{:<13}", row.id),
                    note,
                    row.problem.is_none(),
                    theme,
                ));
            }
            " /model · provider "
        }
        picker::Step::Model | picker::Step::Custom => {
            lines.push(Line::from(format!(
                "Which model for the {} on {}?",
                picker.target().label(),
                picker.chosen_provider()
            )));
            lines.push(Line::default());
            for (index, row) in picker.model_rows().iter().enumerate() {
                let (text, note) = match row {
                    ModelRow::Model { name, current } => (
                        name.clone(),
                        if *current { "current" } else { "" }.to_owned(),
                    ),
                    ModelRow::Other => ("Type another name…".to_owned(), String::new()),
                };
                lines.push(list_row(
                    index == picker.selected(),
                    text,
                    note,
                    true,
                    theme,
                ));
            }
            lines.push(Line::default());
            if picker.step() == picker::Step::Custom {
                lines.push(Line::from("Model name:"));
                lines.push(Line::from(picker.input().lines().concat()));
            } else {
                lines.push(Line::from(Span::styled(
                    "Names are suggestions: cwsh cannot check them against your account.",
                    theme.dim_style(),
                )));
            }
            " /model · model "
        }
    };
    if let Some(error) = picker.error() {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            error.to_owned(),
            Style::new().fg(theme.err),
        )));
    }

    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(2);
    let area = centered(body, 76, height);
    frame.render_widget(Clear, area);
    let block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border)
        .title(title);
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(lines), inner);
}

fn centered(area: Rect, width: u16, height: u16) -> Rect {
    let width = width.min(area.width);
    let height = height.min(area.height);
    Rect {
        x: area.x + (area.width - width) / 2,
        y: area.y + (area.height - height) / 2,
        width,
        height,
    }
}

// --- /config edit -------------------------------------------------------

fn draw_editor(
    frame: &mut Frame,
    editor: &ConfigEditor,
    body: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let error = editor.error().map(|message| {
        let wrapped = wrap(message, usize::from(body.width).saturating_sub(4));
        let shown: Vec<String> = wrapped.iter().take(7).cloned().collect();
        let cut = wrapped.len() > shown.len();
        (shown, cut)
    });
    let error_height = error.as_ref().map_or(0, |(lines, cut)| {
        u16::try_from(lines.len() + usize::from(*cut)).unwrap_or(8) + 2
    });
    let [editor_area, error_area] =
        Layout::vertical([Constraint::Min(3), Constraint::Length(error_height)]).areas(body);

    let title = format!(" /config edit  {} ", shorten_home(editor.path()));
    let block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border)
        .title(title);
    let inner = block.inner(editor_area);
    frame.render_widget(block, editor_area);
    frame.render_widget(editor.textarea(), inner);

    if let Some((lines, cut)) = error {
        let mut text: Vec<Line> = lines
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.err))))
            .collect();
        if cut {
            text.push(Line::from(Span::styled("…", theme.dim_style())));
        }
        let block = theme
            .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.err)
            .title(if editor.is_load_problem() {
                " your config did not load: fix it, then press Ctrl+S "
            } else {
                " not saved: fix this first "
            });
        let inner = block.inner(error_area);
        frame.render_widget(block, error_area);
        frame.render_widget(Paragraph::new(text), inner);
    }
}

// --- /palette (Ctrl+P) --------------------------------------------------

fn draw_palette(
    frame: &mut Frame,
    palette: &CommandPalette,
    body: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let items = palette.visible_items();
    let max_rows = usize::from(body.height.saturating_sub(7)).clamp(1, 12);
    let area = centered(body, 76, u16::try_from(max_rows + 6).unwrap_or(18));
    frame.render_widget(Clear, area);
    let block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border)
        .title(" Command Palette (Ctrl+P) ");
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(block, area);
    if inner.height < 3 || inner.width < 6 {
        return;
    }

    let [search_area, list_area, footer_area] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(1),
        Constraint::Length(1),
    ])
    .areas(inner);

    let search_line = if palette.query().is_empty() {
        Line::from(vec![
            Span::styled("> ", Style::new().fg(theme.accent).bold()),
            Span::styled(
                "Type to filter commands, themes, or profiles...",
                theme.dim_style(),
            ),
        ])
    } else {
        Line::from(vec![
            Span::styled("> ", Style::new().fg(theme.accent).bold()),
            Span::styled(palette.query().to_owned(), Style::new().fg(theme.text)),
        ])
    };
    frame.render_widget(Paragraph::new(search_line), search_area);

    if items.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("No matching commands.", theme.dim_style())),
            list_area,
        );
        return;
    }

    let selected = palette.selected().min(items.len() - 1);
    let list_height = usize::from(list_area.height);
    let mut rows: Vec<Line> = Vec::new();
    let mut item_to_row: Vec<usize> = Vec::with_capacity(items.len());
    let mut last_group = "";
    for (idx, item) in items.iter().enumerate() {
        if item.group != last_group {
            last_group = item.group;
            rows.push(Line::from(Span::styled(
                format!("  {}", item.group),
                theme.dim_style().add_modifier(Modifier::BOLD),
            )));
        }
        item_to_row.push(rows.len());
        let is_selected = idx == selected;
        let style = if is_selected {
            Style::new().fg(theme.accent_fg).bg(theme.accent).bold()
        } else {
            Style::new().fg(theme.text)
        };
        let marker = if is_selected { "▸ " } else { "  " };
        let cmd_style = if is_selected {
            style
        } else {
            theme.dim_style()
        };
        rows.push(Line::from(vec![
            Span::styled(format!("{marker}{:<34}", truncate(&item.label, 33)), style),
            Span::styled(format!(" {}", item.command), cmd_style),
        ]));
    }

    let selected_row = item_to_row[selected];
    let start = if selected_row >= list_height {
        selected_row + 1 - list_height
    } else {
        0
    };
    let end = (start + list_height).min(rows.len());
    frame.render_widget(Paragraph::new(rows[start..end].to_vec()), list_area);

    let desc = truncate(&items[selected].description, usize::from(footer_area.width));
    frame.render_widget(
        Paragraph::new(Span::styled(desc, theme.dim_style())),
        footer_area,
    );
}

// --- confirmation modal -------------------------------------------------

fn draw_confirm(
    frame: &mut Frame,
    modal: &ConfirmModal,
    body: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let wrapped = wrap(
        &modal.reason,
        usize::from(body.width.min(72)).saturating_sub(4).max(8),
    );
    let height = u16::try_from(wrapped.len()).unwrap_or(4).clamp(1, 8) + 6;
    let area = centered(body, 74, height);
    frame.render_widget(Clear, area);
    let block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.warn)
        .title(" Confirmation required ");
    let inner = block.inner(area).inner(ratatui::layout::Margin::new(1, 0));
    frame.render_widget(block, area);
    if inner.height < 3 || inner.width < 6 {
        return;
    }

    let mut lines: Vec<Line> = wrapped
        .into_iter()
        .map(|line| Line::from(Span::styled(line, Style::new().fg(theme.text))))
        .collect();
    lines.push(Line::default());
    lines.push(Line::from(Span::styled(
        format!("Mode: {}", modal.mode),
        theme.dim_style(),
    )));
    lines.push(Line::default());

    let allow_style = if modal.allow_selected {
        Style::new().fg(theme.accent_fg).bg(theme.accent).bold()
    } else {
        Style::new().fg(theme.text)
    };
    let cancel_style = if !modal.allow_selected {
        Style::new().fg(theme.accent_fg).bg(theme.warn).bold()
    } else {
        Style::new().fg(theme.text)
    };
    lines.push(Line::from(vec![
        Span::styled(" [ Allow once ] ", allow_style),
        Span::raw("   "),
        Span::styled(" [ Cancel ] ", cancel_style),
    ]));

    frame.render_widget(Paragraph::new(lines), inner);
}

// --- activity rail & /changes -------------------------------------------

fn draw_rail(frame: &mut Frame, app: &App, area: Rect, theme: &Theme, ui_cfg: &UiConfig) {
    let block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border_muted)
        .title(" Activity ");
    let inner = block.inner(area);
    frame.render_widget(block, area);
    if inner.height == 0 || inner.width < 4 {
        return;
    }

    let mut lines: Vec<Line> = Vec::new();
    let max_w = usize::from(inner.width);
    if let Some(phase) = &app.phase_label {
        let icon = if app.is_busy() {
            SPINNER[app.spinner % SPINNER.len()]
        } else {
            "•"
        };
        lines.push(Line::from(Span::styled(
            truncate(&format!("{icon} {phase}"), max_w),
            Style::new().fg(theme.warn).bold(),
        )));
        lines.push(Line::default());
    } else if let Some(busy) = &app.busy {
        let icon = SPINNER[app.spinner % SPINNER.len()];
        lines.push(Line::from(Span::styled(
            truncate(&format!("{icon} {}", busy.label), max_w),
            Style::new().fg(theme.warn).bold(),
        )));
        lines.push(Line::default());
    }

    if app.live_tasks.is_empty() {
        lines.push(Line::from(Span::styled(
            "Waiting for plan...",
            theme.dim_style(),
        )));
    } else {
        for task in &app.live_tasks {
            let (icon, color) = match task.state {
                LiveTaskState::Pending => ("○", theme.dim),
                LiveTaskState::Running => (SPINNER[app.spinner % SPINNER.len()], theme.warn),
                LiveTaskState::Done => ("✓", theme.ok),
                LiveTaskState::Failed => ("✗", theme.err),
            };
            let role = short_role(task.role);
            let header = format!("{icon} [{role}] {}", task.id);
            lines.push(Line::from(Span::styled(
                truncate(&header, max_w),
                Style::new().fg(color).bold(),
            )));
            if !task.instruction.is_empty() {
                lines.push(Line::from(Span::styled(
                    format!("  {}", truncate(&task.instruction, max_w.saturating_sub(2))),
                    theme.dim_style(),
                )));
            }
        }
    }

    let totals = summarize(&app.usage);
    let (tasks_area, usage_area) = if inner.height >= 10 {
        let active_providers = app.usage.values().filter(|u| u.calls > 0).count().min(3);
        let usage_rows = if totals.calls == 0 {
            2u16
        } else {
            3u16 + u16::try_from(active_providers).unwrap_or(3)
        };
        let [top, bottom] =
            Layout::vertical([Constraint::Min(3), Constraint::Length(usage_rows)]).areas(inner);
        (top, Some(bottom))
    } else {
        (inner, None)
    };

    frame.render_widget(Paragraph::new(lines), tasks_area);

    if let Some(usage_rect) = usage_area {
        let mut usage_lines: Vec<Line> = Vec::new();
        usage_lines.push(Line::from(Span::styled(
            truncate("── Usage (live) ──", max_w),
            Style::new().fg(theme.accent).bold(),
        )));
        if totals.calls == 0 {
            usage_lines.push(Line::from(Span::styled(
                truncate("No calls yet", max_w),
                theme.dim_style(),
            )));
        } else {
            let tok_line = format!(
                "Calls: {}  Tok: {} in / {} out",
                totals.calls,
                format_compact_tokens(totals.input_tokens),
                format_compact_tokens(totals.output_tokens)
            );
            usage_lines.push(Line::from(Span::styled(
                truncate(&tok_line, max_w),
                theme.dim_style(),
            )));
            let cost_color = if totals.api_cost_micro_usd >= 1_000_000 {
                theme.warn
            } else {
                theme.ok
            };
            usage_lines.push(Line::from(Span::styled(
                truncate(&format!("Cost: {}", format_live_cost(&totals)), max_w),
                Style::new().fg(cost_color).bold(),
            )));
            for (&id, entry) in app.usage.iter().filter(|(_, u)| u.calls > 0).take(3) {
                let cost = entry.effective_cost_micro_usd();
                let cost_str = if is_subscription_provider(id) {
                    format!("{}(sub)", format_usd(cost))
                } else {
                    format_usd(cost)
                };
                let row = format!(
                    "  {}  {}  {}",
                    id,
                    format_compact_tokens(entry.input_tokens.saturating_add(entry.output_tokens)),
                    cost_str
                );
                usage_lines.push(Line::from(Span::styled(
                    truncate(&row, max_w),
                    theme.dim_style(),
                )));
            }
        }
        frame.render_widget(Paragraph::new(usage_lines), usage_rect);
    }
}

fn draw_changes(
    frame: &mut Frame,
    viewer: &ChangesViewer,
    body: Rect,
    theme: &Theme,
    ui_cfg: &UiConfig,
) {
    let [list_area, diff_area] = if body.width < 60 {
        Layout::vertical([Constraint::Percentage(35), Constraint::Percentage(65)]).areas(body)
    } else {
        Layout::horizontal([Constraint::Percentage(34), Constraint::Percentage(66)]).areas(body)
    };

    let list_block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border)
        .title(" Git Changes (Alt+G) ");
    let list_inner = list_block.inner(list_area);
    frame.render_widget(list_block, list_area);

    if viewer.loading {
        frame.render_widget(
            Paragraph::new(Span::styled("Loading git status...", theme.dim_style())),
            list_inner,
        );
    } else if let Some(err) = &viewer.error {
        frame.render_widget(
            Paragraph::new(Span::styled(err.clone(), Style::new().fg(theme.err)))
                .wrap(ratatui::widgets::Wrap { trim: true }),
            list_inner,
        );
    } else if viewer.entries.is_empty() {
        frame.render_widget(
            Paragraph::new(Span::styled("Working tree is clean.", theme.dim_style())),
            list_inner,
        );
    } else {
        let height = usize::from(list_inner.height);
        let selected = viewer.selected.min(viewer.entries.len() - 1);
        let start = if selected >= height && height > 0 {
            selected + 1 - height
        } else {
            0
        };
        let end = (start + height).min(viewer.entries.len());
        let max_w = usize::from(list_inner.width);
        let rows: Vec<Line> = viewer.entries[start..end]
            .iter()
            .enumerate()
            .map(|(offset, entry)| {
                let is_selected = start + offset == selected;
                let badge_color = if entry.untracked || entry.status == "A" {
                    theme.ok
                } else if entry.status == "D" {
                    theme.err
                } else {
                    theme.warn
                };
                if is_selected {
                    let style = Style::new().fg(theme.accent_fg).bg(theme.accent).bold();
                    Line::from(Span::styled(
                        truncate(&format!("▸ {:<2} {}", entry.status, entry.path), max_w),
                        style,
                    ))
                } else {
                    Line::from(vec![
                        Span::styled(
                            format!("  {:<2} ", entry.status),
                            Style::new().fg(badge_color),
                        ),
                        Span::styled(
                            truncate(&entry.path, max_w.saturating_sub(5)),
                            Style::new().fg(theme.text),
                        ),
                    ])
                }
            })
            .collect();
        frame.render_widget(Paragraph::new(rows), list_inner);
    }

    let diff_title = viewer
        .diff_path
        .as_deref()
        .map_or_else(|| " Diff ".to_owned(), |p| format!(" {p} "));
    let diff_block = theme
        .panel_block(ui_cfg.card_style, ui_cfg.surface, theme.border_muted)
        .title(diff_title);
    let diff_inner = diff_block.inner(diff_area);
    frame.render_widget(diff_block, diff_area);

    if !viewer.diff_lines.is_empty() && diff_inner.height > 0 {
        let height = usize::from(diff_inner.height);
        let start = viewer
            .diff_scroll
            .min(viewer.diff_lines.len().saturating_sub(1));
        let end = (start + height).min(viewer.diff_lines.len());
        let max_w = usize::from(diff_inner.width);
        let lines: Vec<Line> = viewer.diff_lines[start..end]
            .iter()
            .map(|line| {
                let style = if line.starts_with("+++")
                    || line.starts_with("---")
                    || line.starts_with("diff ")
                    || line.starts_with("index ")
                {
                    theme.dim_style()
                } else if line.starts_with("@@") {
                    Style::new().fg(theme.accent).bold()
                } else if line.starts_with('+') {
                    Style::new().fg(theme.ok)
                } else if line.starts_with('-') {
                    Style::new().fg(theme.err)
                } else {
                    Style::new().fg(theme.text)
                };
                Line::from(Span::styled(truncate(line, max_w), style))
            })
            .collect();
        frame.render_widget(Paragraph::new(lines), diff_inner);
    }
}

// --- status line ----------------------------------------------------------

fn draw_status(frame: &mut Frame, app: &App, area: Rect, theme: &Theme) {
    let left = match &app.mode {
        Mode::Chat => match &app.busy {
            Some(busy) => Line::from(Span::styled(
                format!(
                    " {} {} ({}s)  Ctrl+C cancels",
                    SPINNER[app.spinner % SPINNER.len()],
                    truncate(&busy.label, usize::from(area.width).saturating_sub(30)),
                    busy.since.elapsed().as_secs()
                ),
                Style::new().fg(theme.warn),
            )),
            None if app.scroll > 0 => Line::from(Span::styled(
                format!(" scrolled up {} lines  PgDn or Esc to return", app.scroll),
                Style::new().fg(theme.warn),
            )),
            None => Line::from(Span::styled(
                " Enter send  Ctrl+P palette  Alt+G changes  / commands  PgUp/PgDn scroll",
                theme.dim_style(),
            )),
        },
        Mode::Login(wizard) => Line::from(Span::styled(
            match wizard.step() {
                Step::Value => " Enter save  Esc back  Ctrl+C cancel",
                _ => " Up/Down choose  Enter select  Esc back  Ctrl+C cancel",
            },
            theme.dim_style(),
        )),
        Mode::ModelPicker(picker) => Line::from(Span::styled(
            match picker.step() {
                picker::Step::Custom => " Enter confirm  Esc back  Ctrl+C cancel",
                _ => " Up/Down choose  Enter select  Esc back  Ctrl+C cancel",
            },
            theme.dim_style(),
        )),
        Mode::Editor(editor) => {
            if editor.is_saving() {
                Line::from(Span::styled(" Saving...", Style::new().fg(theme.warn)))
            } else if let Some(notice) = editor.notice() {
                Line::from(Span::styled(
                    format!(" {notice}"),
                    Style::new().fg(theme.warn),
                ))
            } else {
                Line::from(Span::styled(
                    " Ctrl+S validate and save  Esc close  Ctrl+U undo  Ctrl+R redo",
                    theme.dim_style(),
                ))
            }
        }
        Mode::Palette(_) => Line::from(Span::styled(
            " Type to filter  Up/Down choose  Enter run  Esc close",
            theme.dim_style(),
        )),
        Mode::Confirm(_) => Line::from(Span::styled(
            " Left/Right or y/n choose  Enter confirm  Esc cancel",
            theme.dim_style(),
        )),
        Mode::Changes(_) => Line::from(Span::styled(
            " Up/Down files  PgUp/PgDn scroll diff  r refresh  Esc close",
            theme.dim_style(),
        )),
    };
    frame.render_widget(Paragraph::new(left), area);

    if matches!(app.mode, Mode::Chat) {
        let mut right = format!(
            "MODE:{}  PERM:{}",
            app.interaction_mode, app.permission_mode
        );
        if !app.attachments.is_empty() {
            right.push_str(&format!("  ATTACH:{}", app.attachments.len()));
        }
        let mut spans = vec![Span::styled(format!("{right} "), theme.dim_style())];
        let totals = summarize(&app.usage);
        if totals.calls > 0 && area.width >= 72 {
            let pill_color = if totals.api_cost_micro_usd >= 1_000_000 {
                theme.warn
            } else {
                theme.accent
            };
            let pill = format!(
                " tok:{} {} ",
                format_compact_tokens(totals.total_tokens()),
                format_live_cost(&totals)
            );
            spans.push(Span::styled(pill, Style::new().fg(pill_color)));
        }
        if !app.conversation.is_empty() {
            let (gauge, pct) = format_ctx_gauge(
                app.context_tokens(),
                approx_tokens(app.history_budget_chars("")),
            );
            let gauge_color = if pct >= 85 {
                theme.err
            } else if pct >= 60 {
                theme.warn
            } else {
                theme.dim
            };
            spans.push(Span::styled(
                format!(" {gauge} "),
                Style::new().fg(gauge_color),
            ));
        }
        frame.render_widget(
            Paragraph::new(Line::from(spans)).alignment(Alignment::Right),
            area,
        );
    }
}

pub(super) fn format_ctx_gauge(used: usize, budget: usize) -> (String, u8) {
    let pct_usize = used
        .saturating_mul(100)
        .checked_div(budget)
        .unwrap_or(0)
        .min(100);
    let pct = u8::try_from(pct_usize).unwrap_or(100);
    let filled = ((usize::from(pct) * 8) + 50) / 100;
    let filled = filled.min(8);
    let bar = format!("{}{}", "█".repeat(filled), "░".repeat(8 - filled));
    (format!("ctx [{bar}] {pct}%"), pct)
}

#[cfg(test)]
pub(super) fn screen_text(buffer: &ratatui::buffer::Buffer) -> String {
    let area = buffer.area;
    (area.top()..area.bottom())
        .map(|y| {
            (area.left()..area.right())
                .map(|x| buffer[(x, y)].symbol())
                .collect::<String>()
                .trim_end()
                .to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}
