# aster

**用 Rust 编写的优雅、完整、安全的终端编码 Agent —— 支持 DeepSeek 官方 API 与 OpenCode，专为 macOS Intel 10.15 Catalina 打造。**

[English](README.md) | 简体中文 | [GitHub](https://github.com/summertools/aster)

`aster` 是一个单文件原生二进制终端编码 Agent，面向无法安装现代 Node.js / Bun
运行时的老 Mac（尤其是 **macOS 10.15 Catalina Intel**）。它不需要 Node.js、Bun
或 Python，直接支持两种官方调用方式：

- **DeepSeek 官方 API** — `https://api.deepseek.com`，默认 **1M 上下文**
- **OpenCode Console 网关** — OpenCode **Go** 订阅与 **按量付费（pay-as-you-go）**

它提供完整的 `ratatui` 终端界面：流式 Markdown、文件读写与精确编辑、代码搜索、
带 macOS Seatbelt 沙箱的 Shell 命令、可见任务计划、精确的上下文监控与无缝自动压缩、
**normal / economy / quality 三档 Token 配置**、按模型能力显示与配置的思考强度、
OpenCode 限时免费模型列表及思考强度说明、顶部多会话标签页、鼠标交互、可恢复与
可分叉（fork）的私有会话。默认 **BUILD** 模式无需权限询问即可自主执行，**PLAN**
模式只读规划，**Tab** 一键切换。鼠标滚轮浏览历史，点击可折叠/展开思考与工具详情、
切换模式、打开侧边栏浮层、切换标签与选择器。所有模型、文件与命令输出中的终端转义
序列和双向控制字符都会被清理，不会破坏你的终端。

```text
 1 New session ×  2 Refactor auth ×                                              + New
 ◆ aster │ DeepSeek · deepseek-flash   BUILD   ~/projects/demo   $0.0011  ·  ctx ░░░░░░   0.22% 2.2k/1M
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
│ Created tui-note.txt from the TUI.                                        ││  CONTEXT                    │
│                                                                           ││   ░░░░░░░░   0.22%          │
│                                                                           ││   2.2k/1M tokens            │
│                                                                           ││   last reply 80 actual      │
│                                                                           ││  USAGE                      │
│                                                                           ││   requests 2                │
│                                                                           ││   input    130              │
│                                                                           ││   output   30               │
│                                                                           ││   cost     $0.0011 · bal    │
╰───────────────────────────────────────────────────────────────────────────╯╰─────────────────────────────╯
╭ BUILD · auto tools · sandboxed ──────────────────────────────────────────────────────────────────────────╮
│ Ask Aster to build, fix, or explain…   type / for commands                                               │
╰──────────────────────────────────────────────────────────────────────────────────────────────────────────╯
 Enter send · Tab Build/Plan · / commands · Ctrl+T new tab · PgUp/PgDn scroll · /help
```

## 为什么做 Aster

Claude Code、Codex、OpenCode 等现代终端 Agent 依赖较新的 macOS 与 JavaScript
运行时；Intel 处理器 + macOS 10.15 Catalina 的 Mac 无法安装这些运行时，但依然适合
写代码。

Aster 参考 [summertools](https://github.com/orgs/summertools/repositories) 的 Rust
终端工具风格，走另一条路线：

- **单个 Rust 原生二进制**：最低 macOS 10.15 部署目标，内置 rustls（不依赖
  OpenSSL / Node / Bun / Python），所有主题自动转换到 Terminal.app 可用的 256 色。
- **完整 Agent，而非聊天壳**：流式工具调用循环、文件工具、代码搜索、任务计划、
  BUILD/PLAN 模式、省/高质量 Token 配置、按模型能力解析的思考强度、精确上下文监控与
  无缝自动压缩、OpenCode 免费模型清单、会话标签页、鼠标交互、持久化/可 fork 会话、
  内置主题、可脚本化的一次性执行模式。
- **默认防御式设计**：工作区路径隔离、符号链接逃逸拦截、`.git` 保护、macOS
  Seatbelt 命令沙箱、环境变量密钥清理、强制 HTTPS、禁止重定向、API Key 脱敏与
  终端转义序列清理。

## 功能特性

- **DeepSeek 官方 API**
  - 内置 `deepseek-flash` 与 `deepseek-v4-pro`，预设与默认上下文预算均为 **1M
    Token**。
  - 支持 `thinking` 开关与 `reasoning_effort`（`low` / `high` / `max`，`medium`
    与 `xhigh` 自动映射为 `high`）；`/think` 会显示并校验当前模型支持的档位。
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
- **BUILD / PLAN 模式与 Tab 切换**
  - **BUILD（默认）**：所有工具自动执行，**不需要权限询问**，`aster` 可以端到端
    完成编辑、测试、修复与验证；Shell 命令仍受安全策略、环境变量清理、进程组超时
    以及 macOS Seatbelt 沙箱约束。
  - **PLAN**：只读规划模式，不向模型提供修改类工具；即使模型臆造修改类调用也会在
    执行前被拦截。
  - 可选 **ASK** 模式（`--ask` 或 `mode = "ask"`）：恢复逐次审批弹窗与彩色 diff。
- **斜杠命令引导与补齐**
  - 输入 `/` 会在输入框上方弹出可筛选的命令面板，显示参数提示与说明。继续输入即可
    过滤，`↑`/`↓` 选择，`Tab` 补齐命令名，`Enter` 执行（必填参数命令自动填入
    `/cmd ` 等待输入），`Esc` 关闭面板。
- **11 套内置主题**
  - 默认 **One Atom Dark**，另有 One Light、GitHub Dark、GitHub Light、
    Catppuccin Mocha、Tokyo Night、Dracula、Nord、Gruvbox Dark、Rosé Pine、
    Monokai。`/theme` 打开带**实时预览**的主题选择器；每套主题自动转换为 256 色
    回退并尊重 `NO_COLOR`。
- **会话标签页**
  - 顶部标签栏显示所有打开的会话：序号、清理后的标题与可点击的 `×` 关闭按钮，右侧
    有 `+ New`，标签过多时显示 `‹`/`›` 滚动箭头。
  - `/new` 与 `/fork` 在新标签页打开结果；`/tab [n|next|prev]`、`/close`、
    `Ctrl+T`、`Ctrl+N`、`Ctrl+P` 管理标签；`/resume` 会切换到已打开的标签或新开
    标签。
  - 每个标签独立保存对话记录、滚动位置与输入草稿。Agent 回合运行期间禁止新建、
    切换或关闭标签，避免 Worker 事件落入错误会话。
- **鼠标支持**（默认开启，`mouse = false` 可关闭）
  - 滚轮滚动对话记录、浮层、选择器、命令面板与审批详情。
  - 点击思考标题或工具行折叠/展开详情；点击顶栏模式徽标或输入框标题切换 BUILD/PLAN；
    点击侧边栏区块标题打开上下文/改动/状态浮层；点击标签、`×`、`+ New`、滚动箭头、
    选择器行、斜杠命令与审批按钮。
  - macOS Terminal 中开启鼠标追踪时，按住 **Option** 拖动即可选择文本。
- **Token 配置：normal / economy / quality**
  - **`normal`（默认）**：完全保持现有行为（配置的思考/effort、完整模型窗口、配置的
    工具输出上限与步数上限），且**不显示任何配置徽标**。
  - **`economy`（省 Token，可接受较低效果）**：自动思考变为 `off` 或模型支持的最低档；
    自动压缩预算减半（1M 窗口为 500k、450k 触发）；工具输出上限收紧到 12k 字符；每回合
    步数减半（最多 16）。输入框标题显示 **`SAVE TOKENS`** 徽标。
  - **`quality`（高效果，可接受更多 Token）**：自动思考变为模型支持的最高档；保留完整
    模型上下文预算；工具输出至少 48k 字符；每回合步数翻倍（最多 100）。输入框标题显示
    **`HIGH QUALITY`** 徽标。
  - 通过 `/profile [normal|economy|quality]`（别名 `/tokens`、`/spend`）、
    `config.toml` 中 `profile = "..."`、`aster config set profile ...`、或
    `aster chat`/`run --profile ...` 配置。显式 `/think` 设置优先于配置的自动思考档位，
    其它限制仍按当前配置生效。Token 配置不会放宽任何安全边界。
- **思考强度显示与配置**
  - 输入框标题始终显示实际生效的思考强度（`think auto`、`think low`、`think max`、
    `think off` 等），`/status`、`/context`、`/profile` 与模型选择器同时显示当前配置、
    实际档位与模型支持的档位。
  - 无参数 `/think` 打开说明浮层（显示模型默认档与支持档位）；`/think <level>` 仅在
    当前模型支持时接受 `auto`、`off`、`minimal`、`low`、`medium`、`high`、`xhigh`、
    `max`，否则报错并列出支持档位。别名：`/thinking`、`/effort`。
  - DeepSeek 支持 `auto/off/low/high/max`，兼容别名按官方规则规范化映射
    （`minimal`/`low` → `low`，`medium`/`high`/`xhigh` → `high`，`max` → `max`）。
  - OpenCode 使用模型目录的能力元数据：`auto` 不发送 `reasoning_effort`；`off` 仅在
    模型支持 toggle 或显式 `none` 档时发送 `"none"`；显式档位仅在模型支持时发送，
    切换模型后不支持的设置会映射到最近的支持档位（相同距离偏向更低档位），固定推理
    模型不会收到非法 effort 参数。
  - 配置持久化为 `thinking` / `effort`，同时支持 `--thinking`、`--effort` 与
    `aster config set thinking|effort ...`。
- **OpenCode 免费模型（含思考强度与注意事项）**
  - 内置 2026-12-19 公开目录快照：10 个限时免费聊天模型，以及仅支持决策 API 的
    Jev 1.13 Free；每个模型都列出上下文窗口、支持的思考强度与隐私提示。可在 `/free`、
    模型选择器的 **OpenCode Free** 分组、`aster models`/`aster models --refresh` 中查看。
  - 通过 `/model` 选择免费模型时会自动切换到按量付费端点（免费模型列在该目录下），并
    提示限时活动与数据策略。**访问限制：** OpenCode 文档说明免费聊天模型仅限官方
    OpenCode 客户端使用，其它客户端（包括 Aster）通常即使带 API Key 也会收到 HTTP
    403/429；Aster 会给出明确错误提示，不会静默降级或绕过限制。部分免费活动会记录或
    使用请求改进模型，请勿发送机密数据。
- **精确的上下文监控与无缝自动压缩**
  - 以每个模型的真实上下文窗口为分母：DeepSeek 与多数付费 OpenCode 预设为 1M，
    Kimi 预设为 1,048,576，`qwen3.8-max` 为 262,144，`minimax-m3` 为 512,000，
    `mistral-large-4` 为 524,288，免费模型为 200k–4.19M，自定义 id 回退 1M。
    `context_tokens = 0` 表示自动；v0.1 旧配置中的 `context_tokens = 96000` 自动迁移。
  - 自动压缩在 1M 及以上预算保留 50k 余量（1M 即 950k 触发），更小窗口保留 10% 余量
    （如 200k 模型为 180k 触发）。economy 先减半预算（1M 为 500k/450k，200k 为
    100k/90k）。显式 `context_tokens` 按有效预算的 95% 触发；界面分母始终为真实窗口。
  - 有效占用 = Provider 上报基线 + 之后新增消息估算（首次回复前用本地启发式估算）。
  - 顶栏、侧边栏 CONTEXT 与 `/context` 显示有效占用、测量基线、分项拆解、Token 配置、
    实际思考强度、触发阈值与最大的 5 条消息。压缩后在同一回合继续当前请求；失败或仍
    超限时自动裁剪旧工具输出与旧轮次后继续。
- **更完整的 Agent 与会话命令**
  - `/new [title]`、`/fork [title]`、`/tab [n|next|prev]`、`/close`、
    `/rename <title>`、`/sessions`、`/resume <id|latest>`、`/export [path]`、
    `/init`、`/compact`、`/context`、`/profile`、`/think`、`/free`、`/retry`、
    `/status`、`/diff` 等。
  - CLI 提供 `aster sessions fork <id|latest> [--title TITLE]`。
- **优雅的终端界面**
  - 顶部会话标签栏、流式 Markdown、可折叠的思考与工具详情、工具调用卡片、按模式
    着色的输入框标题与边框（标题始终显示实际思考强度，仅非 normal 配置显示
    `SAVE TOKENS`/`HIGH QUALITY` 徽标）、可点击的审批按钮、会话侧边栏、带思考档位
    说明的模型选择器、`/think` 与 `/free` 浮层、主题实时预览、会话恢复选择器、掩码
    API Key 引导。
- **八种工具**：`read_file`、`write_file`、`edit_file`、`list_dir`、
  `find_files`、`search_text`、`run_command`、`update_plan`。
- **可靠性**：兼容分片 SSE、缺少 `[DONE]` 的网关与 JSON 回退；仅在产生输出前对
  429/5xx 进行安全重试（遵守 `Retry-After`）；错误信息明确；支持优雅取消并清理
  子进程组。
- **脚本化 CLI**：`aster run` 支持流式文本或 `--json`、管道输入、`--read-only`/
  `--plan`、`--auto`/`--build`、`--ask`、`--resume`。

## 平台支持

| 平台 | 状态 | 说明 |
| --- | --- | --- |
| macOS 10.15+ Intel（`x86_64`） | **首要目标** | 预编译归档最低系统 10.15；可用 Seatbelt 沙箱 |
| macOS 11+ Apple Silicon（`aarch64`） | 支持 | 预编译归档；可用 Seatbelt 沙箱 |
| Linux（`x86_64` / `aarch64`） | 从源码构建 | 有模式门控与工作区隔离；暂未提供系统级沙箱 |
| Windows | 暂不支持 | 部分 `cfg` 兼容但未测试 |

终端要求：UTF-8 环境、至少 58×16 字符；侧边栏在 104 列以上且主区域至少 19 行
（含标签栏与输入框约需 25 行终端高度）时显示，窄屏或矮屏自动隐藏。支持 truecolor
（`COLORTERM=truecolor`）与 256 色自动回退；设置 `NO_COLOR` 时切换为无彩色修饰符
主题。鼠标追踪默认开启，可用 `aster config set mouse false` 关闭；开启时在 macOS
Terminal 中按住 **Option** 拖动可选择文本。

## 安装

### 预编译包（Intel 10.15 推荐）

仓库的 [`dist/`](dist) 目录已包含可直接使用的归档与校验文件：

```text
dist/aster-v0.4.2-macos-x86_64.tar.gz     macOS 10.15+ · Intel
dist/aster-v0.4.2-macos-aarch64.tar.gz    macOS 11+   · Apple Silicon
dist/SHA256SUMS
```

随仓库附带的 `install.sh` 离线可用、逻辑简单：按当前 Mac 架构选择归档 → 用
`SHA256SUMS` 校验 SHA-256 → 只解压普通可执行文件 `aster` → 验证可运行 → 原子安装到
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
tar -xzf aster-v0.4.2-macos-x86_64.tar.gz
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
aster                     # 打开交互界面（新会话，默认 BUILD 模式）
aster chat --resume latest
```

在 TUI 中直接输入需求并回车，例如：

- `解释这个项目的结构，并指出入口文件`
- `找出失败的测试并修复，然后重新运行`
- `给 CLI 增加 --verbose 参数，更新 README 并验证`

默认 **BUILD** 模式下，Aster 会自动编辑文件并执行沙箱内命令，不再逐次弹窗询问；
按 `Tab` 可切换到 **PLAN**（只读规划），再按 `Tab` 回到 BUILD。输入 `/` 查看命令
面板，`/theme` 切换主题，`/context` 查看精确的上下文占用，`/profile economy` 或
`/profile quality` 切换省/高质量 Token 配置，`/think` 查看或设置思考强度，`/free`
查看 OpenCode 免费模型及支持的思考档位。`Ctrl+T`、`/new` 或点击 `+ New` 可打开新的
会话标签页，点击标签或按 `Ctrl+N`/`Ctrl+P` 切换；滚轮滚动对话，点击思考标题或工具行
可折叠详情。

## Provider 与 API 调用说明

| Provider | 套餐 | API Key 环境变量 | 默认 Chat 端点 | 默认模型 | 上下文 |
| --- | --- | --- | --- | --- | --- |
| DeepSeek | 官方 API | `DEEPSEEK_API_KEY` | `https://api.deepseek.com/chat/completions` | `deepseek-flash` | 1M |
| OpenCode | Go | `OPENCODE_API_KEY` | `https://opencode.ai/inference/go/openai/v1/chat/completions` | `glm-5.3` | 1M |
| OpenCode | 按量付费 | `OPENCODE_API_KEY` | `https://opencode.ai/inference/openai/v1/chat/completions` | `glm-5.3` | 1M |

### DeepSeek 官方 API

- 默认 Base URL 为 `https://api.deepseek.com`，可用 `deepseek_base_url` 或
  `--base-url` 覆盖（支持 `/v1`、完整 `/chat/completions` 路径或本地代理）。
- 内置模型：`deepseek-flash`（当前由 DeepSeek-V4.1-Flash-1214 提供，1M 上下文）与
  `deepseek-v4-pro`（1M 上下文）；账号支持的其它模型 id 可用 `/model <id>` 指定。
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
- OpenCode 模型目录会更新，内置预设只是当前快照；其它允许的模型可用
  `/model <id>` 或 `aster config set model <id>`。
- 使用量里的 `cost`、`opencode.billing_source`、`opencode.allowance` 会显示在侧
  边栏和 `/status` 中。
- 不会向 OpenCode 发送 `thinking`；`reasoning_effort` 仅在模型能力元数据支持解析后
  的档位时发送（对支持 toggle 或 `none` 档的模型，关闭思考发送 `"none"`），绝不会发送
  模型不支持的档位字符串。
- **OpenCode 免费模型（2026-12-19 快照）：** 公开目录当前列出以下限时免费模型。
  Aster 在 `/free`、模型选择器 **OpenCode Free** 分组与 `aster models` 中展示；通过
  `/model` 选择时会使用按量付费端点。OpenCode 文档明确说明免费聊天模型仅限官方
  OpenCode 客户端使用，其它客户端通常即使带 API Key 也会收到 HTTP 403/429，如被
  拒绝请改用付费或 Go 模型。部分免费活动会记录或使用请求改进模型（见备注），请勿向
  这些模型发送机密数据。

  | 模型 | ID | 上下文 | 支持的思考强度 | 备注 |
  | --- | --- | --- | --- | --- |
  | Big Pickle | `big-pickle` | 200k | 固定开启（仅 `auto`） | stealth · 数据可能用于改进模型 |
  | MiMo-V2.6-Flash Free | `mimo-v2.6-flash-free` | 200k | 固定开启（仅 `auto`） | 反馈活动 |
  | DeepSeek V4.1 Flash Free | `deepseek-v4.1-flash-free` | 200k | `auto/off/low/high/max` | 零保留 |
  | Iceman Free | `iceman-free` | 262k | 固定开启（仅 `auto`） | stealth · 数据用于改进模型 |
  | Nemotron 3.5 Super VL Free | `nemotron-3.5-super-vl-free` | 1M | `auto/off/minimal/low/medium/high/xhigh` | NVIDIA 试用日志 |
  | Nemotron 3.5 Lightning Free | `nemotron-3.5-lightning-free` | 262k | 固定开启（仅 `auto`） | NVIDIA 试用日志 |
  | Hy4 flash Free | `hy4-flash-free` | 1M | `auto/off/high` | 零保留 |
  | SubQ Savant 1.4 Free | `subq-savant-1.4-free` | 4.19M | `auto/low/high/max`（默认 high） | beta · 每日限额 · 保留用于滥用审查 |
  | Muse Ember 1.1 Free | `muse-ember-1.1-free` | 1M | `auto/minimal/low/medium/high/xhigh/max` | 区域限制 · 30 天保留 · 不用于训练 |
  | Flint 1.1 Free | `flint-v1.1-free` | 262k | 固定开启（仅 `auto`） | 数据可能用于改进模型 |
  | Jev 1.13 Free | `jev-1.13-free` | 64k | 无推理 | 仅决策（System One）API，不可用于聊天/工具 |

  `aster models --refresh` 会读取实时目录并打印当前的 `think …` 与 `free` 标记；
  官方文档偶尔还会列出仅部分区域可用的额外活动（如 Tidepool Alpha Free），公开目录
  可能不会返回。

### 端点安全

- 远程地址强制 HTTPS；仅本机回环地址（`localhost`、`127.0.0.1`、`::1`）允许
  HTTP，方便本地代理与测试。
- 拒绝带用户名密码、查询参数或 fragment 的 URL。
- **不跟随 HTTP 重定向**，避免凭据被转发到其它主机。
- 流式响应、错误体与模型列表均有大小上限。

## 终端界面使用

运行 `aster` 或 `aster chat`。界面分为：

- **标签栏**：最上方以 `序号 标题 ×` 列出打开的会话，右侧是 `+ New`，标签过多时
  显示 `‹`/`›`。当前标签高亮并使用实时会话标题；其它标签保留各自的会话、对话记录、
  滚动位置与输入草稿。
- **顶栏**：Provider · 模型、模式徽标（`BUILD` / `PLAN` / `ASK`）、工作区、费用或
  Token、以及实时上下文监控条（进度条 + 百分比 + 已用/真实窗口；免费与较小窗口模型
  会显示真实窗口，如 `200k`、`262k`）。
- **对话区**：用户消息、流式 Markdown、可折叠的思考过程、带可点击详情行的工具卡片、
  提示与错误。
- **侧边栏**（104 列以上且主区域 19 行以上，约 25 行终端高度）：`PLAN`、`CHANGES`、
  `CONTEXT`（进度条、已用/真实窗口、Provider 上报的 `last reply actual`）、`USAGE`。
  `Ctrl+B` 开关；点击区块标题打开对应浮层。
- **命令面板**：输入 `/` 时浮在输入框上方，实时筛选并显示说明；点击某行立即执行。
- **输入框**：按模式着色的圆角边框和标题。标题始终显示实际思考强度（`think auto`、
  `think low`、`think max` 等）；仅当 Token 配置为 economy/quality 时额外显示
  **`SAVE TOKENS`** 或 **`HIGH QUALITY`** 徽标，normal 模式不显示配置徽标。支持多行、
  按字素移动光标、括号粘贴、历史记录；点击标题切换模式。
- **底栏**：上下文相关提示、旋转指示器与耗时、短暂 Toast、滚动位置提示。

### 快捷键

| 按键 | 作用 |
| --- | --- |
| `Tab`（或 `Shift+Tab`） | 切换 **BUILD** ↔ **PLAN**；命令面板打开时改为补齐当前高亮命令 |
| `/` | 打开斜杠命令引导与补齐面板 |
| `↑` / `↓` | 在命令面板中选择命令；否则浏览单行输入历史 |
| `Enter` | 发送消息；命令面板中执行高亮命令（必填参数命令自动填入 `/cmd `） |
| `Ctrl+J` 或 `Alt+Enter` | 插入换行（多行输入） |
| `Esc` | 关闭命令面板；取消当前运行；关闭浮层；空闲时清空输入 |
| `Ctrl+C` | 取消当前运行；清空非空输入；空闲且输入为空时退出 |
| `Ctrl+D` | 空闲且输入为空时退出 |
| `PgUp` / `PgDn` | 按页滚动对话 |
| `Ctrl+Home` / `Ctrl+End` | 跳到顶部 / 回到最新输出 |
| `Ctrl+B` | 开关侧边栏 |
| `Ctrl+T` | 打开新会话标签页（运行回合期间禁止） |
| `Ctrl+N` / `Ctrl+P` | 切换到下一个 / 上一个标签页 |
| `Ctrl+A` / `Ctrl+E` | 行首 / 行尾 |
| `Ctrl+U` / `Ctrl+K` / `Ctrl+W` | 删除到行首 / 行尾 / 前一个词 |
| `Alt+B` / `Alt+F` 或 `Ctrl+←` / `Ctrl+→` | 按词移动 |

浮层中：`↑`/`↓` 移动或预览，`PgUp`/`PgDn` 翻页，`Enter` 确认，`Esc` 取消/关闭；
点击会话或模型行会直接选择并应用，点击浮层外部关闭。模型选择器可直接输入过滤；
主题选择器中移动会实时预览整套界面，点击某行预览、再次点击已选中的行应用，`Esc`
恢复原主题。可选 ASK 模式的审批弹窗中：`y` 本次允许，`a` 本回合内允许该工具，
`n`/`Esc` 拒绝，`↑`/`↓`/`PgUp`/`PgDn` 滚动详情，`Ctrl+C` 取消整个回合；三个操作
按钮同样可点击。

### 鼠标

鼠标追踪默认开启（`config.toml` 中 `mouse = true`）。Aster 只请求按键/滚轮按下与
SGR 坐标（`?1000h` + `?1006h`），不启用悬停/拖动移动追踪，避免鼠标在终端上移动时
产生事件洪水；滚轮与左键点击会与每帧按实际渲染结果重建的命中区域匹配：

- **滚轮**：滚动对话记录（每格 3 行）、信息/帮助浮层与审批详情，在选择器、命令面板
  与主题选择器中移动选项并触发主题实时预览。
- **输出期间稳定历史视图**：Agent 正在流式输出时向上滚动，视图会锚定在原来的对话
  行，新输出只会在下方追加，不会把视图往下推。只有滚轮滚回最底部、按 `Ctrl+End`，
  或点击对话区右下角浮动的 **`↓ Jump to latest`** 按钮，才会跳到当前正在输出的最新
  位置并恢复自动跟随。回合结束、取消或出错也不会强制滚到底部；每个标签页独立保存
  滚动位置。
- **点击**：点击标签标题切换会话、`×` 关闭标签、`+ New` 新建标签、`‹`/`›` 滚动
  标签栏。关闭标签不会删除磁盘上的会话；关闭最后一个标签会新建空会话。
- **点击**：思考标题或工具行折叠/展开详情；顶栏模式徽标或输入框标题切换 BUILD/PLAN；
  侧边栏区块标题打开上下文/改动/状态浮层；浮层行用于选择、预览或执行。
- macOS Terminal 中开启鼠标追踪时，按住 **Option** 拖动可选择并复制文本。设置
  `mouse = false`（或 `aster config set mouse false`）可完全关闭鼠标追踪，恢复原生
  文本选择。

### 斜杠命令面板

输入 `/` 会显示全部命令，继续输入自动按前缀过滤。`Enter` 立即执行高亮命令；
需要参数的 `/rename`、`/resume` 会自动填入 `/rename ` 并关闭面板等待输入。`Tab`
只补齐不执行：无参数命令补齐为完整命令，可带参数命令补齐后追加空格。`Esc` 先关闭
面板并保留输入，再按一次 `Esc` 清空输入。

### 斜杠命令

| 命令 | 说明 |
| --- | --- |
| `/help` | 帮助浮层 |
| `/model [id]` | 打开模型选择器（DeepSeek / OpenCode Go / OpenCode 按量付费 / OpenCode Free）或直接设置 id |
| `/provider [deepseek\|opencode] [go\|payg]` | 切换 provider 或 OpenCode 套餐（无参数打开模型选择器） |
| `/theme [name]` | 打开带实时预览的主题选择器，或按名称/id 切换 |
| `/mode [build\|plan\|ask]` | 查看或设置模式（`Tab` 在 BUILD/PLAN 间切换） |
| `/plan` · `/build` | 直接切换到 PLAN 或 BUILD |
| `/profile [normal\|economy\|quality]` | 查看 Token 配置说明与当前有效限制，或设置 normal（默认、不显示徽标）、economy（省 Token，`SAVE TOKENS` 徽标）、quality（高质量，`HIGH QUALITY` 徽标）；别名 `/tokens`、`/spend` |
| `/think [auto\|off\|minimal\|low\|medium\|high\|xhigh\|max]` | 查看配置/实际思考强度、模型默认档与支持档位，或为当前模型设置受支持的档位；别名 `/thinking`、`/effort` |
| `/context` | 打开精确的上下文监控（有效占用、真实窗口、基线、分项拆解、配置相关阈值、最大消息） |
| `/compact` | 手动摘要压缩更早的对话 |
| `/free` | 列出 OpenCode 免费模型、上下文窗口、支持的思考强度、访问限制与隐私提示 |
| `/new [title]` | 在新标签页开始新会话 |
| `/fork [title]` | 将当前对话分叉为新会话（新 id）并在新标签页打开 |
| `/tab [n\|next\|prev]` | 查看标签状态，或按编号/相对方向切换标签 |
| `/close` | 关闭当前标签（已保存会话保留在磁盘） |
| `/rename <title>` | 重命名并保存当前会话 |
| `/sessions` | 打开会话恢复选择器 |
| `/resume <id\|latest>` | 直接恢复会话 |
| `/export [path]` | 将会话导出为 Markdown（限工作区内；默认 `aster-session-<id8>.md`） |
| `/init` | 让 Aster 分析仓库并生成/更新 `AGENTS.md`（BUILD 模式） |
| `/retry` | 重试上一条请求（失败后恢复或让模型继续） |
| `/reasoning` | 显示/隐藏思考过程 |
| `/status` | Provider、模型、模式、主题、工作区、用量、上下文、计划与改动 |
| `/diff` | 列出本次会话改动的文件 |
| `/connect` | 掩码输入并保存 API Key（`0600`） |
| `/quit` | 退出 |

别名：`/models` → `/model`，`/clear` → `/new`，`/tokens`、`/spend` → `/profile`，
`/thinking`、`/effort` → `/think`，`/auth`、`/login` → `/connect`，
`/exit`、`/q` → `/quit`，`/?` → `/help`。

### 模式

| 模式 | 读取/搜索 | 编辑与命令 | 适用场景 |
| --- | --- | --- | --- |
| **BUILD（默认）** | 自动 | 自动批准、不弹窗；仍受工作区规则、命令护栏、密钥清理与 macOS Seatbelt 沙箱约束 | 可信仓库中的日常开发与自主任务 |
| **PLAN** | 自动 | 不提供给模型；模型臆造调用也会被拦截 | 代码理解、规划、不可信仓库、脚本 |
| **ASK（可选）** | 自动 | 每次询问，可升级为本回合内允许该工具 | 希望逐项确认每次改动时 |

`Tab` 在 BUILD ↔ PLAN 间切换；也可用 `/mode`、`aster config set mode <mode>`，或
`--auto`/`--build`、`--read-only`/`--plan`、`--ask` 参数。ASK 模式下第一次按 `Tab`
进入 PLAN，再按进入 BUILD。

## 主题

Aster 内置 11 套主题，全部以 RGB 定义；终端不支持 truecolor 时自动转换为最接近的
xterm 256 色：

| 主题 | Id | 说明 |
| --- | --- | --- |
| **One Atom Dark** | `one-atom-dark` | 默认 · 经典 Atom One Dark 蓝绿紫配色 |
| One Light | `one-light` | Atom One Light，适合明亮环境 |
| GitHub Dark | `github-dark` | GitHub 深色画布与高对比蓝色 |
| GitHub Light | `github-light` | GitHub 浅色画布 |
| Catppuccin Mocha | `catppuccin-mocha` | 柔和淡紫与粉彩 |
| Tokyo Night | `tokyo-night` | 深靛蓝夜色与电光蓝紫 |
| Dracula | `dracula` | 炭黑上的高饱和紫粉 |
| Nord | `nord` | 北欧冷调蓝灰 |
| Gruvbox Dark | `gruvbox-dark` | 温暖复古大地色 |
| Rosé Pine | `rosé-pine`（`rose-pine`） | 深松绿上的柔和玫瑰金与鸢尾紫 |
| Monokai | `monokai` | 经典高能青柠、粉红与青色 |

- `/theme` 打开主题选择器：`↑`/`↓` 移动时**整套界面实时预览**，`Enter` 应用并写入
  配置，`Esc` 恢复原主题。
- `/theme Dracula`、`/theme "One Atom Dark"` 或
  `aster config set theme one-light` 可直接切换。
- `truecolor = "auto"`（默认）按 `COLORTERM` / 终端类型选择 RGB 或 256 色；
  `truecolor = "on"` / `"off"` 强制执行；`NO_COLOR` 使用无彩色修饰符主题。

## Token 配置与思考强度

### Token 配置（normal / economy / quality）

Token 配置是一键式的“Token 消耗 ↔ 模型效果”权衡，**不会放宽任何安全边界**：工作区
隔离、BUILD/PLAN/ASK 模式门控、命令策略、环境变量清理与 Seatbelt 在所有配置下完全
一致。

| 配置 | 界面徽标 | 自动思考 | 上下文预算（1M 模型） | 工具输出 | 每回合步数（默认 32） |
| --- | --- | --- | --- | --- | --- |
| **normal**（默认） | 不显示 | 使用配置的 `thinking`/`effort`（默认 `auto`） | 完整窗口，950k 触发 | 配置上限（默认 24k） | 配置值（默认 32） |
| **economy** | `SAVE TOKENS` | 支持则 `off`，否则最低档 | 50%（500k 预算，450k 触发） | 上限收紧至 12k 字符 | 减半，最多 16 |
| **quality** | `HIGH QUALITY` | 模型支持的最高档 | 完整窗口，950k 触发 | 至少 48k 字符 | 翻倍，最多 100 |

- 配置方式：`/profile normal|economy|quality`（别名 `/tokens`、`/spend`）、
  `config.toml` 中 `profile = "normal"`、`aster config set profile economy`，或
  `aster chat`/`run --profile economy`。
- 无参数 `/profile` 打开说明浮层并显示当前有效限制（较小窗口或免费模型会显示实际
  数值，例如 200k 模型在 economy 下为 100k 预算 / 90k 触发）。
- 配置徽标**只在 economy/quality 时显示**在输入框标题中；normal 模式不显示任何配置
  徽标，默认界面保持不变。实际思考强度标签始终显示。
- 仅当 `thinking` 与 `effort` 都为 `auto` 时配置才决定自动思考档位；显式 `/think`
  会覆盖思考档位，但上下文预算、工具输出与步数限制仍按当前配置生效。

### 思考强度

- 输入框标题始终显示实际生效的思考强度（`think auto`、`think off`、`think low`、
  `think high`、`think max` 等）；`/status`、`/think`、`/context`、`/profile` 与模型
  选择器会显示配置值、实际档位与模型支持的档位。
- 无参数 `/think`（别名 `/thinking`、`/effort`）打开按模型能力生成的说明浮层，包含
  模型默认档与支持档位；`/think <level>` 仅在当前模型支持时接受 `auto`、`off`、
  `minimal`、`low`、`medium`、`high`、`xhigh`、`max`，否则报错并列出支持档位。
- **DeepSeek** 支持 `auto/off/low/high/max`，按官方规则映射别名
  （`minimal`/`low` → `low`，`medium`/`high`/`xhigh` → `high`，`max` → `max`）；
  请求发送 `thinking`（`enabled`/`disabled`）与 `reasoning_effort`（`low`/`high`/`max`）。
- **OpenCode** 使用模型目录的能力元数据：
  - `auto` 不发送 `reasoning_effort`（由服务端/模型默认决定）。
  - `off` 仅在模型具备 toggle 或显式 `none` 档时发送 `reasoning_effort: "none"`
    （如 `deepseek-v4.1-flash-free`、`hy4-flash-free`、`qwen3.8-max`、`minimax-m3`、
    按量付费的 `deepseek-v4.1-flash`）。
  - 显式档位仅在模型支持时发送；切换模型后不支持的设置会映射到最近的支持档位（相同
    距离偏向更低档位）；固定推理模型不会收到非法 effort 参数。
- `/model` 选择器每行以 `think <支持档位>` 开头；`/free` 列出每个免费模型的档位；
  `aster models` 打印 `think:` 列，`aster models --refresh` 解析实时
  `capabilities.reasoning` 元数据与 `free` 标记。
- 设置持久化为 `config.toml` 中的 `thinking`/`effort`，同时支持 `--thinking`、
  `--effort`、`--profile` 与 `aster config set`。

## 上下文监控

- **真实窗口与自动预算**：以每个模型的真实上下文窗口为分母与自动预算：DeepSeek
  与多数付费 OpenCode 预设为 **1,000,000 Token**，Kimi K3/K3.1 Pro 为 1,048,576，
  `qwen3.8-max` 为 262,144，`minimax-m3` 为 512,000，`mistral-large-4` 为
  524,288，免费模型为 200k–4.19M，自定义 id 回退为 1M。默认 `context_tokens = 0`
  表示*自动*：1M 及以上预算保留 50k 余量（1M 即 **950k 触发**），更小窗口保留 10%
  余量（如 200k 模型为 180k 触发）。economy 配置会先减半预算（1M 为 500k 预算 /
  450k 触发；200k 为 100k / 90k）。显式 `context_tokens`（8,000–4,000,000）按有效
  预算的 95% 触发；界面分母仍显示真实模型窗口。
- **旧配置迁移**：v0.1 配置中旧的默认值 `context_tokens = 96000`（且没有
  `config_version = 2`）会自动迁移为 `0`（自动模型窗口）并给出警告；其它显式预算保留。
- **精确测量**：Aster 记录：
  - **测量基线**：最近一次模型响应 Provider 上报的 prompt Token，加上随后的
    assistant 回复以及在它之后追加的每条消息的估算 Token；工具结果或新用户消息之后
    依然准确。
  - **本地下一次请求估算**：系统提示词（含 `AGENTS.md`）、工具 Schema、消息、
    压缩摘要与计划；在首次 Provider 回复前使用，并在 `/context` 中展示分项拆解。
  - 压缩、裁剪或 fork 后会重置测量基线，直到下一次回复。
- **监控入口**：
  - **顶栏**：彩色迷你进度条、相对真实窗口的精确百分比（如 `0.22%`、`41%`）与
    `已用/窗口`（如 `2.2k/1M`、`2.1k/200k`）。
  - **侧边栏 CONTEXT**：8 格进度条、相同百分比、`已用/窗口 tokens`，以及有回复后的
    `last reply N actual`。
  - **`/context`**：有效占用（分母为真实窗口）、Provider 上报的最近回复、测量基线及
    新增消息 Token、有效来源、本地下一次请求估算、Token 配置与实际思考强度、系统
    提示词/项目说明/工具/对话/摘要/计划分项拆解、与配置相关的自动压缩触发阈值与当前
    预算占用，以及占用最大的 5 条消息（角色、序号、估算 Token、内容预览）。
- **自动上下文压缩**：每次请求前有效占用超过阈值（1M 自动窗口 950k、economy 450k、
  显式预算 95%）时触发：
  - 在用户消息边界切分较早的轮次，用非思考、无工具的静默请求生成摘要（对话转录最多
    500,000 字符，摘要最多 12,000 字符），替换为一条 system 摘要消息；近期轮次保持
    原文。当前请求随后在**同一回合**基于压缩后的历史继续执行。
  - 若摘要后仍超限，或摘要请求失败/返回空内容，Aster 会裁剪旧工具输出、整组丢弃
    最老的完整用户轮次（保持 tool_call / tool_result 配对有效）并移除旧推理内容，
    重置测量基线，使当前回合能够安全继续。
  - `/compact` 在有多个用户轮次时强制摘要。

## 一次性执行与脚本化

```sh
aster run "解释这个仓库的架构"
aster run --read-only --json "列出 src/auth.rs 中风险较高的部分"
aster run "为 src/parser.rs 添加单元测试并运行"        # 默认 BUILD：无需审批提示
aster run --profile economy "总结这个模块"              # 省 Token、较低效果
aster run --profile quality --effort max "审查这个设计" # 高质量、更多 Token
aster run --ask "重构解析器"                           # 修改前逐项审批
echo "总结项目中的 TODO" | aster run --read-only
aster run --resume latest "现在更新 README"
```

- **流式模式**（默认）：助手回答实时输出到 `stdout`；工具活动、提示与审批询问输出到
  `stderr`。输出会剥离终端控制序列。
- **`--json`**：结束时只在 `stdout` 输出一个 JSON 对象，进度仍在 `stderr`（`--quiet`
  可静默进度）：

```json
{
  "version": "0.4.2",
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
- **`aster run` 的模式**：
  - 默认 **BUILD** 自动执行修改类工具（macOS 上 Shell 仍在 Seatbelt 沙箱内），
    不再需要 `--auto`。
  - `--plan` / `--read-only` 进入只读 PLAN，不提供修改类工具。
  - `--ask` 恢复审批询问；如果 `stdin` 不是终端则拒绝修改操作并给出提示，只读问题
    仍可正常使用。
- `Ctrl+C` / `SIGINT` 会优雅取消：杀掉沙箱内命令所在的进程组并以 `130` 退出，不会
  留下孤儿进程。
- 未提供 prompt 参数时，`aster run` 从管道 `stdin` 读取最多 1 MiB 文本。

## CLI 速查

```text
aster [--cwd DIR] [COMMAND]

Commands:
  chat      打开交互式终端界面（无子命令时的默认行为）
  run       一次性执行并输出答案
  models    列出内置模型及上下文；--refresh 获取实时目录
  sessions  list / show / remove（rm）/ fork
  auth      set / status / clear API Key
  config    path / show / init / set
  doctor    离线诊断；--online 检查网络连通性
```

常用示例：

```sh
aster --cwd ~/projects/app chat
aster run --provider deepseek --model deepseek-v4-pro --plan "审查代码"
aster run --provider opencode --opencode-plan payg --model kimi-k3 "……"
aster run --base-url http://127.0.0.1:8080/v1 "……"          # 本地代理 / 测试
aster sessions
aster sessions show latest
aster sessions fork latest --title "方案 B"
aster sessions remove ses_0123456789abcdef01234567
aster auth status
aster config path
aster config set context_tokens 64000
aster config set theme tokyo-night
aster config set deepseek_base_url https://api.deepseek.com
```

参数优先级：命令行参数 > 恢复会话中的 provider/model/套餐 > `config.toml` >
内置默认值。

## 工具说明

| 工具 | 修改类 | 说明 |
| --- | --- | --- |
| `read_file` | 否 | 带行号的 UTF-8 文本读取，支持 `start_line`/`end_line` 分页（默认 200 行，最多 400 行，文件最大 2 MiB）；清理终端控制字符，保留 Tab 便于精确编辑。 |
| `write_file` | 是 | 创建/整体覆盖文件（最大 1 MiB），自动创建父目录；审批预览与 Ask 模式中显示 unified diff；原子写入并保留已有权限。 |
| `edit_file` | 是 | 精确字符串替换；找不到、不唯一、内容相同、二进制或过大都会拒绝；`replace_all` 必须显式指定。 |
| `list_dir` | 否 | 有界目录树（深度 1–4，默认 2；最多 400 项）；`.git`、`node_modules`、`target` 等只显示不深入；不跟随符号链接。 |
| `find_files` | 否 | Glob 查找，跳过重型目录；不含 `/` 的模式匹配任意深度文件名（`*.rs`），含 `/` 的模式匹配相对路径（`src/**/*.rs`）。 |
| `search_text` | 否 | 字面量或正则行搜索，支持 glob 与大小写开关，返回 `path:line: 内容`，最多 300 条。 |
| `run_command` | 是 | 在工作区根目录执行非交互 `/bin/sh -c`；安全策略护栏、环境变量清理、独立进程组、超时（默认 120 秒）、每流 1 MiB 捕获、macOS Seatbelt 沙箱。 |
| `update_plan` | 否 | 更新可见任务计划（最多 20 步，`pending` / `in_progress` / `completed`）。 |

BUILD 模式下修改类工具自动执行；PLAN 模式下不向模型提供，并会在执行器层拦截臆造
调用；ASK 模式下需要审批（本回合内可对同一工具选择始终允许）。路径、符号链接与
`.git` 限制在工具执行前校验；返回给模型的工具输出限制在 `max_tool_output`（默认
24,000 字符）以内。

## 会话与 Fork

- 会话保存在 `$XDG_STATE_HOME/aster/sessions`（默认
  `~/.local/state/aster/sessions`）或 `$ASTER_HOME/sessions`，每个会话一个 JSON 文件，
  文件权限 `0600`、目录 `0700`。
- 会话 id 形如 `ses_<24 位十六进制>`，恢复会话时继续用同一个 id 作为 OpenCode
  `x-opencode-session`，保持网关路由与 prompt cache 稳定。
- 保存内容：消息（含 DeepSeek 推理内容以便回传）、计划、改动账本、压缩摘要、用量与
  费用、Provider 上报的 `last_prompt_tokens`、以及 fork 的 `parent_id`。**绝不保存
  API Key**；空会话不会出现在列表中。
- **会话标签**：`/new`、`Ctrl+T`、`+ New` 或从空白页启动会打开标签；
  `/tab [n|next|prev]` 与 `Ctrl+N`/`Ctrl+P` 切换标签。每个标签独立保存对话记录、
  滚动位置与输入草稿。标题显示前会清理控制字符；Agent 回合运行期间禁止创建、切换
  或关闭标签，确保 Worker 事件归属当前可见会话。关闭标签不会删除磁盘上的 JSON；
  关闭最后一个标签会新建空会话。
- **Fork**（`/fork [title]` 或 `aster sessions fork <id|latest> [--title …]`）：
  创建全新 id 的会话，复制对话、计划、压缩摘要与改动账本，重置用量与上下文计数并
  记录父会话 id；TUI 中 fork 会立即在**新标签页**打开，原会话保留在原标签中不受影响。
- **Resume**（`/resume <id|latest>` 或 `/sessions`）：若会话已在标签中打开则切换
  过去，当前为空白的初始标签则原地替换，否则在新标签页打开。
- **Rename**（`/rename <title>`）：更新标题并保存。
- **Export**（`/export [path]`）：将 Markdown 记录导出到工作区内（默认
  `aster-session-<id8>.md`，路径隔离与文件工具一致）；工具输出使用安全代码围栏，
  推理内容折叠在 `<details>` 中。
- `/retry`：如果上一轮在得到回答前失败，会重发上一条用户消息；否则请求模型继续/重试。
- `/init`：请求模型阅读仓库并创建/更新 `AGENTS.md`（仅 BUILD 模式）。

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
thinking = "auto"                # auto | on | off（DeepSeek；OpenCode 使用 effort）
effort = "auto"                  # auto | minimal | low | medium | high | xhigh | max
profile = "normal"               # normal（默认，不显示徽标）| economy | quality
mode = "build"                   # build（默认，自动工具）| plan | ask
theme = "one-atom-dark"          # 任意内置主题 id
show_reasoning = true
max_steps = 32                   # 每回合最大步数 1..=100
max_retries = 3                  # 产出前 429/5xx 重试次数 0..=8
command_timeout_secs = 120       # 默认命令超时 1..=3600
config_version = 2               # 内部配置版本（用于迁移）
context_tokens = 0               # 0 = 自动模型窗口；或 8000..=4000000 显式预算（95% 触发）
max_tool_output = 24000          # 返回模型的工具输出字符上限 1000..=200000
max_tokens = 0                   # 0 = 服务端默认；否则 256..=393216
sandbox = "auto"                 # auto | off（macOS Seatbelt）
mouse = true                     # 鼠标滚轮 + 点击；false 恢复原生文本选择
truecolor = "auto"               # auto | on | off（256 色回退）
```

配置损坏或缺失时会安全回退到默认值并给出警告；越界数字会自动钳制。旧配置中的
`mode = "auto"` 会加载为 BUILD，`mode = "readonly"` 会加载为 PLAN。旧版 v0.1 的
`context_tokens = 96000`（没有 `config_version = 2`）会自动迁移为 `0`（自动模型
窗口）；随时可用 `aster config set context_tokens 0` 恢复自动模式。`profile` 默认
`normal`，`aster config set profile economy|quality` 切换 Token 配置。
`thinking`/`effort` 是 `/think` 的持久化形式；切换模型时会保留设置并把不支持的档位
安全映射到最近的支持档位。OpenCode 免费模型建议通过 `/model`（**OpenCode Free** 分组）
选择，会自动切换到按量付费套餐；手动编辑配置时需同时设置 `opencode_plan = "payg"`。
未知主题会给出警告并回退到 `one-atom-dark`。推荐用 `aster config set <key> <value>`
单项修改，或编辑文件后运行 `aster doctor` 检查。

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
  符号链接，阻止逃逸（写入时也拒绝悬空链接）；`.git` 内部对文件工具完全禁止读写，
  并且不允许把 `.git` 目录本身作为工作区；写入采用同目录临时文件 + `fsync` + 原子
  改名，并保留权限。
- **BUILD 自动但有边界**：默认 BUILD 不弹审批框，但每条命令仍经过安全策略护栏、
  环境变量密钥清理、独立进程组超时/取消处理，以及 macOS Seatbelt 沙箱；PLAN 模式
  阻断全部修改类工具；可选 ASK 模式恢复逐次审批。Token 配置与思考强度只改变模型参数
  与限制，绝不会放宽模式门控、工作区隔离、命令策略或 Seatbelt。免费 OpenCode 活动
  带有隐私提示（部分会记录或用于改进模型），选择时会显示警告；Aster 不会把数据发送到
  你未选择的模型。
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
- **安全护栏**：即使在 BUILD 模式，命令策略也会拒绝提权（`sudo`/`su`/`doas`）、
  磁盘格式化/分区、直接写块设备、关机重启、关闭 SIP/Gatekeeper 以及 `rm -rf /`。
  这是防误操作护栏，不是安全边界。
- **密钥处理**：子进程环境中名称含 `KEY`/`TOKEN`/`SECRET`/`PASSWORD`/`AUTH`/
  `COOKIE`/`PRIVATE`/`SESSION` 等模式的变量会被移除；API Key 使用 Drop 时清零的
  包装类型，Debug 输出为 `***`，错误信息出现 Key 时自动替换为 `[REDACTED]`，绝不
  进入会话文件、配置文件或子进程环境。
- **网络安全**：强制 HTTPS（回环地址例外）、禁止重定向、拒绝 URL 内嵌凭据、响应
  大小有界。
- **终端安全**：模型输出、文件内容、工具摘要、错误信息（包括标签标题）在渲染前都会
  移除 ESC/CSI/OSC 序列、C0/C1 控制字符与 Unicode 双向覆盖字符。鼠标事件只会命中
  服务端渲染的界面区域，模型输出无法伪造点击；设置 `mouse = false` 可关闭鼠标追踪。
  退出、错误、信号与主线程 panic（含关闭鼠标追踪）时都会恢复终端，Worker 线程 panic
  被捕获为回合错误。
- **进程管理**：命令使用独立进程组；超时、取消、`SIGINT`/`SIGTERM`/`SIGHUP` 与 TUI
  退出都会杀掉整个进程组，不会留下孤儿命令。
- **会话安全**：校验会话 id 与父会话 id、32 MiB 读取上限、加载结构校验、`0600`
  原子写入；`/export` 同样受工作区路径隔离约束。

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
  Seatbelt 配置、DeepSeek 推理回传、工具调用拼装、主题配色与 RGB→256 转换、斜杠命令
  过滤/补齐、主题实时预览/应用/取消、Tab 切换 BUILD/PLAN、会话标签与运行中保护、
  fork/rename/export、鼠标点击/滚轮命中测试、上下文辅助函数、旧配置迁移与精确
  上下文标签、Token 配置与有效限制、官方与免费模型的思考强度解析/校验、OpenCode
  能力元数据解析（思考档位、free 标记）。
- 集成测试（本地模拟 HTTP/1.1 服务端）：DeepSeek 流式工具调用与 `reasoning_content`
  回传、OpenCode 请求头与计费字段、`Retry-After` 重试、错误脱敏、流中断、截断的
  工具调用不执行、BUILD 无需审批执行、PLAN 拦截臆造修改、ASK 拒绝/本回合允许、
  只读工具列表、950k 触发（1M 自动窗口）的自动上下文压缩与摘要失败回退裁剪（均在同一
  回合继续）、Provider prompt Token 基线、Token 配置（normal/economy/quality）对请求
  参数的影响、DeepSeek/OpenCode 按模型能力解析的推理参数、流式取消、CLI 文本/JSON
  输出、CLI `models`/`doctor` 的配置与思考强度输出、CLI fork/恢复、`SIGINT` 子进程
  清理、`doctor` 与 `models --refresh`。
- 渲染测试：20×8 到 140×40 的多种终端尺寸，覆盖欢迎页、对话、侧边栏、运行/滚动
  底栏、标签栏与溢出导航、仅非 normal 显示的 Token 配置徽标与始终显示的 think 标签、
  带思考档位的免费模型选择器行、审批弹窗、斜杠命令面板、模型/会话/主题选择器、掩码
  Key 输入、上下文监控与信息浮层，以及 truecolor、256 色与无彩色三种主题。
- 另通过真实 PTY + 模拟服务端进行了端到端冒烟验证：欢迎页与标签栏、`/` 引导与过滤、
  BUILD 自动执行、`/profile`、`/think`、`/free`、配置徽标显示/隐藏与 think 强度显示、
  主题实时预览、`Ctrl+J` 多行输入、`Tab` 切换 BUILD/PLAN 并持久化、精确 `/context`、
  `/fork`、`/rename`、`/export`、`/sessions`、`/new`、`/tab`、`/close` 与实时标签
  切换、SGR 鼠标滚轮/点击、`Esc` 取消与恢复、`/quit`。

### CI/CD（GitHub Actions）

- **`.github/workflows/ci.yml`**：在 push 到 `main`、Pull Request 与手动触发时运行，
  默认只读权限、concurrency 取消过期运行、Cargo 缓存与超时限制：
  - `ubuntu-24.04`：`cargo fmt --all -- --check`、`cargo clippy --locked
    --all-targets -- -D warnings`、`cargo test --locked --all-targets`。
  - `macos-15`（arm64）与 `macos-15-intel`（x86_64）：完整测试套件，以及
    Release 构建冒烟测试（`cargo build --locked --release` 与 `aster --version`）。
- **`.github/workflows/release.yml`**：推送 `v[X.Y.Z]` 标签时触发：
  1. **校验**（`ubuntu-24.04`）：标签必须等于 `v` + `Cargo.toml` 版本，
     `Cargo.lock` 版本一致，`CHANGELOG.md` 存在对应章节；随后通过 fmt、clippy
     与全部测试。
  2. **原生构建**：`macos-15-intel`（`x86_64-apple-darwin`，最低 macOS `10.15`）
     与 `macos-15`（`aarch64-apple-darwin`，最低 macOS `11.0`）分别构建，校验
     `aster --version`、`lipo` 架构与 `otool -l` 的 `minos`，打包仅含常规文件
     `aster` 的归档，并在临时目录用 `SHA256SUMS` 冒烟测试 `install.sh`。
  3. **发布**（仅该 job 拥有 `contents: write`）：校验两个归档名称、每个归档只含
     `aster`，生成排序后的 `SHA256SUMS`，发布 GitHub Release 并通过 GitHub API
     校验 Release 非草稿且附件恰为两个归档与 `SHA256SUMS`。
- 本地发布流程：

  ```sh
  # 1. 更新 Cargo.toml/Cargo.lock、CHANGELOG.md 与 README 中的版本和 dist 名称
  sh scripts/build-release.sh        # 可选：同步仓库内 dist/ 镜像
  git commit -am "vX.Y.Z"
  git tag -a "vX.Y.Z" -m "aster vX.Y.Z"
  git push origin main "vX.Y.Z"      # 推送标签触发 Release workflow
  ```

## 项目结构

```text
src/
  main.rs        精简入口（SIGPIPE、错误格式化）
  cli.rs         clap 命令：chat、run、models、sessions（含 fork）、auth、config、doctor
  config.rs      类型化配置、路径、覆盖项、Token 配置、思考强度解析与旧版迁移
  auth.rs        API Key 包装、环境变量/文件解析、私有存储
  provider.rs    Provider、套餐、端点规范化与 URL 安全校验
  models.rs      内置付费/免费模型预设（上下文与推理能力）与实时目录解析
  api.rs         Chat Completions 客户端：SSE 累积、重试、错误映射
  sse.rs         有界 Server-Sent Events 读取器
  agent.rs       Agent 循环、模式门控、工具审批、上下文压缩、事件
  prompt.rs      系统提示词与 AGENTS.md / ASTER.md 读取
  session.rs     会话模型、Fork、Markdown 导出、私有持久化
  tools/
    mod.rs       工具 Schema、参数校验、审批预览与执行
    workspace.rs 工作区路径隔离
    fs.rs        读写/编辑/列目录/查找/搜索与 diff
    shell.rs     命令策略护栏、Seatbelt 配置、进程组执行
  markdown.rs    Markdown/纯文本渲染与显示宽度换行
  theme.rs       11 套 RGB 主题、自动 256 色转换、NO_COLOR
  input.rs       按字素移动的多行输入编辑器
  app.rs         TUI 状态机、会话标签、斜杠面板、Token 配置/思考/免费模型浮层、上下文监控与按键/鼠标处理
  ui.rs          ratatui 渲染、标签栏与鼠标命中区域
  tui.rs         终端生命周期、信号与事件循环
  sanitize.rs    终端/双向字符清理与截断
tests/
  integration.rs 模拟 HTTP 服务端 + Agent/CLI 端到端测试
dist/            预编译 macOS v0.4.2 归档与 SHA256SUMS
scripts/         发布构建脚本
```

项目约定：可在仓库根目录放置 `AGENTS.md` 或 `ASTER.md`（最多 32 KiB），Aster 会把
它作为项目说明加入系统提示词（读取时经过工作区边界检查，符号链接逃逸会被拒绝）。

## 已知限制

- **系统要求**：预编译包覆盖 macOS Intel 10.15+ 与 Apple Silicon 11+；Linux 从源码
  构建暂无系统级沙箱，仍有模式门控与工作区规则。
- **未签名二进制**：发布归档未做 Apple 公证，详见上文 Gatekeeper 提示。
- **不是虚拟机**：默认 BUILD 模式会无提示地修改工作区文件、执行命令并可使用网络；
  Seatbelt 限制文件写入并隐藏凭据存储，但不封锁网络。不可信仓库请使用 PLAN 或可选
  ASK。Seatbelt 已被 Apple 标记为弃用（但 10.15 与当前 macOS 均仍提供）。请阅读
  [SECURITY.md](SECURITY.md)。
- **仅 Chat Completions 协议**：原生只支持 Responses 或 Anthropic Messages 的模型通过
  OpenCode Console 的 Chat Completions 转换接入；DeepSeek 使用其 OpenAI 兼容接口。
- **暂不支持图片/PDF 输入、MCP、插件、子 Agent**；当前重点是把面向文本编码的核心
  循环在旧 Mac 上做到完整、可靠、安全。
- **OpenCode 免费模型** 已列出并可选择，但 OpenCode 文档说明其仅限官方 OpenCode
  客户端使用，Aster 请求通常会收到 HTTP 403/429；限时活动可能受区域限制，部分会记录
  或使用请求改进模型。
- **模型目录会变化**：内置预设与思考能力是 2026-12-19 公开目录的快照，新模型请用
  `aster models --refresh` 与 `/model <id>`；实时刷新输出包含当前 `think` 档位与
  `free` 标记。自定义模型 id 使用 1M 回退上下文窗口并透传配置的思考档位；若网关模型
  窗口更小，请显式设置 `context_tokens`。
- **Token 配置只是权衡，不是效果保证**：economy 降低推理档位与各项限制（效果可能
  下降），quality 提高档位与限制（Token 消耗上升）；显式 `/think` 优先于配置的自动
  思考选择，不同 Provider 的 Token 计数也会因分词器而异。
- **等待慢模型时的取消**：需要等下一个流式分片到达（或请求结束）才生效；命令类工具
  在一个轮询周期内取消并杀掉进程组。

## 许可证

MIT，详见 [LICENSE](LICENSE)。
