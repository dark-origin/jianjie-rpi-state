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

在输入框输入 `#` 可检索当前 RPI 可发现的 Skill 和当前会话活动工具（包括已启用的 MCP 工具）。候选以 `#skill:<name>` 或 `#tool:<name>` 插入草稿；该功能提供发现与引用提示，不会直接执行 MCP 工具，实际工具调用仍由模型和 RPI 正常调度。

### 提示词增强（enhance，默认开启）

输入框有草稿时按 **F2**：结合最近 4 轮历史把草稿增强为四段结构化提示词（任务目标/输出要求/任务约束/注意事项）并写回输入框；**再按 F2 恢复原文**。空草稿有提示，带修饰键的组合不抢占。

> 快捷键用 F2 而非 Ctrl+E 的原因：宿主按键路由限制——输入框有草稿时仅功能键会分发给扩展（见规格第 5 节）。

## 配置

扩展配置文件：`~/.rpi/agent/jianjie-rpi-state.json`（缺省字段使用内置默认值）。

```json
{
  "status": { "enabled": true, "segments": "git,context,tokenrate,time" },
  "brief": {
    "enabled": true,
    "provider": "magpie",
    "model": "group/free",
    "rounds": 3,
    "timeoutSecs": 30,
    "clearMs": 60000
  },
  "enhance": { "enabled": true, "rounds": 4, "key": "f2" },
  "llm": { "timeoutSecs": 120 }
}
```

摘要 endpoint/API key/API style 从 `~/.rpi/agent/models.json` 中对应 provider 配置读取，不复制到扩展配置，也不会写入日志。请求构造与响应解析按 `api` style 分层适配；当前支持 `openai-completions`，后续可为其他接口增加独立 adapter。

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
