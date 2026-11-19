# AgentDance — Multi-Model Agent Workflow Studio (macOS, Rust + Tauri v2)

AgentDance is a personal macOS multi-agent orchestration studio written in **Rust** (core engine, CLI, MCP server, and Tauri v2 backend) with a sleek **Antigravity-inspired desktop UI**. It enables seamless collaboration across **Gemini**, **Codex**, and **Claude** via CLI adapters and the Model Context Protocol (MCP).

## 1. Cargo Workspace Layout

```
AgentDance/
├── Cargo.toml                     # Workspace root (resolver = "2")
├── crates/
│   ├── agentdance-core/           # Core engine: models, config, CLI providers, board, pipeline, store
│   ├── agentdance-mcp/            # MCP Server (JSON-RPC 2.0 over stdio)
│   └── agentdance-cli/            # CLI binary (`agentdance`)
├── src-tauri/                     # Tauri v2 macOS desktop shell & IPC bridge
└── ui/                            # Vite + React + TypeScript frontend (Antigravity-style studio)
```

## 2. Core Capabilities (`agentdance-core`)

### 2.1 Providers (`providers/`)
- Unified `AgentProvider` trait with async execution + streaming event emission (`StreamChunk` / `AgentEvent`):
  - `ProviderKind`: `Gemini`, `Codex`, `Claude`
  - **Codex CLI Adapter**: runs configurable binary (default `codex`, args `["exec", "--skip-git-repo-check", "{prompt}"]` or stdin) in target workspace `cwd`.
  - **Claude CLI Adapter**: runs configurable binary (default `claude`, args `["-p", "{prompt}"]`) in target workspace `cwd`.
  - **Gemini CLI Adapter**: runs configurable binary (default `gemini`, args `["-p", "{prompt}"]`) in target workspace `cwd`.
- **Health Check (`check_providers`)**: detects binary availability on PATH or custom path, resolves version (`--version`), and reports `Ready` or `Unavailable`.

### 2.2 Shared Collaboration Board (`board.rs`)
- Manages sessions/threads with messages from `User`, `Gemini`, `Codex`, `Claude`, and `System`.
- Parses `@mentions` (`@gemini`, `@codex`, `@claude`, `@all`):
  - Single mention dispatches to that agent with recent shared board context.
  - Multiple mentions (`@gemini @claude` or `@all`) dispatch in parallel (tokio tasks) and post each agent's response back to the board with live streaming status.
  - Supports **Handoff** mode: an agent's response can mention another agent or pass structured artifacts to the next step.

### 2.3 Configurable Pipeline / Workflow Engine (`pipeline.rs` & `presets.rs`)
- A `PipelineDefinition` contains ordered `Stage`s (each stage can have 1 or more parallel `Step`s, each assigned to a `ProviderKind`, `role`, `prompt_template` with `{{goal}}` / `{{prev_output}}` / `{{stage.<id>}}` interpolation).
- Built-in presets:
  1. **Plan → Code → Review → Polish** (`Gemini` Architect → `Codex` Implementer → `Claude` Reviewer → `Codex` Fixer)
  2. **Parallel Second Opinion** (`Gemini` + `Claude` + `Codex` analyze the same prompt in parallel → `Claude` Synthesizer)
  3. **Bug Hunt & Fix** (`Claude` Root-Cause Analyst → `Codex` Patch Author → `Gemini` Verification Checklist)
- Emits structured `WorkflowEvent`s (`StageStarted`, `StepOutput`, `StepCompleted`, `ArtifactCreated`, `PipelineCompleted`, `PipelineFailed`) via `tokio::sync::broadcast`.

### 2.4 Persistence (`store.rs`)
- Stores config (`~/.agentdance/config.json`) and sessions/runs (`~/.agentdance/sessions/*.json`) cleanly with atomic writes.

## 3. MCP Server (`agentdance-mcp`)

- Implements **Model Context Protocol (JSON-RPC 2.0 over stdio)** so external hosts (Claude Code, Codex CLI, Gemini CLI, Antigravity) can mount AgentDance as an MCP server (`agentdance mcp`).
- Supported methods: `initialize`, `notifications/initialized`, `tools/list`, `tools/call`, `ping`.
- Exposed MCP Tools:
  1. `list_providers` — returns configured providers (Gemini/Codex/Claude), paths, and health status.
  2. `dispatch_agent` — invokes a specific provider (`gemini` | `codex` | `claude`) with a prompt, optional `cwd`, and optional `session_id`.
  3. `board_post` — posts a message to a shared collaboration session, automatically triggering any `@gemini`/`@codex`/`@claude`/`@all` mentions and returning their replies.
  4. `board_read` — reads recent messages and artifacts from a session.
  5. `run_pipeline` — executes a preset or custom multi-agent pipeline (`plan-code-review`, `second-opinion`, `bug-hunt`) for a given `goal` and `cwd`, returning stage outputs and final synthesis.

## 4. CLI (`agentdance-cli`)

Binary name: `agentdance`
Subcommands:
- `agentdance doctor` — checks `codex`, `claude`, `gemini` CLI availability and prints config/MCP setup.
- `agentdance ask --agent <gemini|codex|claude> [--cwd <dir>] <prompt>` — one-shot dispatch.
- `agentdance board --session <id> <message>` — post to shared board with `@mention` routing.
- `agentdance pipeline --preset <id> --goal <text> [--cwd <dir>]` — run a multi-agent workflow pipeline with live terminal progress.
- `agentdance mcp` — start the stdio MCP server.

## 5. Desktop App (`src-tauri` + `ui/`) — Antigravity-Inspired macOS Aesthetic

- **Visual Design**:
  - Deep obsidian/slate studio palette (`#0B0D12` canvas, `#11141C` sidebar, `#161A24` elevated cards, subtle `1px solid rgba(255,255,255,0.07)` hairlines, refined typography with `Inter` / macOS SF Pro & `JetBrains Mono` / SF Mono).
  - Subtle provider accent tokens:
    - **Gemini**: Cosmic Indigo/Blue (`#60A5FA` → `#818CF8`)
    - **Codex**: Emerald/Teal (`#34D399`)
    - **Claude**: Warm Amber/Terracotta (`#F59E0B` / `#E07A5F`)
  - **3-Pane Studio Layout** with a unified titlebar for the brand, Board/Pipelines navigation, and appearance controls:
    1. **Left Sidebar**: Project popover, New Session button, session list, agent availability dots, and settings.
    2. **Center Workspace**:
       - **Collaboration Board** and **Workflow Pipelines**.
       - Rich timeline with agent avatars, collapsible execution/thinking logs, copyable Markdown/code blocks, latency & provider badges.
       - Floating bottom **Composer** with quick `@gemini` `@codex` `@claude` `@all` mention pills, a native session folder picker, and `Cmd+Enter` to send.
    3. **Right Inspector Panel** (toggleable):
       - **Artifacts** tab (generated plans, code diffs, review reports).
       - **MCP & CLI** tab (one-click copy JSON/TOML config snippets to register `agentdance mcp` into Claude Code, Codex CLI, and Gemini CLI, plus live provider health diagnostics).
