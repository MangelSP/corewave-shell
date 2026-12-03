//! Drawing. Reads the [`App`] and paints it; changes nothing but the scroll
//! position, which can only be clamped once the wrapped height is known.

use ratatui::Frame;
use ratatui::layout::{Alignment, Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Clear, Paragraph};
use unicode_width::UnicodeWidthStr;

use super::app::{App, Entry, Kind, Mode};
use super::editor::ConfigEditor;
use super::login::{LoginWizard, Method, Step};
use super::picker::{self, ModelPicker, ModelRow};
use super::slash::CommandInfo;
use super::text::{approx_tokens, truncate, wrap};
use crate::config::Role;

const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];
const MAX_INPUT_LINES: u16 = 6;
const MAX_POPUP_ROWS: usize = 8;

const DIM: Style = Style::new().fg(Color::DarkGray);

pub fn draw(frame: &mut Frame, app: &mut App) {
    let [header, body, status] = Layout::vertical([
        Constraint::Length(2),
        Constraint::Min(3),
        Constraint::Length(1),
    ])
    .areas(frame.area());

    draw_header(frame, app, header);
    match &app.mode {
        Mode::Chat => draw_chat(frame, app, body),
        Mode::Login(wizard) => draw_login(frame, wizard, body),
        Mode::ModelPicker(picker) => draw_picker(frame, picker, body),
        Mode::Editor(editor) => draw_editor(frame, editor, body),
    }
    draw_status(frame, app, status);
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let location = shorten_home(&app.ctx.cwd);
    let title = Line::from(vec![
        Span::styled(
            format!(" cwsh {} ", app.ctx.version),
            Style::new().fg(Color::Black).bg(Color::Cyan).bold(),
        ),
        Span::styled(format!(" {location}"), DIM),
    ]);

    // One chip per role, green when its provider works, red when it does not.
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
            Color::Red
        } else {
            Color::Green
        };
        let chip = format!("{name} {provider}");
        let width = chip.width() + 3;
        if used + width > usize::from(area.width) {
            break;
        }
        used += width;
        chips.push(Span::styled("● ", Style::new().fg(color)));
        chips.push(Span::raw(chip));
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

fn draw_chat(frame: &mut Frame, app: &mut App, body: Rect) {
    let input_lines = u16::try_from(app.input.lines().len())
        .unwrap_or(MAX_INPUT_LINES)
        .clamp(1, MAX_INPUT_LINES);
    let [transcript, input] =
        Layout::vertical([Constraint::Min(1), Constraint::Length(input_lines + 2)]).areas(body);

    draw_transcript(frame, app, transcript);

    let busy = app.is_busy();
    let block = Block::bordered()
        .border_style(Style::new().fg(if busy { Color::DarkGray } else { Color::Cyan }))
        .title(Span::styled(
            if busy { " next goal " } else { " goal " },
            DIM,
        ));
    let inner = block.inner(input);
    frame.render_widget(block, input);
    frame.render_widget(&app.input, inner);

    let popup = app.completions();
    if !popup.is_empty() {
        draw_popup(frame, &popup, app.completion, input);
    }
}

fn draw_transcript(frame: &mut Frame, app: &mut App, area: Rect) {
    let width = usize::from(area.width).saturating_sub(1).max(8);
    let lines = transcript_lines(&app.transcript, width);

    let height = usize::from(area.height);
    let hidden = lines.len().saturating_sub(height);
    app.scroll = app.scroll.min(hidden);
    let end = lines.len() - app.scroll;
    let start = end.saturating_sub(height);

    frame.render_widget(Paragraph::new(lines[start..end].to_vec()), area);
}

/// Wraps every entry to `width` and marks who said it.
fn transcript_lines(entries: &[Entry], width: usize) -> Vec<Line<'static>> {
    let mut lines = Vec::new();
    for entry in entries {
        let (first, rest, style) = match entry.kind {
            Kind::User => ("❯ ", "  ", Style::new().fg(Color::Cyan).bold()),
            Kind::Assistant => ("◆ ", "  ", Style::new().fg(Color::Magenta).bold()),
            Kind::System => ("· ", "  ", DIM),
            Kind::Error => ("✗ ", "  ", Style::new().fg(Color::Red)),
            Kind::Progress => ("  ↳ ", "    ", DIM),
        };
        if !lines.is_empty() && matches!(entry.kind, Kind::User | Kind::Assistant) {
            lines.push(Line::default());
        }

        let body_style = match entry.kind {
            Kind::Progress | Kind::System => DIM,
            Kind::Error => Style::new().fg(Color::Red),
            _ => Style::default(),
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

fn draw_popup(frame: &mut Frame, commands: &[&CommandInfo], selected: usize, input: Rect) {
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
                Style::new().fg(Color::Black).bg(Color::Cyan)
            } else {
                Style::default()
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
    let block = Block::bordered().border_style(DIM);
    let inner = block.inner(area);
    frame.render_widget(block, area);
    frame.render_widget(Paragraph::new(lines), inner);
}

// --- /login -------------------------------------------------------------

fn draw_login(frame: &mut Frame, wizard: &LoginWizard, body: Rect) {
    let height = match wizard.step() {
        Step::Provider => 12,
        Step::Method => 9,
        Step::Value => 11,
    };
    let area = centered(body, 76, height);
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .border_style(Style::new().fg(Color::Cyan))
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
                    Style::new().fg(Color::Cyan).bold()
                } else {
                    Style::default()
                };
                lines.push(Line::from(vec![
                    Span::styled(format!("{marker}{id:<10}"), style),
                    Span::styled(state, DIM),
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
                        Style::new().fg(Color::Cyan).bold()
                    } else {
                        Style::default()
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
                    Line::from(Span::styled(prompt.hint, DIM)),
                ])
                .wrap(ratatui::widgets::Wrap { trim: true }),
                text,
            );
            let block = Block::bordered().border_style(Style::new().fg(Color::Cyan));
            let field_inner = block.inner(field);
            frame.render_widget(block, field);
            frame.render_widget(wizard.input(), field_inner);
            if let Some(error) = wizard.error() {
                frame.render_widget(
                    Paragraph::new(Span::styled(error, Style::new().fg(Color::Red))),
                    message,
                );
            }
        }
    }
}

