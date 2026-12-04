# jianjie-rpi-state 需求规格说明书

| 项目 | 内容 |
|---|---|
| 产品名称 | jianjie-rpi-state（rpi 原生扩展，Rust cdylib） |
| 版本基线 | rpi-plugin-sdk 0.31.0 / 宿主 ABI v4 |
| 文档状态 | 已评审（基于源码实测） |
| 关联项目 | 参考 OMP 扩展 `~/.omp/agent/extensions/prompt-assist` |

## 1. 背景与目标

rpi 的 TUI footer 原生提供两行状态（cwd/分支行与 token/成本行），但信息布局固定、不可定制；同时用户提交消息后缺少轻量的"需求摘要"回顾，撰写提示词时缺少 AI 增强辅助。

本项目实现一个 rpi 原生扩展，提供三大能力：

1. **状态栏（status）**：在 footer 插件行渲染 omp 风格的单行会话状态。
2. **任务摘要（brief）**：用户提交消息时自动调用模型生成 ≤150 字需求摘要并显示。
3. **提示词增强（enhance）**：按快捷键对输入框草稿结合历史上下文进行 AI 改写。

## 2. 术语

| 术语 | 定义 |
|---|---|
| Runtime Action | 宿主提供的 JSON-RPC 风格能力调用，通过 `call_action!` 按 ID 分发 |
| SetStatus (18) | 向 TUI footer 插件行写入状态文本的 action |
| SetEditorText (19) | 写入输入框草稿（replace/append）的 action |
| GetEditorText (32) | 读取当前输入框草稿的 action |
| GetExecutionContext (23) | 读取模型、thinking level、cwd、sessionId 等元数据 |
| IndependentRun (33) | 独立子运行：`start`/`poll`/`cancel`/`dispose`，继承父会话 provider 绑定 |
| footer 插件行 | 内置两行 footer 之下、按扩展名排序渲染的追加状态行区域 |

## 3. 功能需求

### FR-1 状态栏（status）

**FR-1.1 数据采集**

| ID | 需求 | 数据源 | 精度 |
|---|---|---|---|
| FR-1.1.1 | 显示当前模型 id | `GetExecutionContext` → `model.id`；`ModelSelect` 事件增量更新 | 精确 |
| FR-1.1.2 | 显示 thinking level | `GetExecutionContext` → `thinkingLevel` | 精确 |
| FR-1.1.3 | 显示 cwd（home 截断为 `~`） | `GetExecutionContext` → `cwd` | 精确 |
| FR-1.1.4 | 显示 git 分支与变更计数 `⑂ <branch> *N ?M` | 扩展自起子进程 `git status --porcelain -b`，节流 ≥1s | 精确 |
| FR-1.1.5 | 累计 token：⤵ input（含 cache_write）、⤴ output、💾 cache_read | `MessageEnd` 事件 payload 内 `usage`（input/output/cache_read/cache_write/total_tokens），扩展侧会话级累计 | 精确 |
| FR-1.1.6 | 累计成本 `$<total>` | 同上 `usage.cost.total` 累加 | 精确 |
| FR-1.1.7 | 上下文占用百分比条 `──N%──┃` | 最近一次 usage（input+cache_read+cache_write）÷ 模型 context window；窗口大小由内置模型表维护，未知模型降级隐藏 | 估算 |
| FR-1.1.8 | 会话时长 `⏱ <h>h<mm>m` 与本地时钟 | `AgentStart` 起本地计时 + 系统时间 | 精确 |
| FR-1.1.9 | 生成速率 `⚡ N tok/s` | 基于 `MessageUpdate` delta 的时间与字节数滑动窗口近似 | 近似，默认关闭 |

**FR-1.2 渲染**

- FR-1.2.1 通过 `UiComponent`（action 22）注册面板组件，slot 固定 `footer.after`（dock 栈被动行，输入框下方）。**不可用 `overlay` 槽位**：宿主在存在任何可见 overlay 时禁用全部鼠标选择/复制（`tui_alt_screen::handle_selection_mouse_event` 的 `has_overlay()` 早退），实测导致 TUI 内容无法选中。`footer.after` 为被动栈行，选择不受影响，两种 TUI mode 均渲染。组件 id 固定 `status-line`，border 关闭，`maxHeight: 1`。位置为输入框下方（与内置 footer 相邻）。
- FR-1.2.2 格式（字段可经配置裁剪）：
  `π ▶ <model> ▶ <thinking> ▶ <cwd> ▶ ⑂ <branch> *N ?M ▶ ──N%──┃ ▶ 💾 <cacheRead> ▶ ⤵ <in> ▶ ⤴ <out> ▶ $<cost> ▶ ⏱ <elapsed> ▶ <HH:MM>`
