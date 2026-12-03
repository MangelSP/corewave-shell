# Comparative Architecture Audit: `gentle-shell` vs `corewave-shell` (`cwsh`)

> **Date:** 2026-12-03  
> **Baseline:** `corewave-shell` `main` @ `a681fa8` (438 passing tests, Rust edition 2024, `unsafe_code = "forbid"`) vs `Gentleman-Programming/gentle-shell` `main` (TypeScript, Pi-native, ~3.1k stars)  
> **Scope:** Read-only architectural comparison and **Feature 5.4 (CoreWave Workspace Experience)** evaluation. No code modified, no dependencies added.

---

## 1. Executive Summary & Verified Real State

### 1.1 `corewave-shell` (`cwsh`) — Real State Today

`cwsh` is a compiled, zero-`unsafe` Rust binary with a lean 14-crate runtime tree (`ratatui`, `ratatui-textarea`, `tokio`, `reqwest` with `rustls`, `clap`, `serde`, `toml_edit`, `dirs`, `thiserror`, `anyhow`, `async-trait`, `unicode-width`):

- **TEA TUI (`src/shell/`)**: Pure state machine (`App::update(Msg) -> Vec<Effect>`) in `app.rs`, async I/O in `runner.rs`, rendering in `ui.rs`, slash command parser/popup in `slash.rs`, `/login` wizard, `/model` 3-step picker (`picker.rs`), and embedded `/config edit` (`editor.rs`).
- **Multi-Provider Runtime (`src/providers/`, `src/runtime/`)**: HTTP (`anthropic`, `openai_compat` for DeepSeek/OpenAI/Gemini/Ollama), headless CLI agents (`claude_code`, `junie_cli`, `antigravity` with workspace editing), TypeSafe AI Jev (`typesafe.rs` System One decision client), per-provider semaphores, per-workspace mutexes (`locks.rs`), per-model context budgeting (`context.rs`), failover chains (`run_role`), and token counters (`usage.rs`).
- **Orchestrator (`src/orchestrator/`)**: Plan -> parallel execute -> validate/rework (`MAX_REVISIONS = 1`), `[workspace]` vs `[text-only]` role capability tagging in `prompts.rs`, `<result>` untrusted-data framing, and mode-aware `run_mode()`.
- **Feature 5.3 (`src/policy/`)**: Orthogonal `InteractionMode` (`chat`, `research`, `plan`, `execute`, `auto`) and `PermissionMode` (`ask`, `auto`, `plan`, `skip`) with non-escalation invariant + Jev/heuristic intent classifier.
- **Feature 5.2 (`src/media/`)**: Session-scoped `MediaStore`, magic-byte detection (`detect.rs`), path-traversal/symlink/secret guards (`security.rs`), document/OCR (`TesseractOcr`)/video (`FfmpegVideo`)/folder/clipboard engines, provider capability matrix, and read-only `/media setup` analyzer.
- **Extensions (`src/skills/`, `src/mods/`, `src/discovery.rs`)**: Markdown+frontmatter skills & mods, read-only tool discovery (`/detect`).

### 1.2 `gentle-shell` — Real State Today

`gentle-shell` (`gentle-pi`) is a TypeScript workspace layer built **on top of Pi** (`pi` coding agent), structured as 30+ Pi extensions (`extensions/*.ts`), shared UI/model libraries (`lib/*.ts`), 3 JSON themes (`themes/Gentle.json`, `Gentleman-Cute.json`, `Gentleman-Sexy.json`), ODD/RDD specs (`odd/`, `contracts/`), and a pixel-art web dashboard (`web/`, `extensions/gentle-tower.ts`).

**Key architectural difference:** `gentle-shell` delegates LLM transport, compaction, and tool execution to Pi and focuses on **workspace ergonomics, visual polish, live observability, Git diffing, and workflow discipline**. `cwsh` owns its entire runtime, provider pool, and orchestrator in Rust, giving it **stronger type/memory safety, zero Node/Electron overhead, and multi-provider subscription protection**, while currently having a **simpler single-pane TUI**.

---

## 2. Feature-by-Feature Audit & Classification

Legend:
- **Decision:** `ADOPT` (bring the pattern directly into `cwsh`), `ADAPT` (reshape to fit Rust/TEA/`cwsh` invariants), `INSPIRE` (take UX/ergonomic lessons only), `REJECT` (conflicts with `cwsh` architecture or adds disproportionate bloat).
- **Status in `cwsh`:** `Exists` | `Partial` | `Planned` | `Missing`.

