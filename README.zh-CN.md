# aster

**用 Rust 编写的优雅、完整、安全的终端编码 Agent —— 支持 DeepSeek 官方 API 与 OpenCode，专为 macOS Intel 10.15 Catalina 打造。**

[English](README.md) | 简体中文

`aster` 是一个单文件原生二进制终端编码 Agent，面向无法安装现代 Node.js / Bun
运行时的老 Mac（尤其是 **macOS 10.15 Catalina Intel**）。它不需要 Node.js、Bun
或 Python，直接支持两种官方调用方式：

- **DeepSeek 官方 API** — `https://api.deepseek.com`
- **OpenCode Console 网关** — OpenCode **Go** 订阅与 **按量付费（pay-as-you-go）**

它提供完整的 `ratatui` 终端界面、流式输出、文件读写与精确编辑、代码搜索、带审批和
macOS Seatbelt 沙箱的 Shell 命令、可见任务计划、上下文自动压缩以及可恢复的私有会话。
模型、文件与命令输出中的终端转义序列和双向控制字符都会被清理，不会破坏你的终端。

```text
 ◆ aster │ DeepSeek · deepseek-flash   ASK   ~/projects/demo              $0.0011 · ctx 2%
╭───────────────────────────────────────────────────────────────────────────╮╭ session ────────────────────╮
│  You                                                                      ││  PLAN                       │
│ ▌ create tui-note.txt                                                     ││   No plan yet.              │
│                                                                           ││                             │
│  ◆ aster                                                                  ││  ────────────────────────── │
│    thinking                                                               ││  CHANGES                    │
│   │ I should create the file the user asked for.                          ││   tui-note.txt              │
│    ✓ write_file tui-note.txt                                              ││     +1 -0  created          │
│                                                                           ││                             │
│  ◆ aster                                                                  ││  ────────────────────────── │
│ Created tui-note.txt from the TUI.                                        ││  USAGE                      │
│                                                                           ││   requests 2                │
│                                                                           ││   input    130              │
│                                                                           ││   output   30               │
│                                                                           ││   cost     $0.0011 · bal    │
│                                                                           ││   context  ~2k / 96k (2%)   │
╰───────────────────────────────────────────────────────────────────────────╯╰─────────────────────────────╯
╭──────────────────────────────────────────────────────────────────────────────────────────────────────────╮
│ Ask Aster to build, fix, or explain…   (/help for commands)                                              │
╰──────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 Enter send · Ctrl+J newline · PgUp/PgDn scroll · /model · /help · Ctrl+B sidebar
```

## 为什么做 Aster

Claude Code、Codex、OpenCode 等现代终端 Agent 依赖较新的 macOS 与 JavaScript
运行时；Intel 处理器 + macOS 10.15 Catalina 的 Mac 无法安装这些运行时，但依然适合
写代码。

