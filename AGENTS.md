# AGENTS.md — jianjie-rpi-state 开发指南

面向在本仓库上开发/调试的 AI 代理与人类开发者。阅读本文后应能定位任何功能代码、按既有范式新增能力、并在本地完成验证。

## 项目概述

rpi 原生 Rust cdylib 扩展，为 rpi TUI 提供四个功能：会话状态栏、任务摘要（brief）、提示词增强（enhance）、`#` Skill/MCP 补全（mentions）。宿主通过统一 C ABI（`rpi_plugin_register`）加载本扩展；扩展通过 SDK 的 `PluginApi` 结构调用宿主（注册回调 + runtime action）。

- SDK：`rpi-plugin-sdk 0.36`（ABI v4，`plugin_abi = 4`）
- 工具链：Rust stable，MSVC target（Windows）
- 外部依赖仅 `serde_json` + `reqwest`（blocking，rustls-tls）；模型凭据不进扩展代码，从 RPI `models.json` 运行时读取

## 技术方案

### 与宿主的交互模型

扩展与宿主的全部交互经由两条通道：

1. **注册（plugin → host）**：`register` 入口内通过 `PluginApi` 的函数指针槽位登记能力——事件处理器、runtime action、命令、shortcut、autocomplete provider、UiComponent 面板等。所有槽位是 `Option`，使用前判空（老宿主兼容）。
2. **runtime action（plugin → host，同步）**：`RuntimeActionId` 枚举（SDK `lib.rs`）定义全部宿主服务；扩展经 `ActionApi::call()`（`src/host/action.rs`）以 JSON 请求/应答调用。可在任意线程调用（SDK 契约），本扩展的后台线程即依赖此点。

### 关键运行时约束（违反会出错）

- **宿主只路由已 `register_shortcut` 声明的按键**到扩展 `Input` handler；未声明的按键永远到不了扩展。
- **`IndependentRun`（action 33）要求活跃的顶层工具调用上下文**。事件回调（如 `BeforeAgentStart`）及其后台线程发起会被拒绝（rc≠0）。brief/enhance 因此不走此通道，改用扩展自己的后台 HTTP。
- **`UiDialog`（action 17）不要求工具上下文**，可从后台线程发起，`open` 会同步阻塞等待 TUI 应答（宿主特意在独立线程 spawn）。F2 增强的选择框基于此。
- **`begin_shutdown`（reload/卸载前）期间宿主 action 已 stale**：只能做本地文件操作，禁止调用 runtime action。
- **命令 handler 是宿主→插件的同步调用**：插件不能在异步回调里反向"再打开一个命令 UI"；需要交互式 UI 的功能必须把模型调用放在 handler 同步路径内，或改用 `UiDialog`。
- **扩展内存状态随实例销毁**：reload/重启后 `History` 等内存缓存清零；跨实例数据必须落盘（见 persistHistory）。

### 模型调用通道

统一走扩展自己的后台 HTTP（`src/brief/http.rs`）：

- 请求构造按 provider `api` style 分派（`build_request`，当前支持 `openai-completions`；新接口在此加 adapter）。
- 响应解析独立成解析层（`src/brief/response.rs`，`response::parse(api_style, body)`），新接口在此加 parser；两者都以 `api` style 为 key，新增接口两处各加一个分支 + 单测。
- 凭据从 `~/.rpi/agent/models.json` 按 `provider` 读取 `baseUrl`/`apiKey`，仅存内存，绝不写日志。

## 目录结构与模块职责

