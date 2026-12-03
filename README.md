# corewave-shell

An interactive terminal shell, written in Rust, that orchestrates several AIs,
manages local resources and protects your subscription quotas.

The binary is called **`cwsh`**.

> **Status: early development (Phases 1-4 done, Phase 5 in progress).**
> Configuration, providers, role hot-swapping, the Claude Opus orchestrator,
> the interactive shell (`/login`, slash commands, embedded config editor) and
> the skills and mods loaders work today, and the orchestrator can run on your
> existing Claude Code login instead of an API key. Not built yet: an MCP
> client (see `/mcp`) and the rest of the roadmap below.

## Core idea

**Claude Opus is the principal orchestrator by default.** It plans, splits the work,
validates results and delegates the heavy lifting to interchangeable subagents
that you can swap at runtime, without restarting the shell:

| Role             | Default provider / model       |
| ---------------- | ------------------------------ |
| `coder`          | DeepSeek / `deepseek-chat`     |
| `architect`      | DeepSeek / `deepseek-reasoner` |
| `blender_script` | JetBrains Junie CLI            |
| `qa_tester`      | OpenAI / `gpt-4o`              |
| `local_bg`       | Ollama / `qwen2.5-coder`       |

Anthropic models (the API or Claude Code) are reserved for the orchestrator.
They can also serve worker roles only if you opt in with
`orchestrator.allow_fallback = true`.

### No API key? Use the Claude login you already have

Run `cwsh detect` (or `/detect` in the shell, which also hints at it on start
when the orchestrator cannot run). It looks on `PATH` for `claude`, `junie`,
`agy` (Antigravity), `gemini`, `codex` and `ollama`, asks each for its version
and, for Claude Code, whether it is signed in. It never reads their credential
files and never enables anything by itself: `cwsh detect --apply` (or
`/detect apply`) enables the ones `cwsh` has an adapter for, and moves the
orchestrator to Claude Code only if the current one cannot run. It does not
reassign roles; it prints the `/swap` commands it suggests.

Supported today: Claude Code (`claude_code`), Junie (`junie`), Antigravity
(`antigravity`) and Ollama. Gemini CLI and OpenAI Codex are listed but have no
adapter: Gemini CLI answered an authentication error on the machine this was
tested on (Google no longer supports that client for individual accounts and
points to Antigravity), and Codex could not be checked against a successful
answer there. Both are easy to add once they can be verified.

**Antigravity** (`agy`) runs headless with its own sign-in: when serving a role
with a workspace, it runs in the project directory (`--mode accept-edits
--dangerously-skip-permissions`) so it can read and edit files; without a
workspace, it falls back to `--mode plan` (text-only). Two caveats: every call
carries a large fixed context of its own (about 40k tokens for a one-word
answer, visible in `/cost`), and the prompt travels as a command-line argument,
so a prompt over about 100 KB is refused with a clear error.

If `claude` (Claude Code) is installed and signed in, point the orchestrator at
it. `cwsh` starts the official binary headless; it never reads Claude Code's
credential files and does not pass `ANTHROPIC_*` variables.

```toml
[orchestrator]
provider = "claude_code"
model = "claude-opus-5-5"

[providers.claude_code]
enabled = true
```

or, inside the shell, enable it with `/config edit` and run
`/model claude_code claude-opus-5-5`. Calls are text-only (no tools, settings
files, MCP servers or saved session), so your global `CLAUDE.md` and hooks stay
out of planning calls and nothing is added to your Claude Code history. They
spend your Claude subscription, so keep `allow_fallback` off unless you want
Claude Code to serve worker roles too. The orchestrator can also be OpenAI,
Gemini or DeepSeek; Junie cannot (it edits files, it does not plan).

## Install

Requires a stable Rust toolchain (1.88+) and a C compiler (the TLS stack
builds `aws-lc`; on macOS the Xcode Command Line Tools are enough).

```bash
git clone https://github.com/MangelSP/corewave-shell.git
cd corewave-shell
cargo install --path .
```

## Quick start

