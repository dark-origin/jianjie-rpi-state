# jianjie-rpi-state

rpi 原生扩展：omp 风格会话状态栏 + 任务摘要 + 提示词增强。基于 `rpi-plugin-sdk 0.31`（ABI v4），纯 Rust cdylib，无 unsafe 手写代码路径。

## 功能

### 状态栏（默认开启）

悬浮在输入框上方的单行会话状态（`UiComponent` 面板，`overlay + bottom-center`）：

```text
π ▶ ~\proj ▶ ⑂ main *1 ?5 ▶ ──18%──┃ ▶ ⚡54t/s ◴1.2s ◷2.4s ↻1 ◇3 ⌘2 ◆214K 319K /m Σ10K ▶ ⏱1h11m ▶ 18:30
```

| 字段 | 图标 | 说明 |
|---|---|---|
| 模型/思考级别 | — | 去重模式默认隐藏（内置 footer 已有） |
| cwd | — | home 前缀缩为 `~` |
| git 分支/变更 | ⑂ | `*N` 已跟踪变更、`?M` 未跟踪；非 git 目录隐藏 |
| 上下文占用 | `──N%──┃` | 最近请求 input+cache ÷ 模型窗口（内置常用模型表） |
| 输出速度 | ⚡ | 最近请求 output ÷ 端到端延迟 |
| 首字延迟 | ◴ | 请求发出 → 首个非空 delta |
| 请求延迟 | ◷ | 请求发出 → MessageEnd |
| 回合/请求/工具数 | ↻ ◇ ⌘ | 会话累计 |
| 单次 token | ◆ | 最近请求 totalTokens |
| TPM | `/m` | 最近 60 秒滑动窗口 |
| 总 token | Σ | input（含 cache_write）+ output 累计 |
| 成本 | $ | 去重模式默认隐藏（内置 footer 已有） |
| 时长/时钟 | ⏱ | 会话时长 + 本地时间 |

数据源对齐官方 `rpi-run-stats`：usage 取自 `AfterProviderResponse`/`MessageEnd` payload；1 秒定时刷新，内容不变不重绘。

### 任务摘要（brief，默认开启）

每次提交消息后在后台通过 OpenAI-compatible HTTP API 生成 ≤150 字需求摘要，显示在输入框上方独立面板（`editor.above`），默认 60 秒后隐藏。默认读取 `~/.rpi/agent/models.json` 的 `magpie/group/free` endpoint 和 API key；配置可在扩展 JSON 中覆盖 provider/model。摘要使用最近 3 组 user/assistant 对话作为上下文。

### `#` Skill / 工具补全

在输入框输入 `#` 可模糊检索当前 RPI 可发现的 Skill 和已启用的 MCP 工具：输入字符按乱序匹配候选（不要求连续，如 `cr` 可命中 `code-review`），按前缀 > 子串 > 乱序排序，最多返回 80 条候选。Skill 候选为 `#skill:<name>`；MCP 候选为 `#mcp:<name>`（仅含 `mcp__` 前缀的 MCP 工具，不含内置工具）。候选以引用 token 插入草稿，不会直接执行 MCP 工具，实际工具调用仍由模型和 RPI 正常调度。

### 提示词增强（enhance，默认开启）

输入框有草稿时按 **F2**：后台结合最近 5 轮历史（`enhance.rounds` 可配）调用模型增强草稿，完成后弹出选择框：

- **使用增强后的文本**：替换输入框内容；
- **弃用增强后的文本**：保留原草稿；
- **自定义编辑**：在输入对话框中调整增强结果后写回。

替换后可按 **Ctrl+Z**（仅 Windows；宿主在 Unix 上占用该键做挂起）回滚到增强前的原文。失败时状态栏显示具体原因，草稿保持不变。触发键可用 `enhance.key` 配置修改。

## 配置

所有扩展配置统一写在 RPI 的 `settings.json`，放入 `jianjieRpiState` 命名空间。全局文件为 `~/.rpi/agent/settings.json`；项目级 `.rpi/settings.json` 可覆盖全局同名项。以下为完整默认值：

