<div align="center">

<a href="https://github.com/1gcat/mcp-manager">
  <img src="./crates/mcp-app/assets/icon.png" width="112" height="112" alt="MCP Manager Logo" />
</a>

# MCP Manager

**基于纯 Rust 构建的轻量级原生桌面应用，一站式查看、编辑、探测、备份与同步 13 款内置编码 Agent 配置的用户级 MCP 服务。**

<p>
  <a href="./README.md">English</a> &nbsp;·&nbsp; <strong>简体中文</strong>
</p>

<p>
  <a href="./LICENSE"><img src="https://img.shields.io/badge/License-MITNC--1.1-D92D20?style=flat-square" alt="License: MITNC-1.1" /></a>
  <a href="https://www.rust-lang.org/"><img src="https://img.shields.io/badge/Rust-1.101%2B%20%7C%20Edition%202024-DEA584?style=flat-square&logo=rust&logoColor=white" alt="Rust 1.101+ Edition 2024" /></a>
  <a href="https://github.com/DEEIX-AI/cpui"><img src="https://img.shields.io/badge/UI-cpui%200.4-16A34A?style=flat-square" alt="Powered by cpui" /></a>
  <a href="#支持的-agent"><img src="https://img.shields.io/badge/Platform-Windows%20%7C%20macOS%20%7C%20Linux-2563EB?style=flat-square" alt="平台支持：Windows、macOS、Linux" /></a>
</p>

<p>
  <a href="https://github.com/1gcat/mcp-manager/stargazers"><img src="https://img.shields.io/github/stars/1gcat/mcp-manager?style=flat-square&logo=github&color=F59E0B" alt="GitHub Stars" /></a>
  <a href="https://github.com/1gcat/mcp-manager/network/members"><img src="https://img.shields.io/github/forks/1gcat/mcp-manager?style=flat-square&logo=github&color=64748B" alt="GitHub Forks" /></a>
  <a href="https://github.com/1gcat/mcp-manager/issues"><img src="https://img.shields.io/github/issues/1gcat/mcp-manager?style=flat-square&logo=github&color=0EA5E9" alt="GitHub Issues" /></a>
  <a href="https://github.com/1gcat/mcp-manager/releases"><img src="https://img.shields.io/github/v/release/1gcat/mcp-manager?style=flat-square&include_prereleases&color=16A34A" alt="GitHub Release" /></a>
</p>

<p>
  <a href="#核心特性">核心特性</a> &nbsp;·&nbsp;
  <a href="#支持的-agent">支持的 Agent</a> &nbsp;·&nbsp;
  <a href="#快速开始">快速开始</a> &nbsp;·&nbsp;
  <a href="#快捷键">快捷键</a> &nbsp;·&nbsp;
  <a href="#便携数据目录">便携数据目录</a> &nbsp;·&nbsp;
  <a href="#star-趋势">Star 趋势</a> &nbsp;·&nbsp;
  <a href="#许可证">许可证</a>
</p>

<br />

<img src="./docs/images/showcase.png" width="100%" alt="MCP Manager — 日间与夜间原生桌面界面展示" />

</div>

---

## 为什么选择 MCP Manager？

在多款 AI 编码工具之间维护 Model Context Protocol（MCP）服务配置，往往意味着反复切换不同路径、文件格式（JSON、JSONC、TOML、YAML）、字段结构与传输协议限制。