- FR-1.2.3 段间分隔符 `▶`；字段缺数据时整段隐藏，不留空段。
- FR-1.2.4 状态栏渲染在输入框上方（输入框与对话区之间），宽度超出屏宽时截断；窄屏（`minScreenWidth` 以下）自动隐藏。
- FR-1.2.5 内容未变化不触发重绘（宿主 revision 机制已保证）。

**验收标准**

- AC-1.1 会话空闲与运行中状态栏持续可见，字段与实际会话数据一致。
- AC-1.2 模型切换后 1 个渲染周期内更新模型名。
- AC-1.3 git 计数在文件增删后下次刷新反映；无 git 仓库时隐藏该段。
- AC-1.4 headless / RPC 模式写入不报错、不影响运行。

### FR-2 任务摘要（brief）

**FR-2.1 触发**

- FR-2.1.1 订阅 `BeforeAgentStart`（事件 15），payload `{"prompt": "...", "imageCount": N}` 即用户提交内容。
- FR-2.1.2 prompt 为空或纯空白时不触发。
- FR-2.1.3 同一运行已存在进行中的 brief 时去重，不并发启动第二个。

**FR-2.2 生成**

- FR-2.2.1 在专用后台线程通过 OpenAI-compatible Chat Completions HTTP 调用配置的摘要模型；默认 provider/model 为 `magpie/group/free`，读取 RPI `models.json` 中对应 baseUrl/apiKey；默认超时 30s。
- FR-2.2.2 历史来自扩展缓存的最近 N 组 user/assistant 对话（默认 3 组，可配置）；单条消息截断 1500 字符，历史总块截断 8000 字符（保头 60% / 尾 40%，中间标注省略量）。API key 仅存于内存，不写日志或扩展配置。
- FR-2.2.3 提示词模板（brief.prompt 语义）：需求澄清助手，输出一段用户视角陈述句 ≤150 字，覆盖"做什么、做到什么范围、必须遵守什么"；缺失信息写【待补充】；不解答、不给方案、不寒暄。
- FR-2.2.4 provider 配置缺失、HTTP 失败、超时或响应无效时通过 `UiNotify` 显示错误；不阻断主消息提交。

**FR-2.3 展示与清理**

- FR-2.3.1 摘要注册独立 `UiComponent` 文本面板 `jianjie-brief-summary`，slot 为 `editor.above`，与 SetStatus 状态栏互不覆盖；面板文本以前缀 `✎ ` 显示，超长按 150 字截断。
- FR-2.3.2 默认显示 60s 后自动隐藏；新消息到达时先隐藏旧摘要，新请求完成后仅展示最新请求结果。
- FR-2.3.3 生成失败时通过 TUI notification 显示原因，不暴露 API key、请求头或 prompt。

**验收标准**

- AC-2.1 发送任意非空消息后，后台向配置模型请求摘要，输入框上方独立面板出现 ✎ 摘要，SetStatus 状态栏保持不变。
- AC-2.2 摘要 ≤150 字、不含列表/标题/寒暄；历史上下文包含最近 N 组 user/assistant 对话。
- AC-2.3 默认 60s 后面板隐藏；连续提交时只展示最新摘要。
- AC-2.4 provider/API 配置错误、HTTP 错误和超时均显示 UI 通知，不影响主会话运行；API key 不出现在日志。

### FR-3 提示词增强（enhance）

**FR-3.1 触发**

- FR-3.1.1 注册快捷键 + 订阅 `Input` 事件；payload 含 `{"key":..., "ctrl":..., "kind":"press"}`。
- FR-3.1.2 **默认快捷键为 F2**（宿主限制：输入框有草稿时仅功能键会分发给扩展，Ctrl+E 不可用）。可配置改用 `/enhance` 斜杠命令（`register_command`）作为补充入口。
- FR-3.1.3 处理器返回 `CLAIMED` 接管按键；功能未启用时返回 `CONTINUE` 不影响输入。

**FR-3.2 增强**

- FR-3.2.1 `GetEditorText` 读取草稿；草稿为空时提示（`SetStatus` 闪现 "editor is empty"）并返回。
- FR-3.2.2 结合最近 N 轮历史（默认 4 轮，截断规则同 FR-2.2.2）+ 当前草稿，经 `IndependentRun` 调用模型。
- FR-3.2.3 提示词模板（enhance.prompt 语义）：输出固定四段 Markdown——`## 任务目标`、`## 输出要求`、`## 任务约束`、`## 注意事项`；只输出正文，缺失写【待补充】；不解答、不执行。
- FR-3.2.4 增强期间在 FR-1 状态栏追加 `✎ enhancing…` 段，完成后恢复。

