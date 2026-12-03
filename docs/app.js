(() => {
  const tuiWindow = document.getElementById("tui-window");
  const themeButtons = document.querySelectorAll(".theme-pill");
  const transcriptEl = document.getElementById("tui-transcript");
  const phaseEl = document.getElementById("tui-phase");
  const tasksEl = document.getElementById("tui-tasks");
  const usageMetaEl = document.getElementById("tui-usage-meta");
  const usageCostEl = document.getElementById("tui-usage-cost");
  const usageProvidersEl = document.getElementById("tui-usage-providers");
  const statusLeftEl = document.getElementById("tui-status-left");
  const livePillEl = document.getElementById("tui-live-pill");
  const ctxGaugeEl = document.getElementById("tui-ctx-gauge");
  const replayBtn = document.getElementById("replay-run-btn");

  const paletteBtn = document.getElementById("toggle-palette-btn");
  const paletteModal = document.getElementById("tui-palette-modal");
  const paletteFilter = document.getElementById("palette-filter");
  const paletteList = document.getElementById("palette-list");

  const COMMANDS = [
    { name: "/theme", desc: "Switch preset, surface, card style, or rail" },
    { name: "/profile", desc: "List, save, apply, or delete model profiles" },
    { name: "/changes", desc: "Open two-pane Git status and diff viewer (Alt+G)" },
    { name: "/cost", desc: "Show per-provider calls, tokens, and USD / (sub) cost" },
    { name: "/model", desc: "Interactive picker for orchestrator and roles" },
    { name: "/swap", desc: "Hot-swap a subagent role at runtime" },
    { name: "/mode", desc: "Switch chat, research, plan, execute, or auto" },
    { name: "/permissions", desc: "Set ask, auto, plan, or skip policy" },
    { name: "/attach", desc: "Attach file, image, video, folder, URL, or clipboard" },
    { name: "/detect", desc: "Discover local claude, junie, agy, and ollama" }
  ];

  // Theme Switcher
  themeButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      const theme = btn.dataset.theme;
      tuiWindow.dataset.theme = theme;
      themeButtons.forEach((b) => b.classList.toggle("is-active", b === btn));
    });
  });

  // Command Palette Preview
  function renderPalette(query) {
    const q = query.trim().toLowerCase();
    const matches = COMMANDS.filter(
      (c) => c.name.toLowerCase().includes(q) || c.desc.toLowerCase().includes(q)
    );
    paletteList.innerHTML = "";
    matches.forEach((cmd) => {
      const li = document.createElement("li");
      const strong = document.createElement("strong");
      strong.textContent = cmd.name;
      const span = document.createElement("span");
      span.textContent = cmd.desc;
      li.appendChild(strong);
      li.appendChild(span);
      paletteList.appendChild(li);
    });
  }

  function setPaletteOpen(open) {
    paletteModal.hidden = !open;
    if (open) {
      paletteFilter.value = "";
      renderPalette("");
      paletteFilter.focus();
    }
  }

  paletteBtn.addEventListener("click", () => setPaletteOpen(paletteModal.hidden));
  paletteFilter.addEventListener("input", (e) => renderPalette(e.target.value));
  document.addEventListener("keydown", (e) => {
    if (e.key === "Escape" && !paletteModal.hidden) {
      setPaletteOpen(false);
    }
  });

  // Tabs (No API key vs API keys)
  const tabButtons = document.querySelectorAll(".tab-btn");
  const tabPanels = document.querySelectorAll(".tab-panel");
  tabButtons.forEach((btn) => {
    btn.addEventListener("click", () => {
      const target = `tab-${btn.dataset.tab}`;
      tabButtons.forEach((b) => {
        const active = b === btn;
        b.classList.toggle("is-active", active);
        b.setAttribute("aria-selected", active ? "true" : "false");
      });
      tabPanels.forEach((panel) => {
        panel.hidden = panel.id !== target;
      });
    });
  });

  // Copy buttons
  document.querySelectorAll(".copy-btn").forEach((btn) => {
    btn.addEventListener("click", async () => {
      const text = btn.dataset.copy || "";
      try {
        await navigator.clipboard.writeText(text);
        const prev = btn.textContent;
        btn.textContent = "Copied!";
        setTimeout(() => {
          btn.textContent = prev;
        }, 1400);
      } catch {
        btn.textContent = "Select & copy";
      }
    });
  });

  // Live Multi-Agent Run Simulator
  const FRAMES = [
    {
      phase: "⠋ Planning with claude-opus-5-5...",
      status: "⠋ Planning... (1s)  Ctrl+C cancels",
      transcript: [
        { cls: "is-user", text: "You: add live usage and cost tracking to status bar" },
        { cls: "is-progress", text: "· claude-opus-5-5 planning..." }
      ],
      tasks: [],
      meta: "Calls: 0 · Tok: 0 in / 0 out",
      cost: "Cost: $0.0000",
      providers: [],
      pill: "tok:0 $0.0000",
      ctx: "ctx [█░░░░░░░] 12%"
    },
    {
      phase: "⠙ Executing 2 tasks in parallel...",
      status: "⠙ Running coder + qa_tester (3s)  Ctrl+C cancels",
      transcript: [
        { cls: "is-user", text: "You: add live usage and cost tracking to status bar" },
        { cls: "is-progress", text: "· Plan ready: 2 tasks (coder, qa_tester)" },
        { cls: "is-progress", text: "· [t1] coder (deepseek-chat) started" },
        { cls: "is-progress", text: "· [t2] qa_tester (gpt-4o) started" }
      ],
      tasks: [
        { cls: "is-running", text: "⠙ [coder] t1 — summarize & UI pill" },
        { cls: "is-running", text: "⠙ [qa] t2 — render & snapshot tests" }
      ],
      meta: "Calls: 1 · Tok: 1.0k in / 500 out",
      cost: "Cost: $0.0120(sub)",
      providers: ["claude_code  1.5k  $0.0120(sub)"],
      pill: "tok:1.5k $0.0120(sub)",
      ctx: "ctx [██░░░░░░] 24%"
    },
    {
      phase: "⠸ Validating final diff...",
      status: "⠸ Validating with claude-opus-5-5 (5s)",
      transcript: [
        { cls: "is-user", text: "You: add live usage and cost tracking to status bar" },
        { cls: "is-progress", text: "· [t1] coder finished (4.0k in / 2.2k out)" },
        { cls: "is-progress", text: "· [t2] qa_tester finished (472 tests passed)" },
        { cls: "is-progress", text: "· claude-opus-5-5 validating..." }
      ],
      tasks: [
        { cls: "is-done", text: "✓ [coder] t1 — summarize & UI pill" },
        { cls: "is-done", text: "✓ [qa] t2 — render & snapshot tests" }
      ],
      meta: "Calls: 3 · Tok: 5.0k in / 2.7k out",
      cost: "Cost: $0.0084+$0.0120(sub)",
      providers: [
        "deepseek     6.2k  $0.0084",
        "claude_code  1.5k  $0.0120(sub)"
      ],
      pill: "tok:7.7k $0.0084+$0.0120(sub)",
      ctx: "ctx [███░░░░░] 38%"
    },
    {
      phase: "• Done",
      status: "Enter send · Ctrl+P palette · Alt+G changes",
      transcript: [
        { cls: "is-user", text: "You: add live usage and cost tracking to status bar" },
        { cls: "is-progress", text: "· [t1] coder finished · [t2] qa_tester finished" },
        { cls: "is-answer", text: "cwsh: Added live token & USD/(sub) counters to status bar and Activity rail. 472 tests pass." }
      ],
      tasks: [
        { cls: "is-done", text: "✓ [coder] t1 — summarize & UI pill" },
        { cls: "is-done", text: "✓ [qa] t2 — render & snapshot tests" }
      ],
      meta: "Calls: 4 · Tok: 6.1k in / 3.2k out",
      cost: "Cost: $0.0112+$0.0180(sub)",
      providers: [
        "deepseek     6.2k  $0.0084",
        "openai       1.1k  $0.0028",
        "claude_code  2.0k  $0.0180(sub)"
      ],
      pill: "tok:9.3k $0.0112+$0.0180(sub)",
      ctx: "ctx [███░░░░░] 41%"
    }
  ];

  let timers = [];

  function applyFrame(frame) {
    phaseEl.textContent = frame.phase;
    statusLeftEl.textContent = frame.status;
    usageMetaEl.textContent = frame.meta;
    usageCostEl.textContent = frame.cost;
    livePillEl.textContent = frame.pill;
    ctxGaugeEl.textContent = frame.ctx;

    transcriptEl.innerHTML = "";
    frame.transcript.forEach((line) => {
      const div = document.createElement("div");
      div.className = `t-line ${line.cls}`;
      div.textContent = line.text;
      transcriptEl.appendChild(div);
    });

    tasksEl.innerHTML = "";
    if (frame.tasks.length === 0) {
      const li = document.createElement("li");
      li.className = "tui-task is-pending";
      li.textContent = "Waiting for plan...";
      tasksEl.appendChild(li);
    } else {
      frame.tasks.forEach((t) => {
        const li = document.createElement("li");
        li.className = `tui-task ${t.cls}`;
        li.textContent = t.text;
        tasksEl.appendChild(li);
      });
    }

    usageProvidersEl.innerHTML = "";
    frame.providers.forEach((p) => {
      const li = document.createElement("li");
      li.textContent = `  ${p}`;
      usageProvidersEl.appendChild(li);
    });
  }

  function runSimulation() {
    timers.forEach((id) => clearTimeout(id));
    timers = [];
    const reduced = window.matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (reduced) {
      applyFrame(FRAMES[FRAMES.length - 1]);
      return;
    }
    FRAMES.forEach((frame, idx) => {
      const id = setTimeout(() => applyFrame(frame), idx * 1200);
      timers.push(id);
    });
  }

  replayBtn.addEventListener("click", runSimulation);
  runSimulation();
})();