```bash
cwsh detect          # find the AI tools already installed here (claude, junie, ...)
cwsh detect --apply  # enable the ones cwsh can use, with no API key needed
cwsh config init     # write ~/.config/corewave-shell/config.toml
cwsh config check    # validate it and show warnings
cwsh config show     # print the effective config (API keys masked)
cwsh roles           # who serves each role, and whether it is ready
cwsh swap coder openai gpt-4o      # hot-swap a subagent (saved to config.toml)
cwsh run "add a --verbose flag"    # Opus plans, delegates, validates
cwsh                 # start the interactive shell
```

`cwsh run` needs `ANTHROPIC_API_KEY` for the orchestrator plus at least the
providers behind the roles Opus decides to use. Progress goes to stderr and the
final answer to stdout, so it composes with pipes.

Prefer environment variables for credentials: each provider has an
`api_key_env` setting (for example `ANTHROPIC_API_KEY`). An inline `api_key` is
also supported; the file is created with owner-only permissions (`0600`) on
Unix. Never commit your `config.toml`.

## Configuration

| File                                  | Purpose                                      |
| ------------------------------------- | -------------------------------------------- |
| `~/.config/corewave-shell/config.toml` | Global configuration                         |
| `.corewave.toml` (project, any parent) | Per-project overrides of `[roles.*]` only    |

The global path can be changed with `--config <path>`, `CWSH_CONFIG_DIR` or
`XDG_CONFIG_HOME`. A project file is limited to roles on purpose: a repository
you just cloned must not be able to redirect provider URLs or read your keys.

See [`assets/config.default.toml`](assets/config.default.toml) for the fully
commented default.

Local AI (Ollama / Qwen) is configured but **disabled by default**, and its
requests are serialized so a CPU-only server is never saturated.

## Commands

CLI subcommands available now:

| Command                 | Description                                   |
| ----------------------- | --------------------------------------------- |
| `cwsh config path`      | Print the global config path                  |
| `cwsh config init`      | Create the default config (`--force` to overwrite) |
| `cwsh config check`     | Validate and report warnings                  |
| `cwsh config show`      | Print the effective config, keys masked       |
| `cwsh detect [--apply]` | List the AI tools installed here; `--apply` enables them and saves it |
| `cwsh roles`            | Show provider, model and readiness per role   |
| `cwsh swap <role> <provider> <model>` | Hot-swap a role and save it (comments in `config.toml` are kept) |
| `cwsh run <goal>`       | Plan with Opus, run the tasks, validate       |

## The interactive shell

Run `cwsh` with no arguments. Type a goal and press Enter: Opus plans it, hands
the pieces to your subagents and checks the result, with live progress on
screen. The top of the screen shows who serves each role (green when ready, red
when its provider cannot run). Start with `/login` if nothing is connected yet.

| Key                    | Does                                                  |
| ---------------------- | ----------------------------------------------------- |
| `Enter`                | Send                                                  |
| `Alt+Enter`, `Ctrl+J`  | New line (`Ctrl+J` works in every terminal)           |
| `/` then `Tab`         | Complete a command (`Up`/`Down` choose)               |
| `Up` / `Down`          | Earlier lines you sent                                |
| `PgUp` / `PgDn`, `Esc` | Scroll the conversation / jump back to the bottom     |
| `Ctrl+C`               | Cancel the running goal; clear the input; quit (twice)|
| `Ctrl+D`               | Quit from an empty input                              |

| Command                                     | Description                                              |
| ------------------------------------------- | -------------------------------------------------------- |
| `/help`                                     | List commands and shortcuts                              |
| `/login`                                    | Connect a provider: paste a key, or name the env var that holds it |
| `/config`, `/config show`, `/config path`   | Where the config lives and its warnings / the config with keys masked |
| `/config edit`                              | Edit `config.toml` in an embedded editor                 |
| `/detect`, `/detect apply`                  | Find the AI tools installed here / enable the ones cwsh can use |
| `/model`                                    | Pick with the keyboard: what to change, then its provider, then its model |
| `/model list`, `/model [provider] <name>`   | Show every role's model / set the orchestrator's (and its provider) by name |
| `/swap <role> <provider> <model>`           | Hot-swap a role's subagent and save it                   |
| `/clear`, `/compact`                        | Forget the conversation / have Opus summarize it         |
| `/context`, `/cost`                         | Conversation sent along with each goal / calls and tokens per provider |
| `/skills`, `/skills run <name> [args]`      | List skills / run one as a goal                          |
| `/mods`, `/mods toggle <name>`              | List mods / switch one on or off (saved)                 |
| `/mcp`                                      | List the MCP servers in your config (no client yet, so nothing is started) |
| `/quit`                                     | Leave                                                    |