**FR-3.3 写回**

- FR-3.3.1 经 `SetEditorText`（`{"text": <结果>, "mode": "replace"}`）替换整个草稿；不自动发送（`autoSendMs` 不设）。
- FR-3.3.2 写回前记录原草稿到内部撤销缓存；再次按 F2 且存在撤销缓存时恢复原文（二次按下=撤销）。
- FR-3.3.3 生成失败保持草稿原样，状态栏提示 `enhance failed`（60s 自动清除）。

**验收标准**

- AC-3.1 输入框有草稿时按 F2，草稿被替换为四段结构化提示词；意图与原文一致。
- AC-3.2 再按一次 F2 恢复原草稿。
- AC-3.3 空草稿按 F2 有提示、无误触发模型调用。
- AC-3.4 快捷键不影响正常打字、粘贴与提交。

## 4. 非功能需求

| ID | 需求 |
|---|---|
| NFR-1 | 纯 `rpi-plugin-sdk` 单依赖，不链接 rpi-cli / rpi-extensions / harness 内部模块 |
| NFR-2 | 所有注册槽位能力检测（`Option` 判空），缺失时优雅降级并返回清晰错误，不 panic |
| NFR-3 | 模型调用在后台线程执行，事件回调不阻塞；`SetStatus`/`SetEditorText` 从工作线程调用同步 action，不占用单线程 Tokio executor 自锁 |
| NFR-4 | git 子进程调用节流 ≥1s，单次超时 500ms 后放弃本轮刷新 |
| NFR-5 | 历史缓存仅保留文本内容，不含工具调用与凭据；日志不写入机密 |
| NFR-6 | 支持 `/reload`：状态在注册上下文内初始化，不依赖全局单例保存会话数据；生命周期钩子（`register_plugin_lifecycle` 可用时）正确回收后台任务 |
| NFR-7 | 跨平台：Windows/macOS/Linux；`git` 不可用时隐藏分支段 |
| NFR-8 | 配置支持：启用开关（status/brief/enhance 各自独立）、brief rounds、enhance rounds、超时、字段裁剪；默认值内置，无配置文件也能运行 |

## 5. 边界与已知限制

1. 状态栏与摘要面板依赖 `UiComponent`（action 22）与对应槽位；宿主不支持该 action 时两者降级为 `SetStatus` footer 文本行（位置退化为内置 footer 之下），并提示升级。
2. 状态栏改用 `overlay` 槽位后不区分 TUI mode；overlay 依赖宿主的 `Panels::sync_viewport`（实测注册即生效，rc=0）。
3. 上下文百分比依赖内置模型 context window 表，未知模型隐藏该段；数值为估算。
4. tok/s 为近似值，默认关闭。
5. Ctrl+E 在草稿非空时不可达（宿主按键路由限制），故默认 F2。
6. 面板为被动渲染（`non_capturing` overlay 或 dock 行），不拦截键盘输入。

## 6. 里程碑

| 阶段 | 内容 | 验收 |
|---|---|---|
| M1 | 骨架：ABI 入口、声明、事件注册、UiComponent 面板写通（含降级路径） | AC-1.1 |
| M2 | 状态栏数据齐全（usage 累计、git、ctx 条） | AC-1.1–1.4 |
| M3 | brief：BeforeAgentStart → IndependentRun → 摘要展示/清除 | AC-2.1–2.4 |
| M4 | enhance：F2 快捷键、历史缓存、写回与撤销 | AC-3.1–3.4 |
| M5 | 配置面、降级路径、跨平台验证、打包（rpi-package-packaging 规范） | 全量 AC |

## 7. 开放问题

| # | 问题 | 决策所需动作 |
|---|---|---|
| Q1 | `IndependentRun.start` 从事件回调后台线程调用是否被宿主接受 | M3 用 `rpi dev-local` 实测；被拒则改注册后台工具承载模型调用 |
| Q2 | `sidebar`/`footer.after` 面板是否透传 ANSI 颜色（`Panel::render` 有 `strip_ansi` 路径，需实测确认适用范围） | M1 实测，不透传则保持纯文本 |
| Q5 | ~~面板排序~~ 已收口：Windows/Linux 默认 Fullscreen mode 下 `sidebar.left` 渲染为左侧栏（位置错误），改用 `overlay + bottom-center`（悬浮 dock 顶 = 输入框上方）；`footer.after` 无 mode 差异 | 已解决 |
| Q3 | F2 与现有键位/用户习惯冲突时的可配置键位 | M5 提供 register key 名配置（仅功能键集合） |
| Q4 | 模型 context window 表的维护范围与更新方式 | M2 先内置常用模型表，预留配置覆盖项 |