| # | Area | `gentle-shell` Pattern | `cwsh` Status | Decision | Rust / Dependency / Security / Maintenance Assessment |
|---|------|------------------------|---------------|----------|--------------------------------------------------------|
| 1 | **Orchestrator** | Coordinator delegates to focused agents; avoids doing heavy implementation inline. | **Exists** (`src/orchestrator/mod.rs`) | **ADAPT** | `cwsh` already separates Opus planner/reviewer from worker roles and tags `[workspace]` vs `[text-only]`. **Gap to adapt:** `Orchestrator::run` still has no failover for the orchestrator itself, and `run_direct` (`chat`/`research`/`plan`) doesn't yet stream progress chunks. Zero new deps. |
| 2 | **Proportional delegation** | Small tasks run inline without ceremony; only multi-unit/high-risk work spawns heavy delegation. | **Partial** (`InteractionMode::Auto` + `plan.tasks = []` `direct_answer`) | **ADOPT** | Feature 5.3's `Auto` mode already routes greetings/questions to `Chat` and trivial edits to `direct_answer`. **Adopt:** explicitly instruct `PLANNER` to prefer `direct_answer` or 1–2 tasks for small changes and cap subagent count proportionally. Zero deps, low complexity. |
| 3 | **Agent communication** | Structured `<result>` envelopes, parent/child question relay, bounded forwarding. | **Partial** (`<result task="...">` + `MAX_FORWARDED` in `prompts.rs`) | **ADAPT** | `cwsh` already isolates untrusted worker output in `<result>` tags and sizes it via `context::part_chars`. **Adapt:** allow a blocked worker to surface a structured question to the TUI rather than failing/guessing (can wait for Phase 6/8 or be a lightweight `Event::Question`). |
| 4 | **Gentle Agents** (parallel + live activity) | Right-rail `AGENTS` card showing idle/working/blocked/error per agent + elapsed time + OSC 7501 status. | **Partial** (`JoinSet` parallel execution + `Event::TaskStarted/Finished` in transcript) | **ADAPT** | `cwsh` runs independent tasks in parallel (`JoinSet`), but progress only scrolls in the transcript and single-line spinner. **Adapt:** add an in-memory `AgentStatus` summary in `App` (per-task role, provider, state, elapsed seconds) rendered in a collapsible status/rail panel. Zero new deps. |
| 5 | **Todo** (`gentle-todo.ts`) | Live checklist card in the TUI showing plan tasks (`pending` / `in_progress` / `done` / `failed`), `%` progress. | **Missing** in TUI (plan tasks exist in `Plan.tasks` only during `Orchestrator::run`) | **ADOPT** | High value, tiny footprint: `App` can track the active `Plan.tasks` as a live checklist (`t1`, `t2`, ...) updated by `orchestrator::Event::Planned / TaskStarted / TaskFinished`! No extra crate, ~100 LOC, zero security surface. |
| 6 | **Changes** (`shell-changes*.ts`) | `Alt+G` two-pane Git diff viewer (worktree/file list left, diff against HEAD with `+/-` line counts right, `F` full-width, `o` open in `$EDITOR`, lazy per-file diff). | **Missing** | **ADOPT** | **Must be lazy** (runs `git status --porcelain` and `git diff` *only* on user trigger `Alt+G` or `/changes`, never at startup). Uses `tokio::process::Command("git")` with `env_clear` + `is_base_env` — zero `git2`/`libgit2` C dependency! Medium complexity (~300–400 LOC), huge UX win. |
| 7 | **Command Palette** | Fuzzy-searchable modal of commands, modes, models, themes, and shortcuts. | **Partial** (`/` completion popup in `slash.rs` + `ui.rs`) | **ADOPT** | Today `cwsh` only completes when typing `/` on an empty line. Adding `Ctrl+P` / `Ctrl+K` fuzzy command palette over `COMMANDS` + quick actions (switch theme, switch mode, switch permissions, open `/changes`, open `/model`) reuses `App` modal patterns (`Mode::Palette`) with zero new crates. |
| 8 | **Model Profiles** | Named saved profiles bundling provider, model, thinking/effort, and UI preferences. | **Missing** (only global `config.toml` + `.corewave.toml` roles) | **ADAPT** | Add optional `[profiles.<name>]` in global `config.toml` (orchestrator + role overrides + default mode) switchable via `/profile <name>` or Palette. Keep global-only (never in `.corewave.toml`) so cloned repos cannot redirect providers. Low complexity, zero new deps. |
| 9 | **Fallback Chains** | Ordered backup providers on transient errors. | **Exists** (`[failover.chains]` in `config/model.rs` & `runtime/mod.rs`) | **ADAPT** | `cwsh` already has per-role failover chains (`is_failover_worthy()`). **Adapt:** expose failover chains in `/model` or `/failover` status and add optional failover for the orchestrator itself. |
| 10 | **Usage Statistics** (`shell-usage*.ts`) | Context gauge (`ctx 45% (133k to compact)`), USD cost, `sub` marker for subscription API-equivalent pricing, `/stats`. | **Partial** (`src/runtime/usage.rs` tracks calls, failures, input/output tokens; `/cost` + `/context` exist) | **ADAPT** | `cwsh` tracks tokens per provider, **missing:** USD pricing table (including `total_cost_usd` from `claude_code`, and API-equivalent estimate for `antigravity` / `claude_code` tagged `sub`), plus a visual `ctx` percentage gauge in the status bar. Zero new deps, pure math + `claude_code.rs` field parse. |
| 11 | **Independent Review** (Native Review) | Risk-scoped review on a frozen candidate (`git` ref/worktree), bounded correction loop. | **Partial** (`Orchestrator` Opus reviewer + `MAX_REVISIONS = 1`, no frozen diff/worktree yet) | **INSPIRE** (defer to **Phase 6**) | `cwsh` already has a 1-round reviewer loop. Full frozen-candidate diff review belongs naturally to **Phase 6 (Git Worktrees)** — don't duplicate it into Phase 5.4. |
| 12 | **Permission Modes** | `ask`, `auto`, `plan`, `skip` with non-escalation rules and confirmation UI. | **Exists** (Feature 5.3 in `src/policy/`) | **ADOPT** (polish UX) | `cwsh` already implemented `InteractionMode` + `PermissionMode` + `PolicyEngine` + Jev. **Polish:** replace text `[y/N]` prompt with a clean visual confirmation modal/bar in `ui.rs` (matching `/login` & `/model` ergonomics). |
| 13 | **ODD** (Organic Driven Development) | Repo-local `odd/` specs, task logbooks, verifiable `S#` specs. | **Planned** (Phase 7 `.cwsh/STATE.md` + Phase 8 Task Manager) | **INSPIRE** (defer to **Phases 7–8**) | Do not pull ODD file tracking into Phase 5.4; keep it aligned with Phase 7 (`STATE.md`) and Phase 8 (Task Manager). |
| 14 | **Gentle Tower** | Web server + pixel-art browser UI showing multi-session rooms & costs. | **Missing** | **REJECT** | Conflicts with `cwsh`'s lean terminal-first Rust binary (`ratatui`, no web server/frontend assets/WebSocket stack). Revisit only if a separate companion crate is ever desired. |
| 15 | **Context Handoff** | Session-to-session structured handoff & state persistence. | **Partial** (`/compact` + `Conversation` + `MediaStore` per session) | **INSPIRE** (defer to **Phase 7**) | Cross-session handoff belongs to **Phase 7 (File-First Memory `.cwsh/STATE.md`)**. |
| 16 | **Theming & TUI Customization** *(User priority)* | 3 built-in themes (`Gentle`, `Gentleman-Cute`, `Gentleman-Sexy`), semantic color roles, surface (`transparent` vs `tinted`), card styles (`neon` rounded borders vs `float` accent bars), density (`comfortable` / `compact` / `minimal`), persistent `visual-customization.json`. | **Missing** (hardcoded `Color::Cyan`, `Color::DarkGray`, `Color::Yellow`, `Color::Green`, `Color::Red` in `ui.rs`) | **ADOPT** | **Highest-impact UX upgrade for `cwsh` with zero new dependencies.** `ratatui` natively supports `Color::Rgb(r, g, b)`, `Color::Reset` (for true terminal transparency!), rounded borders (`BorderType::Rounded`), and accent bars. Extract a `Theme` struct + built-in presets + custom `~/.config/corewave-shell/themes/*.toml` or `[ui]` config in `config.toml`. |