Aster 参考 [summertools](https://github.com/orgs/summertools/repositories) 的 Rust
终端工具风格，走另一条路线：

- **单个 Rust 原生二进制**：最低 macOS 10.15 部署目标，内置 rustls（不依赖
  OpenSSL / Node / Bun / Python），并为 Terminal.app 提供 256 色回退主题。
- **完整 Agent，而非聊天壳**：流式工具调用循环、文件工具、代码搜索、任务计划、
  分级审批、上下文压缩、持久化会话、可脚本化的一次性执行模式。
- **默认防御式设计**：工作区路径隔离、符号链接逃逸拦截、`.git` 保护、macOS
  Seatbelt 命令沙箱、环境变量密钥清理、强制 HTTPS、禁止重定向、API Key 脱敏与
  终端转义序列清理。

## 功能特性

- **DeepSeek 官方 API**
  - 内置 `deepseek-flash` 与 `deepseek-v4-pro` 预设。
  - 支持 `thinking` 开关与 `reasoning_effort`（`low` / `high` / `max`，`medium`
    与 `xhigh` 自动映射为 `high`）。
  - **完整回传 `reasoning_content`**：带工具调用时，所有历史 assistant 消息都会
    回传推理内容（包括没有推理内容的空字符串），满足 DeepSeek 思考模式 + 工具
    调用的强约束，恢复会话后同样有效。
- **OpenCode Console 网关**
  - 同时支持 **Go**（`/inference/go/...`）与 **按量付费**（`/inference/...`）
    的 OpenAI Chat Completions 兼容端点。
  - 每个请求携带稳定的 `x-opencode-session` 会话头（Go 必需）与规范的
    `User-Agent: aster/<version>`。
  - 解析并显示 `cost`、`opencode.billing_source`、`opencode.allowance` 等用量
    与计费信息。
- **优雅的终端界面**
  - 流式 Markdown 渲染：标题、列表、代码块、链接、行内代码与强调。
  - 可开关的思考过程（`/reasoning`）、工具调用卡片（状态、耗时、失败摘要）。
  - 侧边栏实时显示任务计划、已修改文件和用量/上下文（`Ctrl+B` 开关）。
  - 审批弹窗展示彩色 unified diff、命令内容、风险提示；`y` 本次允许、`a` 本回合
    内允许该工具、`n`/`Esc` 拒绝。
  - 模型选择器支持实时过滤（DeepSeek API / OpenCode Go / OpenCode 按量付费）、
    会话恢复选择器、帮助/状态浮层、掩码输入 API Key 引导。
- **八种工具**：`read_file`、`write_file`、`edit_file`、`list_dir`、
  `find_files`、`search_text`、`run_command`、`update_plan`。
- **三种审批模式**：`ask`（默认）、`readonly`（只读规划）、`auto`。
- **可恢复会话**：JSON 私有文件（`0600`），保存标题、计划、改动、用量与费用。
- **智能上下文管理**：达到阈值自动摘要压缩旧对话，失败时安全裁剪；支持 `/compact`。
- **可靠性**：兼容分片 SSE、缺少 `[DONE]` 的网关与 JSON 回退；仅在产生输出前对
  429/5xx 进行安全重试（遵守 `Retry-After`）；错误信息明确；支持优雅取消并清理
  子进程组。
- **脚本化 CLI**：`aster run` 支持流式文本或 `--json`、管道输入、`--auto`、
  `--read-only`、`--resume`。
- **macOS Intel Catalina 构建**：预编译归档带 `minos 10.15`，无需任何额外运行时。

## 平台支持

| 平台 | 状态 | 说明 |
| --- | --- | --- |
| macOS 10.15+ Intel（`x86_64`） | **首要目标** | 预编译归档最低系统 10.15；可用 Seatbelt 沙箱 |
| macOS 11+ Apple Silicon（`aarch64`） | 支持 | 预编译归档；可用 Seatbelt 沙箱 |
| Linux（`x86_64` / `aarch64`） | 从源码构建 | 有审批与工作区隔离；暂未提供系统级沙箱 |
| Windows | 暂不支持 | 部分 `cfg` 兼容但未测试 |

终端要求：UTF-8 环境、至少 58×16 字符；侧边栏在 104 列以上自动显示，窄终端自动
隐藏。支持 truecolor（`COLORTERM=truecolor`）与 256 色回退；设置 `NO_COLOR` 时切换
为无彩色修饰符主题。

## 安装

### 预编译包（Intel 10.15 推荐）

仓库的 [`dist/`](dist) 目录已包含可直接使用的归档与校验文件：

```text
dist/aster-v0.1.0-macos-x86_64.tar.gz     macOS 10.15+ · Intel
dist/aster-v0.1.0-macos-aarch64.tar.gz    macOS 11+   · Apple Silicon
dist/SHA256SUMS
```

随仓库附带的 `install.sh` 离线可用、逻辑简单：按当前 Mac 架构选择归档 → 用
`SHA256SUMS` 校验 SHA-256 → 只解压普通可执行文件 `aster` → 原子安装到
`~/.local/bin`（或 `$ASTER_BIN_DIR`）。**不会使用 `sudo`，不会修改 shell 启动文件，
不会执行归档内的任何脚本。**

```sh
# 在仓库目录（或包含 install.sh 与 dist/ 的文件夹）中执行
sh install.sh

# 自定义安装目录
ASTER_BIN_DIR="$HOME/bin" sh install.sh

# 安装你自己编译并信任的二进制
sh install.sh ./path/to/aster
```

如果 `~/.local/bin` 不在 `PATH` 中：

```sh
export PATH="$HOME/.local/bin:$PATH"
```

也可以手动安装：

```sh
cd dist
shasum -a 256 -c SHA256SUMS
tar -xzf aster-v0.1.0-macos-x86_64.tar.gz
mkdir -p ~/.local/bin && mv aster ~/.local/bin/aster
aster --version
```

Intel 归档在构建时使用 `MACOSX_DEPLOYMENT_TARGET=10.15` 与
`-mmacosx-version-min=10.15`，`otool -l` 显示 `minos 10.15`；不依赖 Homebrew、
Node、Python 或 OpenSSL。

> **Gatekeeper 提示：** 预编译二进制没有 Apple 公证签名（没有 Developer ID）。
> 如果通过浏览器或 AirDrop 下载的归档被 macOS 隔离、无法启动 `aster`，请先确认
> SHA-256 校验通过，然后在「系统偏好设置 → 安全性与隐私」中允许，或移除隔离属性：
> `xattr -d com.apple.quarantine ~/.local/bin/aster`
> （解压出的二进制在安装前也可能需要同样处理）。

### 从源码构建

需要 Rust 1.89+ 与 Xcode Command Line Tools：

```sh
cargo build --release --locked
./target/release/aster --version

# 或安装到 ~/.cargo/bin
cargo install --path . --locked
```

在 Intel Mac 上建议显式指定 Catalina 部署目标：

```sh
MACOSX_DEPLOYMENT_TARGET=10.15 cargo build --release --locked --target x86_64-apple-darwin
```

维护者可用以下脚本重新生成两个 macOS 归档与 `dist/SHA256SUMS`：

```sh
sh scripts/build-release.sh
```

## 快速开始

### 1. 配置 Provider 与 API Key

API Key 的解析顺序：**环境变量优先，其次 `~/.config/aster/auth.toml`（权限
`0600`）**：

```sh
# DeepSeek 官方 API
aster auth set deepseek          # 隐藏输入提示
# 或者：export DEEPSEEK_API_KEY="sk-..."

# OpenCode Console（Go 或按量付费）
aster auth set opencode          # 隐藏输入提示
# 或者：export OPENCODE_API_KEY="oc_sk_..."
```

默认配置是 `opencode` + Go 套餐 + `glm-5.3`。用命令或 TUI 的 `/model` 切换：

```sh
# DeepSeek 官方 API
aster config set provider deepseek          # 模型自动重置为 deepseek-flash
aster config set model deepseek-v4-pro      # 可选

# OpenCode Go 订阅
aster config set provider opencode
aster config set opencode_plan go
aster config set model glm-5.3

# OpenCode 按量付费（Console 余额）
aster config set provider opencode
aster config set opencode_plan payg
aster config set model deepseek-v4.1-flash
```

检查环境：

```sh
aster doctor              # 离线自检
aster doctor --online     # 额外请求模型列表验证网络与密钥
aster models --refresh    # 内置预设 + 当前 provider 的实时模型目录
```

### 2. 开始开发

```sh
cd ~/projects/my-app
aster                     # 打开交互界面（新会话）
aster chat --resume latest
```

在 TUI 中直接输入需求并回车，例如：

- `解释这个项目的结构，并指出入口文件`
- `找出失败的测试并修复，然后重新运行`
- `给 CLI 增加 --verbose 参数，更新 README 并验证`

默认 `ask` 模式下，任何写文件或执行命令的操作都会弹出审批框：`y` 本次允许，`a`
本回合内允许该工具（本次请求剩余调用不再逐一询问），`n`/`Esc` 拒绝。

## Provider 与 API 调用说明

| Provider | 套餐 | API Key 环境变量 | 默认 Chat 端点 | 默认模型 |
| --- | --- | --- | --- | --- |
| DeepSeek | 官方 API | `DEEPSEEK_API_KEY` | `https://api.deepseek.com/chat/completions` | `deepseek-flash` |
| OpenCode | Go | `OPENCODE_API_KEY` | `https://opencode.ai/inference/go/openai/v1/chat/completions` | `glm-5.3` |
| OpenCode | 按量付费 | `OPENCODE_API_KEY` | `https://opencode.ai/inference/openai/v1/chat/completions` | `glm-5.3` |

### DeepSeek 官方 API

- 默认 Base URL 为 `https://api.deepseek.com`，可用 `deepseek_base_url` 或
  `--base-url` 覆盖（支持 `/v1`、完整 `/chat/completions` 路径或本地代理）。
- 内置模型：`deepseek-flash`（当前由 DeepSeek-V4.1-Flash-1214 提供）与
  `deepseek-v4-pro`；账号支持的其它模型 id 可用 `/model <id>` 直接指定。
- 请求参数：
  - `thinking` 为 `on`/`off` 时发送 `thinking: {"type": "enabled" | "disabled"}`；
    `auto` 时不发送，沿用服务端默认值。
  - `reasoning_effort` 取 `low` / `high` / `max`（`medium`、`xhigh` 映射为 `high`）。
  - 流式请求携带 `stream_options.include_usage: true`。
- **推理回传**：回传给 DeepSeek 的每条 assistant 消息都带 `reasoning_content`
  （没有推理内容时为空字符串），覆盖带工具的每一轮请求、无工具调用的轮次以及会话
  恢复，避免 `Missing reasoning_content field` 400 错误。
- 自动上下文摘要请求使用非思考模式且不带工具，速度快、成本低。

### OpenCode Console

- Console 是模型网关，支持 OpenAI / Anthropic / Gemini / Responses 等多种协议；
  Aster 统一使用 **OpenAI Chat Completions** 端点，Console 会为所有文本模型自动
  转换协议。
- Base URL：
  - Go：`https://opencode.ai/inference/go/openai/v1`
  - 按量付费：`https://opencode.ai/inference/openai/v1`

  `opencode_base_url` 也接受根路径 `https://opencode.ai/inference` 或
  `https://opencode.ai/inference/go`，Aster 自动补全。
- 每个请求携带：
  - `Authorization: Bearer <key>`
  - `x-opencode-session: <会话 id>`（稳定的 `ses_...`，Go 套餐必需，用于路由与
    prompt cache 复用，恢复会话时保持不变）
  - `User-Agent: aster/<version>`
- 模型列表端点：同一根路径下的 `…/v1/models`；`aster models --refresh` 会调用它
  （公开目录不带 Key 也可读取，但付费模型仍需付费或 Go Key）。
- OpenCode 免费模型仅限官方 OpenCode 客户端使用，外部调用会返回 403，因此
  Aster 不列出免费模型。
- OpenCode 模型目录会更新，内置预设只是当前快照；其它允许的模型可用
  `/model <id>` 或 `aster config set model <id>`。
- 使用量里的 `cost`、`opencode.billing_source`、`opencode.allowance` 会显示在侧
  边栏和 `/status` 中。
- 不会向 OpenCode 发送 `thinking`；仅当 `effort` 不为 `auto` 时发送
  `reasoning_effort`。

### 端点安全

- 远程地址强制 HTTPS；仅本机回环地址（`localhost`、`127.0.0.1`、`::1`）允许
  HTTP，方便本地代理与测试。
- 拒绝带用户名密码、查询参数或 fragment 的 URL。
- **不跟随 HTTP 重定向**，避免凭据被转发到其它主机。
- 流式响应、错误体与模型列表均有大小上限。

## 终端界面使用

运行 `aster` 或 `aster chat`。界面分为：

- **顶栏**：Provider · 模型、审批模式徽标、工作区、费用/Token、上下文占用。
- **对话区**：用户消息、流式 Markdown、思考过程、工具卡片、提示与错误。
- **侧边栏**：`PLAN`（任务计划）、`CHANGES`（本次会话改动的文件账本）、
  `USAGE`（请求数、Token、缓存、推理、费用、上下文估算）。`Ctrl+B` 开关，宽度低于
  104 列时自动隐藏。
- **输入框**：支持多行、按字素移动光标、括号粘贴、自动换行与历史记录。
- **底栏**：上下文相关提示、旋转指示器与耗时、短暂 Toast、滚动位置提示。

### 快捷键

| 按键 | 作用 |
| --- | --- |
| `Enter` | 发送消息 / 执行斜杠命令 |
| `Ctrl+J` 或 `Alt+Enter` | 插入换行（多行输入） |
| `Esc` | 取消当前运行；拒绝审批；空闲时清空输入 |
| `Ctrl+C` | 取消当前运行；清空非空输入；空闲且输入为空时退出 |
| `Ctrl+D` | 空闲且输入为空时退出 |
| `PgUp` / `PgDn` | 按页滚动对话 |
| `Ctrl+Home` / `Ctrl+End` | 跳到顶部 / 回到最新输出 |
| `Ctrl+B` | 开关侧边栏 |
| `↑` / `↓` | 单行输入时浏览历史 |
| `Ctrl+A` / `Ctrl+E` | 行首 / 行尾 |
| `Ctrl+U` / `Ctrl+K` / `Ctrl+W` | 删除到行首 / 行尾 / 前一个词 |
| `Alt+B` / `Alt+F` 或 `Ctrl+←` / `Ctrl+→` | 按词移动 |
| `Tab` | 插入两个空格 |

审批弹窗中：`y` 本次允许，`a` 本回合内允许该工具，`n`/`Esc` 拒绝，
`↑`/`↓`/`PgUp`/`PgDn` 滚动详情，`Ctrl+C` 取消整个回合。只读工具自动执行；
`write_file`、`edit_file`、`run_command` 需要审批。

### 斜杠命令

| 命令 | 说明 |
| --- | --- |
| `/help` | 帮助浮层 |
| `/model` | 打开模型选择器（DeepSeek API / OpenCode Go / OpenCode 按量付费） |
| `/model <id>` | 为当前 provider/套餐直接设置模型 id |
| `/provider deepseek` / `/provider opencode [go\|payg]` | 切换 provider 或 OpenCode 套餐 |
| `/mode [ask\|auto\|readonly]` | 查看或切换审批模式 |
| `/compact` | 手动摘要压缩更早的对话 |
| `/new` | 开始新会话 |
| `/sessions` | 打开会话恢复选择器 |
| `/resume <id\|latest>` | 直接恢复会话 |
| `/retry` | 重试上一条请求（失败后恢复或让模型继续） |
| `/reasoning` | 显示/隐藏思考过程 |
| `/status` | Provider、端点、模式、工作区、用量、费用、计划与改动 |
| `/diff` | 列出本次会话改动的文件 |
| `/connect` | 掩码输入并保存 API Key（`0600`） |
| `/quit` | 退出 |

### 审批模式

| 模式 | 读取/搜索 | 编辑与命令 | 适用场景 |
| --- | --- | --- | --- |
| `ask`（默认） | 自动 | 每次询问，可升级为本回合内允许 | 日常开发 |
| `readonly` | 自动 | 不提供给模型 | 代码理解、规划、不可信仓库、脚本 |
| `auto` | 自动 | 自动批准 | 你信任的无人值守任务；macOS 上命令仍有 Seatbelt 沙箱 |

可用 `/mode`、`aster config set mode <mode>`，或 `chat`/`run` 的 `--auto` /
`--read-only` 参数切换。

## 一次性执行与脚本化

```sh
aster run "解释这个仓库的架构"
aster run --read-only --json "列出 src/auth.rs 中风险较高的部分"
aster run --auto "为 src/parser.rs 添加单元测试并运行"
echo "总结项目中的 TODO" | aster run --read-only
aster run --auto --resume latest "现在更新 README"
```

- **流式模式**（默认）：助手回答实时输出到 `stdout`；工具活动、提示与审批询问输出到
  `stderr`。输出会剥离终端控制序列。
- **`--json`**：结束时只在 `stdout` 输出一个 JSON 对象，进度仍在 `stderr`（`--quiet`
  可静默进度）：

```json
{
  "version": "0.1.0",
  "session_id": "ses_…",
  "provider": "deepseek",
  "opencode_plan": "go",
  "model": "deepseek-flash",
  "status": "completed",
  "text": "Created greeting.txt.",
  "error": null,
  "plan": [],
  "changes": [{"path": "greeting.txt", "added": 1, "removed": 0, "kind": "created"}],
  "usage": {"input_tokens": 32, "output_tokens": 12, "total_tokens": 44, "requests": 2}
}
```

- `status` 取值：`completed`、`cancelled`、`max_steps`、`error`。
- 退出码：`0` 完成（含达到步数上限但有部分进展）、`1` 运行/参数错误、`130` 被取消。
- **无 TUI 时的审批**：`stdin` 是终端时会交互询问 `[y] 本次 / [a] 本回合内允许该工具 / [n] 拒绝`；
  `stdin` 不是终端（CI、管道）时，所有修改类工具调用都会被**拒绝**并提示需要
  `--auto`，只读问题仍可正常使用。`--read-only` 不会向模型提供修改类工具。
  `--auto` 表示明确授权自动批准。
- `Ctrl+C` / `SIGINT` 会优雅取消：杀掉沙箱内命令所在的进程组并以 `130` 退出，不会
  留下孤儿进程。
- 未提供 prompt 参数时，`aster run` 从管道 `stdin` 读取最多 1 MiB 文本。

## CLI 速查

```text
aster [--cwd DIR] [COMMAND]

Commands:
  chat      打开交互式终端界面（无子命令时的默认行为）
  run       一次性执行并输出答案
  models    列出内置模型；--refresh 获取实时目录
  sessions  列出、查看或删除会话（也可用 rm）
  auth      set / status / clear API Key
  config    path / show / init / set
  doctor    离线诊断；--online 检查网络连通性
```

常用示例：

```sh
aster --cwd ~/projects/app chat
aster run --provider deepseek --model deepseek-v4-pro --read-only "审查代码"
aster run --provider opencode --opencode-plan payg --model kimi-k3 "……"
aster run --base-url http://127.0.0.1:8080/v1 --auto "……"   # 本地代理 / 测试
aster sessions
aster sessions show latest
aster sessions remove ses_0123456789abcdef01234567
aster auth status
aster config path
aster config set context_tokens 64000
aster config set deepseek_base_url https://api.deepseek.com
```

参数优先级：命令行参数 > 恢复会话中的 provider/model/套餐 > `config.toml` >
内置默认值。

## 工具说明

| 工具 | 审批 | 说明 |
| --- | --- | --- |
| `read_file` | 不需要 | 带行号的 UTF-8 文本读取，支持 `start_line`/`end_line` 分页（默认 200 行，最多 400 行，文件最大 2 MiB）；清理终端控制字符，保留 Tab 便于精确编辑。 |
| `write_file` | 需要 | 创建/整体覆盖文件（最大 1 MiB），自动创建父目录；审批前显示 unified diff；原子写入并保留已有权限。 |
| `edit_file` | 需要 | 精确字符串替换；找不到、不唯一、内容相同、二进制或过大都会拒绝；`replace_all` 必须显式指定；审批前显示 diff。 |
| `list_dir` | 不需要 | 有界目录树（深度 1–4，默认 2；最多 400 项）；`.git`、`node_modules`、`target` 等只显示不深入；不跟随符号链接。 |
| `find_files` | 不需要 | Glob 查找，跳过重型目录；不含 `/` 的模式匹配任意深度文件名（`*.rs`），含 `/` 的模式匹配相对路径（`src/**/*.rs`）。 |
| `search_text` | 不需要 | 字面量或正则行搜索，支持 glob 与大小写开关，返回 `path:line: 内容`，最多 300 条。 |
| `run_command` | 需要 | 在工作区根目录执行非交互 `/bin/sh -c`；安全策略护栏、环境变量清理、独立进程组、超时（默认 120 秒）、每流 1 MiB 捕获、macOS Seatbelt 沙箱。 |
| `update_plan` | 不需要 | 更新可见任务计划（最多 20 步，`pending` / `in_progress` / `completed`）。 |

路径、符号链接、`.git`、文件大小与输出上限都在审批前校验；返回给模型的工具输出会被
限制在 `max_tool_output`（默认 24,000 字符）之内。

## 会话与上下文压缩

- 会话保存在 `$XDG_STATE_HOME/aster/sessions`（默认
  `~/.local/state/aster/sessions`）或 `$ASTER_HOME/sessions`，每个会话一个 JSON 文件，
  文件权限 `0600`、目录 `0700`。
- 会话 id 形如 `ses_<24 位十六进制>`，恢复会话时继续用同一个 id 作为 OpenCode
  `x-opencode-session`，保持网关路由与 prompt cache 稳定。
- 保存内容：消息（含 DeepSeek 推理内容以便回传）、计划、改动账本、压缩摘要、用量与
  费用。**绝不保存 API Key**；空会话不会出现在列表中。
- `/retry`：如果上一轮在得到回答前失败，会重发上一条用户消息；否则请求模型继续/重试。
- **自动上下文压缩**：每次请求前估算上下文，超过 `context_tokens`（默认 96,000）的
  75% 时触发：
  - 在用户消息边界切分较早的轮次，用非思考、无工具的静默请求生成摘要（最多 12,000
    字符），替换为一条 system 摘要消息；近期轮次保持原文。
  - 摘要请求失败时回退：先裁剪旧工具输出，再整组丢弃最老的完整用户轮次，保持
    tool_call / tool_result 配对有效。
  - 只有一个用户轮次时只做安全裁剪；`/compact` 在有多个用户轮次时强制摘要。
- 界面中的上下文占用是估算值（ASCII 约 4 字符/Token，非 ASCII 保守计数）。

## 配置

路径规则：

| 内容 | 路径 |
| --- | --- |
| 配置 | `$ASTER_HOME/config.toml` 或 `$XDG_CONFIG_HOME/aster/config.toml`（默认 `~/.config/aster/config.toml`） |
| 凭据 | `$ASTER_HOME/auth.toml` 或 `~/.config/aster/auth.toml`（权限 `0600`） |
| 会话 | `$ASTER_HOME/sessions` 或 `$XDG_STATE_HOME/aster/sessions`（默认 `~/.local/state/aster/sessions`） |

设置 `ASTER_HOME` 可将配置、凭据、会话集中在一个目录，便于便携使用与测试。

### `config.toml` 参考

```toml
# Aster 配置 —— 绝不在此保存 API Key
provider = "opencode"            # opencode | deepseek
model = "glm-5.3"                # 当前模型 id
opencode_plan = "go"             # go | payg
deepseek_base_url = ""           # 空 = https://api.deepseek.com
opencode_base_url = ""           # 空 = 按套餐使用默认端点
thinking = "auto"                # auto | on | off （仅 DeepSeek）
effort = "auto"                  # auto | low | medium | high | xhigh | max
mode = "ask"                     # ask | auto | readonly
show_reasoning = true
max_steps = 32                   # 每回合最大步数 1..=100
max_retries = 3                  # 产出前 429/5xx 重试次数 0..=8
command_timeout_secs = 120       # 默认命令超时 1..=3600
context_tokens = 96000           # 上下文压缩预算 8000..=1000000
max_tool_output = 24000          # 返回模型的工具输出字符上限 1000..=200000
max_tokens = 0                   # 0 = 服务端默认；否则 256..=393216
sandbox = "auto"                 # auto | off（macOS Seatbelt）
truecolor = "auto"               # auto | on | off（256 色回退）
```

配置损坏或缺失时会安全回退到默认值并给出警告；越界数字会自动钳制。推荐用
`aster config set <key> <value>` 单项修改，或编辑文件后运行 `aster doctor` 检查。

### 凭据

| Provider | 环境变量（优先） | `auth.toml` 键 |
| --- | --- | --- |
| DeepSeek | `DEEPSEEK_API_KEY` | `deepseek = "…"` |
| OpenCode | `OPENCODE_API_KEY` | `opencode = "…"` |

`aster auth set <provider>` 使用隐藏输入或管道 stdin，原子写入 `auth.toml` 并设为
`0600`。`aster auth status` 只显示来源（环境变量或文件），不打印任何 Key 内容；读取
时如发现权限过宽会自动收紧。

## 安全与健壮性

完整威胁模型见 [SECURITY.md](SECURITY.md)。要点：

- **工作区隔离**：文件工具对每个路径做规范化，拒绝目录穿越与外部绝对路径；解析
  符号链接，阻止逃逸（写入时也拒绝悬空链接）；`.git` 内部对文件工具完全禁止读写；
  写入采用同目录临时文件 + `fsync` + 原子改名，并保留权限。
- **macOS Shell 沙箱**：`sandbox = "auto"` 时通过 `/usr/bin/sandbox-exec` 运行命令，
  生成的 Seatbelt 配置：
  - 只允许写工作区、临时目录、`/private/tmp`、`/dev/null` 以及常见开发下载缓存
    （`~/Library/Caches`、`~/.cache`、`~/.cargo/registry`、`~/.cargo/git`、`~/.npm`、
    `~/go/pkg/mod` 等）；
  - 工具链配置与 shell 点文件（如 `~/.cargo/config.toml`、`~/.zshrc`）保持只读，
    防止植入持久化；
  - 禁止读取 Aster 配置/状态目录（含 `auth.toml`）、`~/.ssh`、`~/.aws`、
    `~/.gnupg`、`~/.kube`、`~/.docker`、钥匙串、浏览器配置、shell 历史与常见凭据
    文件。
  - 包含工作区的上级目录不会被误禁；路径经过转义，不经过 shell 插值。
- **审批模式**：默认 `ask` 对每个修改类工具要求明确批准；`readonly` 直接不向模型
  提供修改类工具；非交互 `aster run` 未加 `--auto` 时自动拒绝修改操作；`--auto`
  必须在命令行显式给出。
- **安全护栏**：即使在 `auto` 模式，命令策略也会拒绝提权（`sudo`/`su`/`doas`）、
  磁盘格式化/分区、直接写块设备、关机重启、关闭 SIP/Gatekeeper 以及 `rm -rf /`。
  这是防误操作护栏，不是安全边界。
- **密钥处理**：子进程环境中名称含 `KEY`/`TOKEN`/`SECRET`/`PASSWORD`/`AUTH`/
  `COOKIE`/`PRIVATE`/`SESSION` 等模式的变量会被移除；API Key 使用 Drop 时清零的
  包装类型，Debug 输出为 `***`，错误信息出现 Key 时自动替换为 `[REDACTED]`，绝不
  进入会话文件、配置文件或子进程环境。
- **网络安全**：强制 HTTPS（回环地址例外）、禁止重定向、拒绝 URL 内嵌凭据、响应
  大小有界。
- **终端安全**：模型输出、文件内容、工具摘要、错误信息在渲染前都会移除 ESC/CSI/OSC
  序列、C0/C1 控制字符与 Unicode 双向覆盖字符；不启用鼠标追踪，保留原生文本选择；
  退出、错误、信号与主线程 panic 时恢复终端，Worker 线程 panic 被捕获为回合错误。
- **进程管理**：命令使用独立进程组；超时、取消、`SIGINT`/`SIGTERM`/`SIGHUP` 与 TUI
  退出都会杀掉整个进程组，不会留下孤儿命令。
- **会话安全**：校验会话 id、32 MiB 读取上限、加载结构校验、`0600` 原子写入。

## 开发与测试

```sh
cargo fmt --all -- --check
cargo clippy --locked --all-targets -- -D warnings
cargo test --locked --all-targets
sh scripts/build-release.sh
```

测试覆盖：

- 单元测试：终端清理、SSE 分帧、Markdown 换行、输入编辑、工作区隔离、符号链接逃逸、
  `.git` 拒绝、工具参数/执行、Shell 策略、环境变量清理、进程组超时、真实 macOS
  Seatbelt 配置、DeepSeek 推理回传、工具调用拼装等。
- 集成测试（本地模拟 HTTP/1.1 服务端）：DeepSeek 流式工具调用与 `reasoning_content`
  回传、OpenCode 请求头与计费字段、`Retry-After` 重试、错误脱敏、流中断、截断的
  工具调用不执行、审批拒绝/本回合内允许、只读工具列表、自动上下文压缩、流式取消、
  CLI 文本/JSON 输出、非交互安全、会话恢复、`SIGINT` 子进程清理、`doctor` 与
  `models --refresh`。
- 渲染测试：20×8 到 140×40 的多种终端尺寸，覆盖欢迎页、对话、侧边栏、运行/滚动
  底栏、审批弹窗、模型/会话选择器、掩码 Key 输入与信息浮层。
- 另通过真实 PTY + 模拟服务端进行了 TUI 端到端冒烟验证：欢迎页、审批 `y`、流式
  最终回答、`Ctrl+J` 多行输入、`/model` 过滤、`/status`、`/help`、`Esc` 取消、
  `/sessions` 恢复、`/new` 与 `/quit`。

## 项目结构

```text
src/
  main.rs        精简入口（SIGPIPE、错误格式化）
  cli.rs         clap 命令：chat、run、models、sessions、auth、config、doctor
  config.rs      类型化配置、路径、覆盖项与校验
  auth.rs        API Key 包装、环境变量/文件解析、私有存储
  provider.rs    Provider、套餐、端点规范化与 URL 安全校验
  models.rs      内置模型预设与实时目录解析
  api.rs         Chat Completions 客户端：SSE 累积、重试、错误映射
  sse.rs         有界 Server-Sent Events 读取器
  agent.rs       Agent 循环、工具审批、取消、上下文压缩、事件
  prompt.rs      系统提示词与 AGENTS.md / ASTER.md 读取
  session.rs     会话模型、校验、私有持久化
  tools/
    mod.rs       工具 Schema、参数校验、审批预览与执行
    workspace.rs 工作区路径隔离
    fs.rs        读写/编辑/列目录/查找/搜索与 diff
    shell.rs     命令策略护栏、Seatbelt 配置、进程组执行
  markdown.rs    Markdown/纯文本渲染与显示宽度换行
  theme.rs       truecolor / 256 色 / NO_COLOR 主题
  input.rs       按字素移动的多行输入编辑器
  app.rs         TUI 状态机、命令、浮层与按键处理
  ui.rs          ratatui 渲染
  tui.rs         终端生命周期、信号与事件循环
  sanitize.rs    终端/双向字符清理与截断
tests/
  integration.rs 模拟 HTTP 服务端 + Agent/CLI 端到端测试
dist/            预编译 macOS 归档与 SHA256SUMS
scripts/         发布构建脚本
```

项目约定：可在仓库根目录放置 `AGENTS.md` 或 `ASTER.md`（最多 32 KiB），Aster 会把
它作为项目说明加入系统提示词（读取时经过工作区边界检查，符号链接逃逸会被拒绝）。

## 已知限制

- **系统要求**：预编译包覆盖 macOS Intel 10.15+ 与 Apple Silicon 11+；Linux 从源码
  构建暂无系统级沙箱，仍有审批与工作区规则。
- **未签名二进制**：发布归档未做 Apple 公证，详见上文 Gatekeeper 提示。
- **不是虚拟机**：`auto` 模式下模型仍可读取工作区文件并使用网络；Seatbelt 已被 Apple
  标记为弃用（但 10.15 与当前 macOS 均仍提供）。请阅读 [SECURITY.md](SECURITY.md)。
- **仅 Chat Completions 协议**：原生只支持 Responses 或 Anthropic Messages 的模型通过
  OpenCode Console 的 Chat Completions 转换接入；DeepSeek 使用其 OpenAI 兼容接口。
- **暂不支持图片/PDF 输入、MCP、插件、子 Agent**；当前重点是把面向文本编码的核心
  循环在旧 Mac 上做到完整、可靠、安全。
- **OpenCode 免费模型** 仅限官方 OpenCode 客户端，Aster 无法调用。
- **模型目录会变化**：内置预设是快照，新模型请用 `aster models --refresh` 与
  `/model <id>`。
- **等待慢模型时的取消**：需要等下一个流式分片到达（或请求结束）才生效；命令类工具
  在一个轮询周期内取消并杀掉进程组。

## 许可证

MIT，详见 [LICENSE](LICENSE)。