Things worth knowing:

- **The `/model` picker.** `/model` opens three steps: the orchestrator or one
  of the roles (each shows who serves it now), a provider, then a model. A
  provider that cannot be used is listed with the reason (disabled, no key, an
  agent that cannot plan, or reserved for the orchestrator) and cannot be
  entered. The models offered are a short built-in list of names this project
  already relies on, plus the one in use now; `cwsh` cannot ask a provider
  which models your account may use without spending quota, so it never claims
  one is available. Pick "Type another name" for anything else. The choice goes
  through the same path as `/swap` and `/model <name>`: validated, saved with
  your comments kept, and applied to later calls (one in flight finishes where
  it started). Not in the picker yet: favourites, recent models and per-role
  fallback chains.

- **`/login` and your keys.** A pasted key is hidden on screen, never echoed
  into the conversation, and saved to `config.toml` (owner-only, your comments
  are kept). Prefer "read it from an environment variable" when you can: then
  nothing secret is stored.
- **Conversation memory.** Every goal runs on its own; the shell sends the
  earlier goals and answers along as context. `/context` shows how much,
  `/compact` has Opus condense it, `/clear` drops it.
- **Context budget per model.** What a prompt carries depends on the window of
  the model that reads it. The history sent with a goal is at most
  `context.max_history_tokens` (4,000 by default, so a long session does not
  cost more and more), and a model with a small window gets less: whatever fits
  after the reply reserve and the system prompt, and never more than
  `context.history_percent` of the window. The results forwarded between tasks
  are sized the same way for whoever reads them (a local Ollama model gets short
  ones). A window can only lower these numbers, never raise them. The built-in
  windows are conservative lower bounds, not a catalog: `/context` says whether
  the figure is yours, built in, or unknown (a cautious 32,000 is used then);
  correct it under `[context.windows]`. Token counts are estimates (about four
  characters each).
- **`/config edit`.** `Ctrl+S` validates the whole file first. Invalid text is
  never written: the error is shown and the cursor jumps to the problem.
  `Ctrl+U` / `Ctrl+R` undo and redo. If your config is already broken when you
  start `cwsh`, the editor opens straight away so you can fix it.
- **Hot-swap while working.** `/swap`, `/model` and `/login` apply immediately.
  A call already in flight finishes on the provider it started with.
- **Cancelling** (`Ctrl+C`) stops waiting for the goal and drops its in-flight
  calls; tokens already spent still show in `/cost`.

## Skills and mods

Both are plain Markdown files you write, kept next to your config
(`~/.config/corewave-shell/skills/` and `.../mods/`; `skills.dir` and
`mods.dir` override them). Each is either `<name>/SKILL.md` (or `MOD.md`) or
just `<name>.md`. Names are lowercase letters, digits, `-` and `_`. An optional
frontmatter block can start the file:

```markdown
---
description: One line shown in the listing
---
The text.
```

**Skills** are reusable goals. `/skills run review src/lib.rs` sends the text
of `skills/review.md` to the orchestrator. A `{{args}}` marker in the text is
replaced by what follows the name; without one the arguments are appended.

**Mods** are standing instructions, for example "write the failing test first".
They are all off until `/mods toggle <name>` switches one on (the choice is
saved under `[mods.enabled]`). While on, the text is added to the prompts of
the orchestrator and of the subagents. A `roles: coder, qa_tester` line in the
frontmatter limits which subagents get it; the orchestrator always does. Mods
are read again for every goal, so an edit applies at once, and one that is on
but cannot be loaded is reported instead of silently dropped. `cwsh run` uses
them too.