---

## 3. Non-Duplicative Integration into `corewave-shell`

To preserve existing Phases 1–5, Feature 5.2, and Feature 5.3 without duplicating engines or starting Phase 6 prematurely:

1. **Theme & Layout (`src/shell/theme.rs` + `src/config/model.rs` `[ui]`):**
   - Replace hardcoded `Color::*` constants in `src/shell/ui.rs` (and `picker.rs`, `editor.rs`, `login.rs`) with `&Theme` semantic roles (`accent`, `accent_fg`, `surface`, `border`, `text`, `dim`, `ok`, `warn`, `err`, `user_badge`, `assistant_badge`).
   - Support built-in presets (`corewave-dark`, `gentle-neon`, `rose-cute`, `minimal-mono`) + `[ui]` config (`theme`, `surface = "transparent" | "tinted"`, `card_style = "rounded" | "float" | "plain"`, `density = "comfortable" | "compact"`, `show_rail = true|false`).
   - **Zero new crates** — uses `ratatui::style::Color` and `serde`.
2. **Live Todo & Agent Activity (`src/shell/app.rs` + `src/shell/ui.rs`):**
   - **Reuse `orchestrator::Event`**, adding only `PlannedTasks(Vec<TaskSummary>)` (or reading `Plan.tasks` from a new `Event::PlanReady` variant). No second task engine!
   - Render in an optional right rail (when terminal width >= 100 cols and `show_rail = true`) or compact top/work strip on narrow terminals.