/// A `width` x `height` rectangle in the middle of `area`, shrunk to fit.
/// A line of a list: a marker, the text, and a dim note after it.
fn list_row(selected: bool, text: String, note: String, enabled: bool) -> Line<'static> {
    let marker = if selected { "▸ " } else { "  " };
    let style = match (selected, enabled) {
        (true, true) => Style::new().fg(Color::Cyan).bold(),
        (true, false) => Style::new().fg(Color::Red),
        (false, true) => Style::default(),
        (false, false) => DIM,
    };
    Line::from(vec![
        Span::styled(format!("{marker}{text}"), style),
        Span::styled(note, DIM),
    ])
}

fn draw_picker(frame: &mut Frame, picker: &ModelPicker, body: Rect) {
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
                lines.push(list_row(index == picker.selected(), text, note, true));
            }
            lines.push(Line::default());
            if picker.step() == picker::Step::Custom {
                lines.push(Line::from("Model name:"));
                lines.push(Line::from(picker.input().lines().concat()));
            } else {
                lines.push(Line::from(Span::styled(
                    "Names are suggestions: cwsh cannot check them against your account.",
                    DIM,
                )));
            }
            " /model · model "
        }
    };
    if let Some(error) = picker.error() {
        lines.push(Line::default());
        lines.push(Line::from(Span::styled(
            error.to_owned(),
            Style::new().fg(Color::Red),
        )));
    }

    let height = u16::try_from(lines.len())
        .unwrap_or(u16::MAX)
        .saturating_add(2);
    let area = centered(body, 76, height);
    frame.render_widget(Clear, area);
    let block = Block::bordered()
        .border_style(Style::new().fg(Color::Cyan))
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

fn draw_editor(frame: &mut Frame, editor: &ConfigEditor, body: Rect) {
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
    let block = Block::bordered()
        .border_style(Style::new().fg(Color::Cyan))
        .title(title);
    let inner = block.inner(editor_area);
    frame.render_widget(block, editor_area);
    frame.render_widget(editor.textarea(), inner);

    if let Some((lines, cut)) = error {
        let mut text: Vec<Line> = lines
            .into_iter()
            .map(|line| Line::from(Span::styled(line, Style::new().fg(Color::Red))))
            .collect();
        if cut {
            text.push(Line::from(Span::styled("…", DIM)));
        }
        let block = Block::bordered()
            .border_style(Style::new().fg(Color::Red))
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

// --- status line ----------------------------------------------------------

fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let left = match &app.mode {
        Mode::Chat => match &app.busy {
            Some(busy) => Line::from(Span::styled(
                format!(
                    " {} {} ({}s)  Ctrl+C cancels",
                    SPINNER[app.spinner % SPINNER.len()],
                    truncate(&busy.label, usize::from(area.width).saturating_sub(30)),
                    busy.since.elapsed().as_secs()
                ),
                Style::new().fg(Color::Yellow),
            )),
            None if app.scroll > 0 => Line::from(Span::styled(
                format!(" scrolled up {} lines  PgDn or Esc to return", app.scroll),
                Style::new().fg(Color::Yellow),
            )),
            None => Line::from(Span::styled(
                " Enter send  Ctrl+J new line  / commands  PgUp/PgDn scroll",
                DIM,
            )),
        },
        Mode::Login(wizard) => Line::from(Span::styled(
            match wizard.step() {
                Step::Value => " Enter save  Esc back  Ctrl+C cancel",
                _ => " Up/Down choose  Enter select  Esc back  Ctrl+C cancel",
            },
            DIM,
        )),
        Mode::ModelPicker(picker) => Line::from(Span::styled(
            match picker.step() {
                picker::Step::Custom => " Enter confirm  Esc back  Ctrl+C cancel",
                _ => " Up/Down choose  Enter select  Esc back  Ctrl+C cancel",
            },
            DIM,
        )),
        Mode::Editor(editor) => {
            if editor.is_saving() {
                Line::from(Span::styled(" Saving...", Style::new().fg(Color::Yellow)))
            } else if let Some(notice) = editor.notice() {
                Line::from(Span::styled(
                    format!(" {notice}"),
                    Style::new().fg(Color::Yellow),
                ))
            } else {
                Line::from(Span::styled(
                    " Ctrl+S validate and save  Esc close  Ctrl+U undo  Ctrl+R redo",
                    DIM,
                ))
            }
        }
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
        right.push(' ');
        if !app.conversation.is_empty() {
            right = format!(
                "{right} context ~{} / {} tokens ",
                app.context_tokens(),
                approx_tokens(app.history_budget_chars(""))
            );
        }
        frame.render_widget(
            Paragraph::new(Span::styled(right, DIM)).alignment(Alignment::Right),
            area,
        );
    }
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