```json
{
  "jianjieRpiState": {
    "status": {
      "enabled": true,
      "segments": "git,context,cachehit,tokenrate,ttft,latency,rounds,requests,tools,turntokens,tpm,totaltokens,cost,timespent,time"
    },
    "brief": {
      "enabled": true,
      "provider": "magpie",
      "model": "group/free",
      "rounds": 3,
      "timeoutSecs": 30,
      "maxTokens": 8192,
      "maxChars": 150,
      "persistHistory": true,
      "log": { "enabled": true, "keepPairs": 5 },
      "prompt": "<Role>需求摘要助手</Role>\n\n<Profile>\n- 职责：结合历史对话与最新输入，生成需求摘要。\n</Profile>\n\n<Goal>\n输出一段需求摘要。摘要反映用户结合上下文后的真实诉求。\n</Goal>\n\n<Constraints>\n- 以最新输入为核心，结合历史补全背景与指代。\n- 只描述需求，不解答，不给方案或步骤。\n- 纯文本，用户视角陈述句，不分点，不加标题。\n- 不超过150字。\n</Constraints>\n\n<Workflow>\n1. 提取最新输入的核心诉求。\n2. 结合历史补全背景与指代。\n3. 输出摘要。\n</Workflow>\n\n<Input>\n<Histories>\n{{history}}\n</Histories>\n<Prompt>\n{{prompt}}\n</Prompt>\n</Input>"
    },
    "enhance": {
      "enabled": true,
      "provider": "magpie",
      "model": "group/free",
      "maxTokens": 8192,
      "rounds": 5,
      "key": "f2",
      "log": { "enabled": true, "keepPairs": 5 }
    },
    "llm": { "timeoutSecs": 120 }
  }
}
```

摘要 endpoint/API key/API style 从 `~/.rpi/agent/models.json` 中对应 provider 配置读取，不复制到扩展设置，也不会写入日志。请求构造与响应解析按 `api` style 分层适配；当前支持 `openai-completions`，后续可为其他接口增加独立 adapter。

`persistHistory`（默认 true）：开启后每轮摘要会把最近对话轮次写入 `~/.rpi/agent/cache/jianjie-rpi-state/history.jsonl`；reload 或进程重启后新实例自动读取该文件恢复历史并删除文件。关闭则不落盘，reload 后摘要历史从零累积。缓存文件包含用户对话原文，请按敏感数据保管。

**审计日志**：摘要与增强各自的 `log.enabled`（默认 true）控制是否写入成对 JSONL 日志，`log.keepPairs`（默认 5）控制文件中保留的最近成对记录数（1 对 = request + response）。摘要日志：`~/.rpi/agent/logs/jianjie-rpi-state-brief.jsonl`；增强日志：`~/.rpi/agent/logs/jianjie-rpi-state-enhance.jsonl`。请求记录包含 history、currentPrompt、实际发送的 prompt/requestBody、配置与实际历史轮数、超时/token预算；日志包含用户输入与历史上下文，请按敏感对话数据保管。不记录 API key、请求头或原始 HTTP 响应。

`enhance.prompt`：F2 增强的提示词模板（XML），支持 `{{history}}`、`{{draft}}` 占位符；`enhance.rounds`（默认 5）控制增强结合的历史轮数。

**模型配置按功能独立**：摘要用 `brief.provider`/`brief.model`/`brief.maxTokens`，增强用 `enhance.provider`/`enhance.model`/`enhance.maxTokens`，两者可分别指向不同 provider/模型（默认均为 `magpie` / `group/free`）。超时由 `llm.timeoutSecs` 统一控制。

## 安装

```bash
rpi install --path .        # 源码安装（本地构建）
# 或发布后：
rpi install jianjie-rpi-state --github OWNER/REPO
```

安装后重启会话（或 `/reload`）生效。

## 构建与测试

```bash
cargo test          # 43 单测 + 7 集成测试
cargo clippy        # 0 警告
cargo build --release
rpi dev-local       # 隔离调试（TUI 交互验证 UI）
```

## 已知限制

- 上下文百分比为估算（内置模型表，未知模型隐藏该段）；
- `tok/s`/TTFT 为最近一次请求的测量值，非滑动平均；
- headless 模式事件 payload 精简，性能字段自动隐藏；
- 状态栏位置在 Windows 默认 Fullscreen TUI 下用 overlay 悬浮（`sidebar` 槽位在该模式下渲染为侧栏，位置错误）；
- brief 通过扩展后台 HTTP 请求配置的 OpenAI-compatible provider；失败时在 UI 中通知。

详见 `doc/requirements.md`（需求规格说明书，含数据源、边界与验收标准）。

## License

MIT