**MCP Manager** 基于 [`cpui`](https://github.com/DEEIX-AI/cpui) 将所有用户级 MCP 配置聚合到同一个原生桌面工作区中：

- **纯原生桌面体验** — 完整原生 UI 支持 **Windows、macOS 与 Linux**，无需 WebView、Electron 或 Node.js 运行时。
- **原子直写，安全可靠** — 表单保存、源码编辑、跨文档同步与快照恢复均通过临时文件原子替换立即落盘，并自动保留共享配置文件中的非 MCP 设置。
- **开箱便携** — 应用设置、可复用模板、Git 快照备份与轮转日志均集中存放在可执行文件旁的 `./data` 目录中。

---

## 核心特性

- **13 款内置编码 Agent 配置** — 自动扫描约定配置路径并内置官方品牌 PNG 图标（单色徽标提供深浅色双变体），涵盖 Google Antigravity、Cursor、Claude Code、Claude Desktop、OpenAI Codex、VS Code、Windsurf、Gemini CLI、ZCode、Qoder 与 DeepSeek Harness（Global / Web / Desktop）。
- **Precision Inspector 工作区** — 极简发丝线 `服务列表` 表格与语法高亮 `源码` 编辑器（JSON / JSONC / TOML / YAML），支持 JSON/JSONC 粘贴导入；右侧可拖拽调整宽度的检视器提供 `诊断`、`配置`、`JSON` 三标签页，并使用结构化键值编辑器管理 `env` 与 HTTP `headers`。
- **内置 MCP 连接探测** — 原生 JSON-RPC 2.0 探测器支持 `stdio`、Streamable HTTP 与旧版 SSE；支持单条测试或可取消的整份文档 `全部测试`，实时查看握手信息、协议版本、能力列表、已发现工具、资源、提示词、延迟、HTTP 状态与 `stderr` 日志。
- **差异感知同步工作台与 `同步到…`** — 在同步工作台并排比较任意源文档与目标文档的字段级差异，或通过检视器 `同步到…` 弹层快速推送单条服务；支持确认后自动创建缺失的目标配置文件，并安全跳过目标不支持的传输类型。
- **独立 Git 快照备份** — 在 `./data/backup/` 中按需维护独立 Git 快照仓库，支持提交历史查看、待提交变更检测、按 MCP 配置段选择性恢复（保留宿主共享配置文件中的非 MCP 设置）以及可选的远程推送/拉取。
- **可复用模板** — 将常用 MCP 服务组合保存为便携模板并存放于 `./data/templates/`，方便在多款 Agent 之间复用。
- **键盘优先导航** — 通过 `快速跳转`（`Ctrl+K` / `⌘K`）在工作流、Agent、模板与已索引服务间瞬时切换，并配合保存、重扫、保存并测试等常用快捷键。
- **主题与国际化** — 支持浅色 / 深色 / 跟随系统三种主题，以及由 Fluent 驱动的 `en-US` / `zh-CN` 双语界面（默认跟随系统语言，手动切换将持久化至 `data/app.json`）。

---

## 支持的 Agent

| Agent | 配置格式 | 共享配置 | 支持传输 | 默认配置路径 |
|-------|----------|:--------:|----------|--------------|
| <img src="./crates/mcp-app/assets/logos/antigravity.png" width="18" height="18" align="top" alt="Google Antigravity" />&nbsp; **Google Antigravity** | JSON / JSONC | 否 | `stdio`, `http` | `~/.gemini/config/mcp_config.json` |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/cursor-dark.png" /><img src="./crates/mcp-app/assets/logos/cursor.png" width="18" height="18" align="top" alt="Cursor" /></picture>&nbsp; **Cursor** | JSON / JSONC | 否 | `stdio`, `sse`, `http` | `~/.cursor/mcp.json` |
| <img src="./crates/mcp-app/assets/logos/claude.png" width="18" height="18" align="top" alt="Claude Code" />&nbsp; **Claude Code** | JSON / JSONC | 是 | `stdio`, `sse`, `http` | `~/.claude.json` |
| <img src="./crates/mcp-app/assets/logos/claude.png" width="18" height="18" align="top" alt="Claude Desktop" />&nbsp; **Claude Desktop** | JSON / JSONC | 否 | `stdio` | Windows：`%APPDATA%\Claude\claude_desktop_config.json`<br>macOS：`~/Library/Application Support/Claude/claude_desktop_config.json`<br>Linux：`$XDG_CONFIG_HOME/Claude/claude_desktop_config.json`（回退 `~/.config/…`） |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/openai-dark.png" /><img src="./crates/mcp-app/assets/logos/openai.png" width="18" height="18" align="top" alt="OpenAI Codex" /></picture>&nbsp; **OpenAI Codex** | TOML | 是 | `stdio`, `http` | `$CODEX_HOME/config.toml`（回退 `~/.codex/config.toml`） |
| <img src="./crates/mcp-app/assets/logos/vscode.png" width="18" height="18" align="top" alt="VS Code" />&nbsp; **VS Code** | JSON / JSONC | 否 | `stdio`, `sse`, `http` | Windows：`%APPDATA%\Code\User\mcp.json`<br>macOS：`~/Library/Application Support/Code/User/mcp.json`<br>Linux：`$XDG_CONFIG_HOME/Code/User/mcp.json`（回退 `~/.config/…`） |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/windsurf-dark.png" /><img src="./crates/mcp-app/assets/logos/windsurf.png" width="18" height="18" align="top" alt="Windsurf" /></picture>&nbsp; **Windsurf** | JSON / JSONC | 否 | `stdio`, `sse`, `http` | `~/.codeium/windsurf/mcp_config.json`（Devin 回退：Windows `%APPDATA%\devin\mcp_config.json`；macOS/Linux `~/.config/devin/mcp_config.json`） |
| <img src="./crates/mcp-app/assets/logos/gemini.png" width="18" height="18" align="top" alt="Gemini CLI" />&nbsp; **Gemini CLI** | JSON / JSONC | 是 | `stdio`, `sse`, `http` | `~/.gemini/settings.json` |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/zcode-dark.png" /><img src="./crates/mcp-app/assets/logos/zcode.png" width="18" height="18" align="top" alt="ZCode" /></picture>&nbsp; **ZCode** | JSON / JSONC | 是 | `stdio`, `sse`, `http` | `~/.zcode/cli/config.json` |
| <picture><source media="(prefers-color-scheme: dark)" srcset="./crates/mcp-app/assets/logos/qoder-dark.png" /><img src="./crates/mcp-app/assets/logos/qoder.png" width="18" height="18" align="top" alt="Qoder" /></picture>&nbsp; **Qoder** | JSON / JSONC | 是 | `stdio`, `sse`, `http` | `$QODER_CONFIG_DIR/settings.json`（回退 `~/.qoder/settings.json`） |
| <img src="./crates/mcp-app/assets/logos/deepseek.png" width="18" height="18" align="top" alt="DeepSeek Harness (Global)" />&nbsp; **DeepSeek Harness (Global)** | YAML | 是 | `stdio`, `http` | `$DSH_HOME/cordis.patch.yml`（回退 `~/.dsh/cordis.patch.yml`） |
| <img src="./crates/mcp-app/assets/logos/deepseek.png" width="18" height="18" align="top" alt="DeepSeek Harness (Web)" />&nbsp; **DeepSeek Harness (Web)** | YAML | 是 | `stdio`, `http` | `$DSH_HOME/profiles/web/cordis.patch.yml`（回退 `~/.dsh/profiles/web/cordis.patch.yml`） |
| <img src="./crates/mcp-app/assets/logos/deepseek.png" width="18" height="18" align="top" alt="DeepSeek Harness (Desktop)" />&nbsp; **DeepSeek Harness (Desktop)** | YAML | 是 | `stdio`, `http` | `$DSH_HOME/profiles/desktop/cordis.patch.yml`（回退 `~/.dsh/profiles/desktop/cordis.patch.yml`） |

> [!NOTE]
> - 所有 JSON 适配器均兼容 JSONC 注释与尾随逗号。
> - **共享配置 = 是** 表示宿主文件中还包含其他非 MCP 设置，MCP Manager 在写入和选择性恢复快照时均会完整保留这些配置。
> - 可在应用内「设置 → **Agent 配置路径**」中查看当前机器上实际解析出的完整路径。

---

## 快速开始

### 环境要求

- [Rust](https://www.rust-lang.org/tools/install) stable（`rust-version = "1.101"`，Edition `2024`），并安装 `rustfmt` 与 `clippy`（见 [`rust-toolchain.toml`](./rust-toolchain.toml)）
- 可选：`PATH` 中安装 `git`，用于 **Git 快照** 功能

### 从源码构建与运行

```bash
git clone https://github.com/1gcat/mcp-manager.git
cd mcp-manager

# 开发模式运行桌面应用
cargo run -p mcp-app

# 构建优化后的发行版可执行文件
cargo build --release
```

发行版可执行文件位于：

- **Windows：** `target/release/mcp-manager.exe`
- **macOS / Linux：** `target/release/mcp-manager`

---

## 快捷键

| 快捷键（Windows / Linux） | 快捷键（macOS） | 功能说明 |
|---------------------------|-----------------|----------|
| `Ctrl+K` | `⌘K` | 打开 **快速跳转**（工作流、Agent、模板与 MCP 服务） |
| `Ctrl+R` | `⌘R` | 重新扫描所有 Agent 配置与模板 |
| `Ctrl+S` | `⌘S` | 保存当前 `源码` 编辑器或 `配置` 表单 |
| `Ctrl+Enter` | `⌘↵` | 在 `配置` 标签页中 **保存并测试** 当前服务 |

---

## 便携数据目录

应用自有数据全部存放在可执行文件旁的 `./data` 目录（macOS 上位于 `.app` 包同级目录）：

| 路径 | 用途 |
|------|------|
| `data/app.json` | 持久化设置（主题、语言、扫描间隔、探测超时、检视器宽度、日志选项等） |
| `data/templates/` | 可复用的命名 MCP 服务模板 |
| `data/backup/` | 按需初始化的独立 Git 快照仓库（在 **Git 快照** 中管理） |
| `data/logs/mcp-manager.<date>.log` | 按周期轮转的 `tracing` 与 Panic 日志（默认按天轮转并保留 7 份，可通过 `app.json` 或 `RUST_LOG` 配置） |

按设计不存在 `data/cache` 目录。

---

## 开发与校验

### 工作区结构

```text
mcp-manager/
├── crates/
│   ├── mcp-core/        纯 Rust 核心库（领域模型、13 个适配器、扫描、同步、探测、Git 备份）
│   └── mcp-app/         原生 cpui 桌面应用（二进制名 mcp-manager）、多语言、品牌图标、UI 冒烟测试
├── AGENTS.md            面向编码 Agent 的开发规范
├── Cargo.toml           Workspace 清单（Edition 2024，MSRV 1.101）
└── LICENSE              MIT + No Capture License（MITNC-1.1）
```

### 校验门禁

提交代码或发起 Pull Request 前，请在仓库根目录执行完整校验：

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

常用拆分测试命令：

```bash
cargo test -p mcp-core                  # 核心库与适配器测试（无 GUI 依赖）
cargo test -p mcp-app --test ui_smoke   # cpui-test 无头 UI 冒烟测试
```

---

## Star 趋势

<a href="https://www.star-history.com/#1gcat/mcp-manager&Date">
 <picture>
   <source media="(prefers-color-scheme: dark)" srcset="https://api.star-history.com/svg?repos=1gcat/mcp-manager&type=Date&theme=dark" />
   <source media="(prefers-color-scheme: light)" srcset="https://api.star-history.com/svg?repos=1gcat/mcp-manager&type=Date" />
   <img alt="Star History Chart" src="https://api.star-history.com/svg?repos=1gcat/mcp-manager&type=Date" />
 </picture>
</a>

---

## 许可证

本项目采用 **MIT + No Capture License（[`MITNC-1.1`](./LICENSE)）**（`SPDX-License-Identifier: LicenseRef-MITNC-1.1`），协议源自 [`the-shop/mitnc`](https://github.com/the-shop/mitnc)。

> [!IMPORTANT]
> **面向所有非排除主体的 MIT 风格宽松授权——基于行为触发的 No Capture 排除规则。**
>
> - **允许范围：** 独立开发者、研究人员、初创团队与各类组织均可按 MIT 风格条款自由使用、复制、修改、合并、发布、分发、再许可及销售本软件（`NC` 指 *No Capture*，而非禁止商用）。独立的非排除用户仍可将本作品发送给第三方 AI 服务用于自身的瞬时会话推理，但该服务不获得任何保留、训练、评测或蒸馏权利。
> - **排除范围（基于行为）：** 与 1.0 点名特定公司不同，`MITNC-1.1` 改为基于行为界定排除主体：若某控制集团基于公开第三方作品训练或委托训练通用 AI 模型，同时实施**不对称研究限制（Asymmetric Research Restriction）**或**不对称 VIP 门控（Asymmetric VIP Gating）**，则本项目对其保留全部权利（包括著作权、专利权、数据库权及欧盟 DSM 指令第 4(3) 条等文本与数据挖掘选择退出权）；同时提供明确的安全港条款（如公开发布无限制开源权重）以及连续 30 天可公开验证整改后的自动恢复路径。
> - **Source-Available 说明：** 由于包含基于行为的排除条款（不符合 OSD §5），`MITNC-1.1` 属于基于 MIT 衍生的 **source-available（源码可用）** 协议，而非 OSI 认证的开源许可证。完整法律文本请查阅根目录 [`LICENSE`](./LICENSE)。
