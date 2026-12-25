<div align="center">

<a href="https://github.com/1gcat/mcp-manager">
  <img src="./crates/mcp-app/assets/icon.png" width="112" height="112" alt="MCP Manager logo" />
</a>

# MCP Manager

**Lightweight, pure-Rust desktop manager for inspecting, editing, testing, backing up, and syncing user-level MCP server configurations across 13 coding agent profiles.**

<p>
  <strong>English</strong> &nbsp;·&nbsp; <a href="./README.zh-CN.md">简体中文</a>
</p>

<p>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-MITNC--1.1-D92D20?style=flat-square" alt="License: MITNC-1.1" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.101%2B%20%7C%20Edition%202024-DEA584?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.101+ Edition 2024" /></a>
  <a href="https://github.com/DEEIX-AI/cpui"><img src="https://img.shields.io/badge/UI-cpui%200.4-16A34A?style=flat-square" alt="Powered by cpui" /></a>
  <a href="#supported-agents"><img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-2563EB?style=flat-square" alt="Platforms: Windows, macOS, Linux" /></a>
</p>

<p>
  <a href="https://github.com/1gcat/mcp-manager/stargazers"><img src="https://img.shields.io/github/stars/1gcat/mcp-manager?style=flat-square&logo=github&color=F59E0B" alt="GitHub Stars" /></a>
  <a href="https://github.com/1gcat/mcp-manager/network/members"><img src="https://img.shields.io/github/forks/1gcat/mcp-manager?style=flat-square&logo=github&color=64748B" alt="GitHub Forks" /></a>
  <a href="https://github.com/1gcat/mcp-manager/issues"><img src="https://img.shields.io/github/issues/1gcat/mcp-manager?style=flat-square&logo=github&color=0EA5E9" alt="GitHub Issues" /></a>
  <a href="https://github.com/1gcat/mcp-manager/releases"><img src="https://img.shields.io/github/v/release/1gcat/mcp-manager?style=flat-square&include_prereleases&color=16A34A" alt="GitHub Release" /></a>
</p>

<p>
  <a href="#features">Features</a> &nbsp;·&nbsp;
  <a href="#supported-agents">Supported Agents</a> &nbsp;·&nbsp;
  <a href="#quick-start">Quick Start</a> &nbsp;·&nbsp;
  <a href="#keyboard-shortcuts">Shortcuts</a> &nbsp;·&nbsp;
  <a href="#portable-data-directory">Portable Data</a> &nbsp;·&nbsp;
  <a href="#star-history">Star History</a> &nbsp;·&nbsp;
  <a href="#license">License</a>
</p>

<br />

<img src="./docs/images/showcase.png" width="100%" alt="MCP Manager — Light and Dark native desktop interface showcase" />

</div>

---

## Why MCP Manager?

Managing Model Context Protocol (MCP) servers across a growing fleet of AI coding tools means juggling different file paths, formats (JSON, JSONC, TOML, YAML), schema conventions, and transport limits.

