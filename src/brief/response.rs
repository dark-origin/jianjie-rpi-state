//! 摘要 API 响应解析层：按 models.json api style 分派 adapter。

use serde_json::Value;

/// 解析指定 API style 的非流式摘要响应。
pub fn parse(api_style: &str, body: &Value) -> Result<String, String> {
    match api_style {
        "openai-completions" => openai_completions(body),
        other => Err(format!("摘要响应解析器暂不支持 api style `{other}`")),
    }
}

/// OpenAI Chat Completions 响应 adapter。
fn openai_completions(body: &Value) -> Result<String, String> {
    let choice = body
        .get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .ok_or_else(|| "摘要响应缺少 choices[0]".to_string())?;
    let message = choice
        .get("message")
        .ok_or_else(|| "摘要响应缺少 choices[0].message".to_string())?;
    if let Some(content) = message.get("content").and_then(Value::as_str) {
        let content = content.trim();
        if !content.is_empty() {
            return Ok(content.to_owned());
        }
    }
    if choice.get("finish_reason").and_then(Value::as_str) == Some("length") {
        let used = body
            .get("usage")
            .and_then(|usage| usage.get("completion_tokens"))
            .and_then(Value::as_u64);
        return Err(match used {
            Some(tokens) => format!(
                "模型输出达到 token 上限（已用 {tokens}）；可在 RPI settings.json 的 jianjieRpiState.brief.maxTokens 调高预算"
            ),
            None => "模型输出达到 token 上限；可在 RPI settings.json 的 jianjieRpiState.brief.maxTokens 调高预算".into(),
        });
    }
    if message
        .get("reasoning_content")
        .and_then(Value::as_str)
        .is_some_and(|reasoning| !reasoning.trim().is_empty())
    {
        return Err("模型只返回 reasoning_content，没有最终摘要正文".into());
    }
    Err("摘要响应中的 choices[0].message.content 为空或类型不受支持".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_openai_completions_content() {
        let body = serde_json::json!({
            "choices": [{"finish_reason":"stop","message":{"content":" 摘要文本 "}}]
        });
        assert_eq!(parse("openai-completions", &body).unwrap(), "摘要文本");
    }

    #[test]
    fn explains_length_finish_without_exposing_reasoning() {
        let body = serde_json::json!({
            "choices": [{"finish_reason":"length","message":{"content":null,"reasoning_content":"secret reasoning"}}]
        });
        let error = parse("openai-completions", &body).unwrap_err();
        assert!(error.contains("token 上限"));
        assert!(error.contains("brief.maxTokens"));
        assert!(!error.contains("secret reasoning"));
    }

    #[test]
    fn unsupported_api_style_is_explicit() {
        let error = parse("unknown-style", &serde_json::json!({})).unwrap_err();
        assert!(error.contains("unknown-style"));
    }
}