3. **Lazy Git Changes Viewer (`src/shell/changes.rs`):**
   - **Zero startup cost:** only invokes `git status --porcelain=v1 -uall` and `git diff HEAD -- <file>` when the user presses `Alt+G` or runs `/changes`.
   - Runs via `tokio::process::Command` with `env_clear()` + `is_base_env()` (reusing `providers::cli_agent::is_base_env`), canonicalizing paths so no file outside the repo is opened.
4. **Command Palette (`src/shell/palette.rs`):**
   - Opened via `Ctrl+P` (or `/palette`), filters `slash::COMMANDS` + theme/mode/permission/profile quick-actions using pure-Rust substring/fuzzy scoring (~80 LOC).
5. **Usage USD & Context Gauge (`src/runtime/usage.rs` + `src/providers/claude_code.rs` + `src/shell/ui.rs`):**
   - Parse `total_cost_usd` in `claude_code.rs` (already emitted by `claude --output-format json`).
   - Add a small built-in per-1M-token pricing table in `usage.rs` for `/cost` (marking `claude_code` / `antigravity` estimates as `sub`) and render `ctx [████░░░░] 45%` in `ui.rs` using `app.orchestrator_window()`.

---

## 4. Evaluation of **Feature 5.4 — CoreWave Workspace Experience**

### Verdict: **Recommended as the final UX polish before Phase 6**

Implementing **Feature 5.4** cleanly closes the ergonomic gap with `gentle-shell` while keeping `cwsh`'s Rust advantages (single binary, ~15ms startup, `unsafe_code = "forbid"`, offline-testable TEA architecture).

### Proposed Incremental Slices (Zero New Crates)

| Slice | Scope | Key Files | Est. Effort |
|-------|-------|-----------|-------------|
| **5.4-A: Theme Engine & Chrome** | `Theme` presets (`corewave-dark`, `gentle-neon`, `rose-cute`, `minimal-mono`), `transparent` vs `tinted` surface, `rounded` vs `float` borders, `/theme` command, `[ui]` config | `src/shell/theme.rs` (new), `src/config/model.rs`, `src/shell/ui.rs`, `src/shell/slash.rs` | Small–Medium |
| **5.4-B: Command Palette & Model Profiles** | `Ctrl+P` fuzzy palette + `[profiles.<name>]` + `/profile` + visual `[y/N]` confirmation modal | `src/shell/palette.rs` (new), `src/config/model.rs`, `src/shell/app.rs` | Small–Medium |
| **5.4-C: Live Todo, Agent Rail & Lazy Changes** | `Event::PlanReady` -> live Todo & Agent status rail (width >= 100), `Alt+G` / `/changes` two-pane lazy Git diff viewer | `src/shell/changes.rs` (new), `src/orchestrator/mod.rs`, `src/shell/ui.rs` | Medium |
| **5.4-D: Cost USD (`claude_code`) & `ctx` Gauge** | Parse `total_cost_usd`, API-equivalent `sub` pricing in `/cost`, status-bar `ctx` progress gauge | `src/providers/claude_code.rs`, `src/runtime/usage.rs`, `src/shell/ui.rs` | Small |

### Explicitly Excluded from Feature 5.4
- **Gentle Tower web UI** (`REJECT` — out of scope for terminal-first `cwsh`).
- **Worktree-level multi-root diffing & frozen-candidate Native Review** (belongs to **Phase 6 — Isolated Worker Execution**).
- **Persistent `.cwsh/STATE.md` / ODD task files** (belongs to **Phase 7 — File-First Memory** and **Phase 8 — Agent Task Manager**).