**MCP Manager** brings every user-level MCP configuration into a single native desktop workspace built with [`cpui`](https://github.com/DEEIX-AI/cpui):

- **True Native Desktop UI** — runs natively on **Windows, macOS, and Linux** with zero WebView, Electron, or Node.js runtime overhead.
- **Safe Atomic Write-Through** — every form save, source edit, sync, and restore writes directly via atomic temp-file replacement while preserving non-MCP keys in shared host configs.
- **Portable by Design** — settings, reusable templates, Git backup snapshots, and rotating logs live under `./data` right beside the executable.

---

## Features

- **13 Built-in Coding Agent Profiles** — automatic path discovery with official brand PNG logos (including light/dark variants for monochrome marks) across Google Antigravity, Cursor, Claude Code, Claude Desktop, OpenAI Codex, VS Code, Windsurf, Gemini CLI, ZCode, Qoder, and DeepSeek Harness (Global, Web & Desktop).
- **Precision Inspector Workspace** — hairline `Servers` table and syntax-highlighted `Source` editor (JSON / JSONC / TOML / YAML) with JSON/JSONC paste import, paired with a resizable right inspector (`Diagnostics`, `Configuration`, `JSON`) featuring structured key/value editors for `env` and HTTP `headers`.
- **Built-in MCP Connection Probing** — native JSON-RPC 2.0 probes over `stdio`, Streamable HTTP, and legacy SSE; run individual probes or cancellable document-wide `Test all` to inspect handshake metadata, protocol version, capabilities, discovered tools, resources, prompts, latency, HTTP status, and `stderr` logs.
- **Diff-Aware Sync Workbench & `Sync to…`** — compare any source and target agent or template side by side with field-level diffs, push individual servers from the inspector `Sync to…` popover, auto-create missing target files with confirmation, and safely skip incompatible transports.
- **Independent Git Snapshots** — on-demand Git versioning under `./data/backup/` with commit history, pending change detection, selective MCP-section restore (leaving non-MCP settings untouched in shared configs), and optional remote push/pull.
- **Reusable Templates** — portable named MCP server bundles stored under `./data/templates/` for sharing across agents.
- **Keyboard-First Navigation** — `Quick Jump` (`Ctrl+K` / `⌘K`) across workflows, agents, templates, and indexed servers, plus direct save, rescan, and save-and-test shortcuts.
- **Themes & Localization** — Light / Dark / System themes and Fluent-powered `en-US` / `zh-CN` localization (auto-follows OS locale or persists manual selection in `data/app.json`).

---

## Supported Agents

| Agent | Format | Shared Config | Transports | Default Config Path |
|-------|--------|:-------------:|------------|---------------------|
| <img src="./crates/mcp-app/assets/logos/antigravity.png" width="18" height="18" align="top" alt="Google Antigravity" />&nbsp; **Google Antigravity** | JSON / JSONC | No | `stdio`, `http` | `~/.gemini/config/mcp_config.json` |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/cursor-dark.png" /><img src="./crates/mcp-app/assets/logos/cursor.png" width="18" height="18" align="top" alt="Cursor" /></picture>&nbsp; **Cursor** | JSON / JSONC | No | `stdio`, `sse`, `http` | `~/.cursor/mcp.json` |
| <img src="./crates/mcp-app/assets/logos/claude.png" width="18" height="18" align="top" alt="Claude Code" />&nbsp; **Claude Code** | JSON / JSONC | Yes | `stdio`, `sse`, `http` | `~/.claude.json` |
| <img src="./crates/mcp-app/assets/logos/claude.png" width="18" height="18" align="top" alt="Claude Desktop" />&nbsp; **Claude Desktop** | JSON / JSONC | No | `stdio` | Windows: `%APPDATA%\Claude\claude_desktop_config.json`<br>macOS: `~/Library/Application Support/Claude/claude_desktop_config.json`<br>Linux: `$XDG_CONFIG_HOME/Claude/claude_desktop_config.json` (fallback `~/.config/…`) |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/openai-dark.png" /><img src="./crates/mcp-app/assets/logos/openai.png" width="18" height="18" align="top" alt="OpenAI Codex" /></picture>&nbsp; **OpenAI Codex** | TOML | Yes | `stdio`, `http` | `$CODEX_HOME/config.toml` (fallback `~/.codex/config.toml`) |
| <img src="./crates/mcp-app/assets/logos/vscode.png" width="18" height="18" align="top" alt="VS Code" />&nbsp; **VS Code** | JSON / JSONC | No | `stdio`, `sse`, `http` | Windows: `%APPDATA%\Code\User\mcp.json`<br>macOS: `~/Library/Application Support/Code/User/mcp.json`<br>Linux: `$XDG_CONFIG_HOME/Code/User/mcp.json` (fallback `~/.config/…`) |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/windsurf-dark.png" /><img src="./crates/mcp-app/assets/logos/windsurf.png" width="18" height="18" align="top" alt="Windsurf" /></picture>&nbsp; **Windsurf** | JSON / JSONC | No | `stdio`, `sse`, `http` | `~/.codeium/windsurf/mcp_config.json` (Devin fallback: `%APPDATA%\devin\mcp_config.json` on Windows; `~/.config/devin/mcp_config.json` on macOS/Linux) |
| <img src="./crates/mcp-app/assets/logos/gemini.png" width="18" height="18" align="top" alt="Gemini CLI" />&nbsp; **Gemini CLI** | JSON / JSONC | Yes | `stdio`, `sse`, `http` | `~/.gemini/settings.json` |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/zcode-dark.png" /><img src="./crates/mcp-app/assets/logos/zcode.png" width="18" height="18" align="top" alt="ZCode" /></picture>&nbsp; **ZCode** | JSON / JSONC | Yes | `stdio`, `sse`, `http` | `~/.zcode/cli/config.json` |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/qoder-dark.png" /><img src="./crates/mcp-app/assets/logos/qoder.png" width="18" height="18" align="top" alt="Qoder" /></picture>&nbsp; **Qoder** | JSON / JSONC | Yes | `stdio`, `sse`, `http` | `$QODER_CONFIG_DIR/settings.json` (fallback `~/.qoder/settings.json`) |
| <img src="./crates/mcp-app/assets/logos/deepseek.png" width="18" height="18" align="top" alt="DeepSeek Harness (Global)" />&nbsp; **DeepSeek Harness (Global)** | YAML | Yes | `stdio`, `http` | `$DSH_HOME/cordis.patch.yml` (fallback `~/.dsh/cordis.patch.yml`) |
| <img src="./crates/mcp-app/assets/logos/deepseek.png" width="18" height="18" align="top" alt="DeepSeek Harness (Web)" />&nbsp; **DeepSeek Harness (Web)** | YAML | Yes | `stdio`, `http` | `$DSH_HOME/profiles/web/cordis.patch.yml` (fallback `~/.dsh/profiles/web/cordis.patch.yml`) |
| <img src="./crates/mcp-app/assets/logos/deepseek.png" width="18" height="18" align="top" alt="DeepSeek Harness (Desktop)" />&nbsp; **DeepSeek Harness (Desktop)** | YAML | Yes | `stdio`, `http` | `$DSH_HOME/profiles/desktop/cordis.patch.yml` (fallback `~/.dsh/profiles/desktop/cordis.patch.yml`) |

> [!NOTE]
> - All JSON-based adapters accept JSONC comments and trailing commas.
> - **Shared Config = Yes** means the host file also stores non-MCP settings, which MCP Manager always preserves on write and selective snapshot restore.
> - Open **Settings → Agent Config Paths** inside the app to inspect the exact resolved paths on your machine.

---

## Quick Start

### Prerequisites

- [Rust](https://www.rust-lang.org/tools/install) stable (`rust-version = "1.101"`, edition `2024`) with `rustfmt` and `clippy` (see [`rust-toolchain.toml`](./rust-toolchain.toml))
- Optional: `git` on `PATH` for **Git Snapshots**

### Build & Run from Source

```bash
git clone https://github.com/1gcat/mcp-manager.git
cd mcp-manager

# Run in development mode
cargo run -p mcp-app

# Build an optimized release binary
cargo build --release
```

The release executable is written to:

- **Windows:** `target/release/mcp-manager.exe`
- **macOS / Linux:** `target/release/mcp-manager`

---

## Keyboard Shortcuts

| Shortcut (Windows / Linux) | Shortcut (macOS) | Action |
|----------------------------|------------------|--------|
| `Ctrl+K` | `⌘K` | Open **Quick Jump** (workflows, agents, templates, and servers) |
| `Ctrl+R` | `⌘R` | Rescan agent configurations and templates |
| `Ctrl+S` | `⌘S` | Save the active `Source` editor or `Configuration` form |
| `Ctrl+Enter` | `⌘↵` | **Save & Test** the current server in the `Configuration` tab |

---

## Portable Data Directory

All application-owned files live under `./data` next to the executable (or beside the `.app` bundle on macOS):

| Path | Purpose |
|------|---------|
| `data/app.json` | Persisted settings (theme, locale, scan interval, probe timeout, inspector width, logging options) |
| `data/templates/` | Named portable MCP server templates |
| `data/backup/` | On-demand independent Git snapshot repository (initialized from **Git Snapshots**) |
| `data/logs/mcp-manager.<date>.log` | Rotating `tracing` & panic logs (daily rotation retaining 7 files by default; configurable in `app.json` or via `RUST_LOG`) |

There is no `data/cache` directory by design.

---

## Development

### Workspace Layout

```text
mcp-manager/
├── crates/
│   ├── mcp-core/        Pure-Rust core library (domain, 13 adapters, scan, sync, probes, Git backup)
│   └── mcp-app/         Native cpui desktop app (binary: mcp-manager), locales, brand logos, UI smoke tests
├── AGENTS.md            Guidance for coding agents
├── Cargo.toml           Workspace manifest (Edition 2024, MSRV 1.101)
└── LICENSE              MIT + No Capture License (MITNC-1.1)
```

### Verification Gate

Run all checks before committing or opening a pull request:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Useful targeted test commands:

```bash
cargo test -p mcp-core                  # core library & adapter tests (no GUI deps)
cargo test -p mcp-app --test ui_smoke   # headless cpui-test UI smoke suite
```

---

## Star History

<a href="https://www.star-history.com/#1gcat/mcp-manager&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=1gcat/mcp-manager&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=1gcat/mcp-manager&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=1gcat/mcp-manager&type=Date" />
 </picture>
</a>

---

## License

This project is licensed under the **MIT + No Capture License ([`MITNC-1.1`](./LICENSE))** (`SPDX-License-Identifier: LicenseRef-MITNC-1.1`), adopted from [`the-shop/mitnc`](https://github.com/the-shop/mitnc).

> [!IMPORTANT]
> **Permissive MIT-style terms for everyone — except Excluded Parties under conduct-based No Capture rules.**
>
> - **Permitted:** Independent developers, researchers, startups, companies, and organizations are free to use, copy, modify, merge, publish, distribute, sublicense, and sell this software under MIT-style terms (`NC` means *No Capture*, not NonCommercial). Independent non-Excluded users may also send the Work to third-party AI services for ephemeral session-scoped inference for their own non-Excluded purposes.
> - **Excluded (Conduct-Based):** Rather than naming a specific company, `MITNC-1.1` excludes any Controlled Group that trains or commissions a general-purpose AI model on public third-party works and engages in **Asymmetric Research Restriction** or **Asymmetric VIP Gating**, reserving all rights (including copyright, patent, database, and EU DSM Directive Art. 4(3) text-and-data-mining rights), subject to explicit safe harbors (such as releasing unrestricted open weights) and an automatic 30-day publicly verifiable cure exit ramp.
> - **Source-Available Notice:** Because of the conduct-based exclusion (OSD §5), `MITNC-1.1` is a **source-available** MIT-derived license rather than an OSI-approved Open Source license. See [`LICENSE`](./LICENSE) for the full legal text.