```text
src/
├── lib.rs              # ABI 入口 rpi_plugin_register + register_all 注册编排（顺序敏感）
├── host/               # 宿主桥接层：与 PluginApi ABI 打交道的唯一区域
│   ├── action.rs       #   ActionApi：runtime_action/free_string/user_data 快照（Copy，可跨线程）
│   ├── command.rs      #   host 指针快照/恢复：命令回调（拿不到 &PluginApi）经此组装 ActionApi
│   └── llm.rs          #   IndependentRun 客户端（保留，现有 brief/enhance 已改走 HTTP）
├── events/             # 事件层
│   ├── store.rs        #   StateStore：会话指标快照 + apply_usage/assistant_text
│   ├── dispatch.rs     #   on_event 事件分发（store/history 更新）+ FFI 回调 + Input 路由
│   └── registry.rs     #   register：事件注册、全局句柄、1s 定时线程、lifecycle 钩子
├── brief/              # 摘要功能子模块（入口 brief.rs）
│   ├── http.rs         #   模型 HTTP 请求构造（按 api style）+ models.json 凭据读取
│   ├── response.rs     #   响应解析层（按 api style 分派 parser）
│   ├── panel.rs        #   editor.above 独立面板 register/show/hide
│   ├── persist.rs      #   persistHistory 缓存文件（原子写、滚动、损坏容错）
│   └── log.rs          #   （已迁移至 src/logger/，文件仅存留历史可忽略）
├── status/             # 状态栏功能子模块（入口 status/mod.rs）
│   ├── mod.rs          #   SetStatus 输出 + compose 拼装入口 + git 缓存
│   ├── render.rs       #   段注册表（SegmentId）、段渲染、单行拼装
│   └── git.rs          #   git 仓库/分支采集（1s 节流）
├── mentions/           # `#` 补全功能子模块
│   ├── mod.rs          #   注册、autocomplete FFI 回调、# token 解析、MCP 候选源
│   ├── sources.rs      #   skill 目录扫描（项目/全局/skillDirs）与 frontmatter 解析
│   └── fuzzy.rs        #   乱序匹配打分与排序（前缀>子串>乱序，短名优先）
├── logger/             # 成对 JSONL 审计日志工具（brief/enhance 共用）
│   └── mod.rs          #   LogInput/LogConfig/LogKind + write_pair（含 keepPairs 截断）
├── brief.rs            # 摘要入口：F2 外的触发、HTTP 调用编排、面板更新、persist 转发
├── enhance.rs          # F2 增强：shortcut 注册、按键匹配、增强流程、selector/input 交互、Ctrl+Z
├── history.rs          # user/assistant 配对历史（内存）+ snapshot/restore（供 persist）
├── settings.rs         # RPI settings.json（jianjieRpiState 命名空间）解析 + 默认提示词模板
├── slots.rs            # /slots 槽位 demo 命令
├── utils/              # 纯函数工具：format（token/时长/时钟）、text（截断）
└── tests/behavior.rs   # 集成测试（AC 验收用例）
```

### 注册编排（lib.rs `register_all`，顺序即依赖）

1. `status::register`（SetStatus 初始化）
2. 构造 `ActionApi` + `EventContext` → `events::register`（事件/定时线程/lifecycle）
3. `GetExecutionContext` 拉取初始上下文并刷新状态栏
4. `brief::register`（摘要面板）、`enhance::register`（F2/Ctrl+Z shortcut）、`mentions::register`（`#` provider）
5. `persistHistory` 恢复（读缓存 → 回填 History → 删文件）
6. `slots::register`（失败不阻断）

### 数据流（以摘要为例）

```text
用户回车 → 宿主 BeforeAgentStart 事件
  → dispatch.rs: history.push_user(prompt)（user 始终入库，与开关无关）
  → brief::on_before_agent_start：
      history.block(rounds) 取旧历史 → 后台线程
        → http::summarize（models.json 凭据 → POST chat/completions）
        → logger::write_pair（成对审计日志，开关+keepPairs）
        → panel::show（editor.above 面板，常驻至下一条摘要）
        → persist_save（滚动写 history.jsonl）
用户回合结束 → AfterProviderResponse/MessageEnd → history.push_assistant（配对去重）
```

### 配置读取

`settings.rs::load()`：全局 `~/.rpi/agent/settings.json` 的 `jianjieRpiState` 命名空间 → 项目 `.rpi/settings.json` 同名 section 逐字段覆盖 → 缺字段回落代码默认。支持 `//` 行注释（跳过字符串内斜杠）。新增配置项的范式：`Settings` 加字段 + `Default` 填默认 + `from_json` 解析（带 clamp 校验）+ `empty_object_is_all_defaults` 断言补一行。

