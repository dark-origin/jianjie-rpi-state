# jianjie-rpi-state

rpi 原生扩展：omp 风格会话状态栏 + 任务摘要 + 提示词增强 + `#` Skill/MCP 补全。基于 `rpi-plugin-sdk 0.36`（ABI v4），纯 Rust cdylib。

## 功能一览

| 功能 | 触发方式 | 说明 |
|---|---|---|
| 会话状态栏 | 自动 | SetStatus 单行，随事件与 1s 定时刷新 |
| 任务摘要（brief） | 每次提交消息自动 | 后台调用模型生成 ≤150 字需求摘要，常驻面板 |
| 提示词增强（enhance） | 输入框有草稿时按 F2 | 模型增强草稿，弹窗选择使用/弃用/自定义编辑 |
| `#` Skill/MCP 补全 | 输入框输入 `#` | 模糊检索 skills 与已启用 MCP 工具 |
| `/slots` | 斜杠命令 | 槽位 demo：预览各 UI 槽位与对齐效果 |

## 功能详解与使用

### 会话状态栏

提交消息或会话事件变化后，在底部 footer 统计行末尾追加一段扩展状态（dim 样式），包含：git 仓库名/分支、上下文占用条、cache 命中率、输出速度、首字/请求延迟、回合/请求/工具计数、单次 token、TPM、总 token、成本、会话时长、本地时钟。

- 段顺序可配置（`status.segments`，逗号分隔，支持别名）；空数据的段自动隐藏。
- 无 git 仓库时 git 段隐藏；未知模型窗口时上下文段隐藏。
- 内容不变不重绘；刷新经 1s 定时线程 + 事件触发双通道。

### 任务摘要（brief）

1. 输入需求并回车——消息正常提交，同时后台调用配置的模型生成需求摘要。
2. 摘要显示在输入框上方独立面板（`editor.above`），前缀 `✎`；请求期间显示 `⌛ 正在获取摘要…`。
3. 摘要**常驻显示**，直到下一条消息触发新摘要替换。
4. 失败时面板显示 `✗ 摘要获取失败`，并通过 TUI 通知给出原因；主消息不受影响。

上下文为最近 `brief.rounds`（默认 3）组 user/assistant 对话；`persistHistory` 开启时对话会写入缓存文件，reload/重启后自动恢复。

### 提示词增强（enhance）

1. 在输入框写好草稿。
2. 按 **F2**：后台结合最近 `enhance.rounds`（默认 5）轮历史调用模型增强，状态栏显示 `✎ enhancing…`。
3. 完成后弹出选择框（问题区含增强后的完整文本）：
   - **使用增强后的文本**：替换输入框内容；
   - **弃用增强后的文本**：保留原草稿；
   - **自定义编辑**：弹出输入框（预填增强文本），修改后 Enter 写回，Esc 放弃。
4. 替换后按 **Ctrl+Z**（仅 Windows；Unix 上宿主占用该键）回滚到增强前原文。

失败时状态栏显示具体原因，草稿保持不变。触发键可用 `enhance.key` 修改（默认 f2）。

### `#` Skill / MCP 补全

输入 `#` 触发候选：`#skill:<name>`（RPI 项目/全局 skills 与 `skillDirs` 配置目录）与 `#mcp:<name>`（当前会话已启用的 MCP 工具，仅 `mcp__` 前缀项）。

- **模糊检索**：输入字符按乱序匹配候选名（`cr` 可命中 `code-review`），排序为前缀 > 子串 > 乱序，同级短名优先，最多 80 条。
- 候选插入引用 token；不直接执行 MCP 工具，实际调用由模型与 RPI 调度。
- 键盘交互（↑↓ 选择）为宿主路径补全专属能力，扩展候选暂不支持；用更多字符过滤 + **Tab** 接受当前候选。

### `/slots` 槽位 demo

输入 `/slots` 打开选择器，预览 `editor.above` / `editor.below` / `footer.after` 各槽位与对齐效果，用于 UI 排布调试。

## 配置