Safety:

- A mod is only text: it runs nothing. But models follow it and some
  subagents edit files, so **read a mod before enabling it**, especially one you
  downloaded.
- They are read only from your own config directory. A project's
  `.corewave.toml` cannot add or enable any.
- Symlinks are not followed, files over 64 KiB and non-UTF-8 files are skipped,
  and a file that cannot be used is listed under "Skipped" without hiding the
  rest.

## How `cwsh run` works

1. **Plan.** Claude Opus splits the goal into at most 12 tasks, each for one
   role, with dependencies. A malformed plan is sent back once to be repaired;
   a cyclic or unknown-role plan is rejected.
2. **Execute.** Independent tasks run in parallel on whoever currently serves
   the role. A task whose dependency failed is skipped.
3. **Validate.** Opus reviews the results. It may send work back **once**
   (each round spends quota); then the final answer is printed.

### Failover between providers

Off by default. When the provider serving a role has trouble of its own (HTTP
429 or 5xx, a network error, a timeout), `cwsh` can hand the task to the next
provider you listed for that role:

```toml
[failover]
enabled = true

[failover.chains]
coder = [
  { provider = "openai", model = "gpt-4o" },
  { provider = "junie", model = "default" },
]
```

Rules, on purpose:

- It only moves to a **different provider** you list yourself. A chain that
  names the provider already serving the role is rejected: retrying the same
  provider with another account to get around its limits is not what this is for.
- Only trouble with the provider itself counts. A bad key, a bad request or an
  answer that could not be used is reported as it is, not hidden behind a
  backup.
- Each provider is tried once per call; a backup that cannot run (disabled, no
  key) is skipped. If every provider fails, the error names all of them.
- A switch is announced (`[task t1] coder: deepseek had trouble (...); openai
  took over`) and `/cost` counts the failure and the success.
- It lives in your global config only: a project's `.corewave.toml` cannot set
  it, so a repository you cloned cannot route your prompts to another vendor.
- Chains into Anthropic or Claude Code need `orchestrator.allow_fallback`, like
  any worker role.
- The orchestrator itself has no failover yet.

Safety rails:

- Subagent output reaches Opus wrapped in `<result>` tags and flagged as
  untrusted data, so a poisoned file cannot give Opus orders.
- Each provider has a concurrency limit (Ollama and Junie default to 1). Junie
  also takes a per-directory lock, so two agents never edit the same project.
- Junie runs with a minimal environment: your other providers' API keys are
  not passed to it.
- Anthropic is refused for worker roles unless `orchestrator.allow_fallback`
  is true.

## Architecture

```
src/
  main.rs, cli.rs   CLI entry point (clap)
  commands.rs       `roles`, `swap` and `run`
  config/           typed schema, validation, secrets, paths, file store
  providers/        anthropic, openai_compat (DeepSeek, OpenAI, Gemini,
                    Ollama), junie_cli, claude_code and antigravity
                    (subprocesses, sharing cli_agent)
  runtime/          RuntimeManager: hot-swap, semaphores, workspace locks
  orchestrator/     Claude Opus planning, delegation and validation
  shell/            ratatui TUI: app state (no I/O), ui, runner, slash
                    commands, /login wizard, config editor
  discovery.rs      finds the AI tools installed on this machine (`detect`)
  extension.rs      shared reader for skills and mods (frontmatter, limits)
  skills/, mods/    `/skills` prompt templates, `/mods` standing instructions
```

## Roadmap

1. **Phase 1:** project skeleton, open-source files, configuration system. *(done)*
2. **Phase 2:** providers, `RuntimeManager` with hot-swap, Opus orchestrator. *(done)*
3. **Phase 3:** interactive TUI shell, `/login`, slash commands, embedded editor. *(done)*
4. **Phase 4:** skills and mods loaders, full test coverage. *(done)*

## Contributing

Pull requests are welcome; the maintainer reviews and approves every PR before
merge. See [CONTRIBUTING.md](CONTRIBUTING.md).

## License

[MIT](LICENSE)
