# AGENTS.md

Guidance for coding agents in this repository (pure-Rust Cargo workspace + `cpui`).

## Layout

| Path | Role |
|------|------|
| `crates/mcp-core/` | Pure-Rust core library (`mcp-core`): domain, adapters, scan, sync, probes, Git backup |
| `crates/mcp-app/` | Native desktop GUI application (`mcp-app`, binary `mcp-manager`, `cpui 0.4.3`) |
| `docs/superpowers/specs/` | Product / design specs |
| `docs/superpowers/plans/` | Implementation plans |
| `.agents/skills/` | Project skills — read when the task matches the skill description |

Rust edition (`2024`) and MSRV (`1.101`) are pinned in the root `Cargo.toml` and `rust-toolchain.toml`.

## Commands (run from repo root)

### Verify (required before claiming done)

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

### Day-to-day

```bash
cargo run -p mcp-app          # run desktop app
cargo build --release         # produces target/release/mcp-manager(.exe)
cargo test -p mcp-core        # core unit & integration tests (no GUI deps)
cargo test -p mcp-app --test ui_smoke  # headless cpui-test UI smoke suite
```

Cargo mirror: `.cargo/config.toml` (rsproxy sparse index). Do not point crates.io at a lagging mirror.

## Conventions

- **Module layout:** no `mod.rs` files — use Rust 2018/2024 `name.rs` + `name/` layout only.
- **Layer boundary:** GUI code stays in `crates/mcp-app/`; all config I/O, adapters, probes, and Git backup live in `crates/mcp-core/`.
- **Write-through:** form / sync / source saves write the real agent or template file immediately via atomic temp-file persist — no dirty buffer layer.
- **Portable data:** app-owned files live under `./data` next to the executable (or beside the `.app` bundle on macOS): `app.json`, `templates/`, `backup/` (on-demand Git snapshot repo), `logs/`. No `data/cache`.
- **i18n:** user-visible strings go in `crates/mcp-app/assets/locales/en-US/app.ftl` (source) and `zh-CN/app.ftl`.
- **Clippy:** warnings are errors (`-D warnings`). Prefer fixing over `allow`.
- **rustfmt:** always `cargo fmt --all`; do not hand-fight rustfmt output.
- Prefer `Result` / `AppResult` over panics outside tests.
- Keep dependencies minimal: no Tauri, Vue, Node, `tokio`, `reqwest`, `rmcp`, or `libgit2`.

## Gotchas

- Full UI supports **Windows, macOS, and Linux**.
- Cursor / VS Code / Qoder / ZCode / Gemini CLI / Antigravity configs may be JSONC (comments / trailing commas) — use the JSONC path in adapters, not raw `serde_json` alone.
- DeepSeek has **global**, **web**, and **desktop** profiles (`deepseek-global` / `deepseek-web` / `deepseek-desktop`; legacy id `deepseek` -> web), and reads/writes all three DeepSeek Harness MCP formats (`@deepseek-ai/dsh-mcp-manager/server`, `@deepseek-ai/dsh-mcp-manager` `config.servers`, and `@deepseek-ai/dsh-mcp-client`).
- Use key/value editors for `env` and HTTP `headers` — do not reintroduce raw JSON textareas.

## Specs

When behaviour is unclear, read `docs/superpowers/specs/2026-12-21-cpui-migration-design.md` before inventing product rules.