所有配置统一在 RPI `settings.json` 的 `jianjieRpiState` 命名空间：全局 `~/.rpi/agent/settings.json`，项目 `.rpi/settings.json` 可覆盖全局同名项。完整默认值：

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
      "clearMs": 60000,
      "persistHistory": true,
      "log": { "enabled": true, "keepPairs": 5 },
      "prompt": "<Role>需求摘要助手</Role>……<Input><Histories>{{history}}</Histories><Prompt>{{prompt}}</Prompt></Input>"
    },
    "enhance": {
      "enabled": true,
      "provider": "magpie",
      "model": "group/free",
      "maxTokens": 8192,
      "rounds": 5,
      "key": "f2",
      "log": { "enabled": true, "keepPairs": 5 },
      "prompt": "<Role>提示词优化助手</Role>……<Histories>{{history}}</Histories>……<Draft>{{draft}}</Draft>……"
    },
    "llm": { "timeoutSecs": 120 }
  }
}
```

| 区块 | 字段 | 说明 |
|---|---|---|
| `status` | `enabled` / `segments` | 状态栏开关与段顺序 |
| `brief` | `enabled` | 摘要开关 |
| | `provider` / `model` | 摘要模型（在 `models.json` 中定义） |
| | `rounds` | 摘要结合的历史轮数（默认 3） |
| | `timeoutSecs` | HTTP 超时（默认 30，5–180） |
| | `maxTokens` | 输出 token 预算（默认 8192，256–32768） |
| | `maxChars` | 摘要显示字符上限（默认 150，1–2000） |
| | `persistHistory` | 对话缓存落盘，reload/重启后恢复（默认 true） |
| | `log.enabled` / `log.keepPairs` | 审计日志开关与保留对数（默认 true / 5） |
| | `prompt` | 摘要提示词模板（XML，占位符 `{{history}}`/`{{prompt}}`） |
| `enhance` | `enabled` / `rounds` / `key` | 增强开关、历史轮数（默认 5）、触发键（默认 f2） |
| | `provider` / `model` / `maxTokens` | 增强模型与输出预算（默认同 brief） |
| | `prompt` | 增强提示词模板（XML，占位符 `{{history}}`/`{{draft}}`） |
| | `log.enabled` / `log.keepPairs` | 增强审计日志（默认 true / 5） |
| `llm` | `timeoutSecs` | 模型调用超时（默认 120） |

### 模型凭据

provider 的 `baseUrl`/`apiKey`/`api`（API style）从 `~/.rpi/agent/models.json` 读取，不复制到扩展配置、不写日志。请求构造与响应解析按 `api` style 分层适配，当前支持 `openai-completions`。

### 审计日志

- 摘要：`~/.rpi/agent/logs/jianjie-rpi-state-brief.jsonl`
- 增强：`~/.rpi/agent/logs/jianjie-rpi-state-enhance.jsonl`

每次调用写一对 JSONL 记录（request + response，同一 `requestId` 配对），包含 history、currentPrompt、完整 prompt、requestBody、历史轮数（配置/实际）、超时与 token 预算。日志含用户输入原文，请按敏感数据保管；不记录 API key、请求头或原始 HTTP 响应。

### 历史缓存

`persistHistory` 开启时写入 `~/.rpi/agent/cache/jianjie-rpi-state/history.jsonl`：每轮摘要后滚动保存最近 `rounds` 组对话；reload/进程重启后新实例自动读取恢复并删除文件。含用户对话原文，按敏感数据保管。

## 安装

```bash
rpi install --path .                                  # 源码安装（本地构建）
rpi install jianjie-rpi-state --github dark-origin/jianjie-rpi-state   # GitHub Release
```

安装后重启会话（或 `/reload`）生效。

## 构建与测试

```bash
cargo test            # 单元测试 + 集成测试
cargo clippy
cargo build --release
rpi dev-local         # 隔离调试当前扩展（TUI 交互验证）
```

## 已知限制

- 上下文百分比为估算（内置模型表，未知模型隐藏该段）；
- `tok/s`/TTFT 为最近一次请求测量值，非滑动平均；
- headless 模式事件 payload 精简，性能字段自动隐藏；
- `#`/`@` 扩展候选暂不支持 ↑↓ 键盘导航（宿主仅对路径补全开放）；
- 增强的模型调用要求 host 安装 interactive mailbox（headless 下 `UiDialog` 不可用时直接替换草稿，不弹选择框）；
- `Ctrl+Z` 回滚仅 Windows（Unix 上宿主占用该键做挂起）。

详见 `doc/requirements.md`（需求规格说明书）与 `AGENTS.md`（开发指南：架构、目录结构、调试方案）。

## License

MIT
