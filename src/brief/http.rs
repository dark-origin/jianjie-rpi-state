//! OpenAI-compatible摘要 HTTP 客户端；凭据仅从 RPI models.json 读取并保留在内存。

use std::path::PathBuf;
use std::time::Duration;

use serde_json::Value;

/// 加载指定 provider/model 的 endpoint 与 API key（绝不打印敏感值）。
fn load_model_config(provider_id: &str, model_id: &str) -> Result<(String, String), String> {
    let path = models_path()?;
    let text = std::fs::read_to_string(&path)
        .map_err(|error| format!("无法读取 RPI models.json（{}）：{error}", path.display()))?;
    let config: Value = serde_json::from_str(&strip_line_comments(&text))
        .map_err(|error| format!("RPI models.json 格式错误：{error}"))?;
    let provider = config
        .get("providers")
        .and_then(|providers| providers.get(provider_id))
        .ok_or_else(|| format!("models.json 中找不到 provider `{provider_id}`"))?;
    let base_url = provider
        .get("baseUrl")
        .and_then(Value::as_str)
        .filter(|url| !url.is_empty())
        .ok_or_else(|| format!("provider `{provider_id}` 未配置 baseUrl"))?;
    let api_key = provider
        .get("apiKey")
        .and_then(Value::as_str)
        .filter(|key| !key.trim().is_empty())
        .ok_or_else(|| format!("provider `{provider_id}` 未配置 apiKey"))?;
    let models = provider
        .get("models")
        .and_then(Value::as_array)
        .ok_or_else(|| format!("provider `{provider_id}` 的 models 不是数组"))?;
    if !models
        .iter()
        .any(|model| model.get("id").and_then(Value::as_str) == Some(model_id))
    {
        return Err(format!("provider `{provider_id}` 未配置模型 `{model_id}`"));
    }
    Ok((
        base_url.trim_end_matches('/').to_owned(),
        api_key.to_owned(),
    ))
}

/// 向 OpenAI-compatible Chat Completions API 请求摘要。
pub fn summarize(
    provider: &str,
    model: &str,
    timeout_secs: u64,
    prompt: &str,
) -> Result<String, String> {
    let (base_url, api_key) = load_model_config(provider, model)?;
    let endpoint = format!("{base_url}/chat/completions");
    let client = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(timeout_secs.clamp(5, 180)))
        .build()
        .map_err(|error| format!("创建摘要 HTTP client 失败：{error}"))?;
    let response = client
        .post(endpoint)
        .bearer_auth(api_key)
        .json(&serde_json::json!({
            "model": model,
            "messages": [{"role": "user", "content": prompt}],
            "stream": false,
            "temperature": 0.2,
            "max_tokens": 220
        }))
        .send()
        .map_err(|error| format!("摘要 HTTP 请求失败：{error}"))?;
    let status = response.status();
    if !status.is_success() {
        // 不读/输出响应 body，避免 gateway 在错误响应中回显请求内容或凭证。
        return Err(format!("摘要服务返回 HTTP {status}"));
    }
    let body: Value = response
        .json()
        .map_err(|error| format!("摘要响应 JSON 无效：{error}"))?;
    body.get("choices")
        .and_then(Value::as_array)
        .and_then(|choices| choices.first())
        .and_then(|choice| choice.get("message"))
        .and_then(|message| message.get("content"))
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "摘要响应缺少 choices[0].message.content".into())
}

/// 按 RPI agent dir 规则确定 models.json 路径。
fn models_path() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("RPI_CODING_AGENT_DIR") {
        let path = PathBuf::from(path);
        if !path.is_absolute() {
            return Err("RPI_CODING_AGENT_DIR 必须是绝对路径".into());
        }
        return Ok(path.join("models.json"));
    }
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .ok_or("无法确定 RPI agent home 目录")?;
    Ok(PathBuf::from(home)
        .join(".rpi")
        .join("agent")
        .join("models.json"))
}

/// 支持 RPI models.json 的 `//` 行注释，并跳过 JSON 字符串中的斜杠。
fn strip_line_comments(text: &str) -> String {
    text.lines()
        .map(|line| {
            let mut in_string = false;
            let mut escaped = false;
            let chars: Vec<char> = line.chars().collect();
            let mut index = 0;
            while index < chars.len() {
                let ch = chars[index];
                if escaped {
                    escaped = false;
                } else if ch == '\\' && in_string {
                    escaped = true;
                } else if ch == '"' {
                    in_string = !in_string;
                } else if ch == '/' && !in_string && chars.get(index + 1) == Some(&'/') {
                    return chars[..index].iter().collect::<String>();
                }
                index += 1;
            }
            line.to_owned()
        })
        .collect::<Vec<_>>()
        .join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strips_comments_without_touching_url_strings() {
        let input = "{\n// comment\n\"url\":\"http://localhost/v1\"\n}";
        let parsed: Value = serde_json::from_str(&strip_line_comments(input)).unwrap();
        assert_eq!(parsed["url"], "http://localhost/v1");
    }

    #[test]
    fn endpoint_appends_chat_completions() {
        let base = "http://127.0.0.1:3425/v1";
        assert_eq!(
            format!("{}/chat/completions", base.trim_end_matches('/')),
            "http://127.0.0.1:3425/v1/chat/completions"
        );
    }
}