## 开发与调试

```bash
cargo check              # 快速编译检查
cargo test --release     # 全量测试（单元 + tests/behavior.rs 集成）
cargo build --release    # 发布构建
cargo build              # debug 构建（dev-local 使用）
rpi dev-local            # 在隔离 TUI 中调试当前扩展；源码变更后 /reload 生效
```

- `rpi dev-local` 将构建产物 stage 到 `.rpi/extensions/.dev/<pid-uuid>/N/` 并只加载该扩展；`/reload` 会重新 cargo build 并换入新 DLL（构建失败保留旧版）。
- **并发构建竞争**：多个 rpi 进程同时 reload 同一 target 目录时，Windows 链接器可能报 LNK1104（无法打开文件）。等待其他构建结束后再 /reload 即可；首次引入新依赖链时尤其常见。
- **审计日志**：`~/.rpi/agent/logs/jianjie-rpi-state-{brief,enhance}.jsonl`——每次模型调用的完整 prompt（含 history/currentPrompt/requestBody）与结果成对记录，按 `log.keepPairs` 截断。调试提示词问题时先看这里。
- **历史缓存**：`~/.rpi/agent/cache/jianjie-rpi-state/history.jsonl`——persistHistory 的跨实例快照；调试历史轮数问题时对照日志中的 `historyRoundsRequested/Included`。

## 代码规范

### 注释

- 模块头 `//!`：职责一句话 + 关键设计约束/实测结论（如"宿主只路由已声明按键"）。**实测得出的宿主行为必须写明"实测"**，与源码推断区分。
- 公共项 `///`：写业务意图与约束，不复述语法；配置字段注释含默认值；非平凡逻辑在代码块内注释"为什么"。
- 遗留/降级路径注明触发条件（如"老宿主无此槽位时跳过"）。

### 命名

- 模块/文件：功能名词小写（`brief`、`mentions`、`persist`）；子模块按职责命名（`http`/`response`/`panel`/`sources`/`fuzzy`）。
- 类型：`PascalCase`；函数/变量：`snake_case`；常量：`SCREAMING_SNAKE`。
- 配置字段：JSON 侧 camelCase（`maxTokens`/`clearMs`/`keepPairs`），Rust 侧 snake_case 并带区块前缀（`brief_max_tokens`、`enhance_log_keep_pairs`）——前缀使 `settings.settings.<field>` 的使用点可自解释。
- 面板/请求 ID：`<功能>-<用途>`（`jianjie-brief-summary`、`slots-demo-editor.above`）。

### 错误处理

- 外部调用（HTTP、文件、宿主 action）失败必须可观测：要么 `Result` 上抛，要么经 UI（`SetStatus`/`UiNotify`）报告具体原因；禁止静默吞错。
- HTTP 错误不读取/输出响应 body（防 gateway 回显凭据）；凭据与请求头绝不入日志。
- 所有 `extern "C"` 回调体内禁止 panic 外泄（SDK `guard_or`/`event_handler!` 已兜底）。

### 测试

- 纯函数（格式化、解析、匹配、截断、配置合并）必须有单测；新配置项补 `from_json` 解析断言与默认值断言。
- 事件分发测试遵循真实顺序：先 `push_user` 再 assistant（历史按 user/assistant 配对）。
- 集成测试放 `tests/behavior.rs`，命名对齐验收编号（`ac22_*`）。
- 已知偶发：并行 cargo 进程竞争文件锁可能导致单次测试失败，复跑确认即可。

## 新增功能的工作流

1. 在 `settings.rs` 定义配置（含默认与 clamp）。
2. 纯逻辑放独立文件/子模块并写单测。
3. 宿主交互经 `ActionApi`；按键功能必须同时 `register_shortcut`。
4. 在 `lib.rs::register_all` 按依赖顺序接入；注册失败是否阻断视功能关键性（核心功能 `?`，附加能力 `let _ =`）。
5. README 功能表与配置表、本文档目录结构同步更新。
