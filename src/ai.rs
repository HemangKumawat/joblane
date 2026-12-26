// Single user-key adapter. Fixed provider URLs, no retries, no credential/provider fallback.
use crate::state::ApiResult;
use axum::http::StatusCode;
use serde::Deserialize;
use serde_json::{Value, json};
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Prompt {
    pub provider: String,
    pub prompt: String,
}
fn failure() -> (StatusCode, &'static str) {
    (
        StatusCode::BAD_GATEWAY,
        "AI request stopped. Check this provider's authentication, quota and billing. No fallback was used.",
    )
}
pub async fn complete(
    provider: &str,
    key: &str,
    model: &str,
    prompt: &str,
    mock: Option<(&str, &str)>,
) -> ApiResult<Value> {
    let mut builder = reqwest::Client::builder()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(std::time::Duration::from_secs(25));
    if let Some((endpoint, token)) = mock {
        builder = builder.no_proxy().default_headers({
            let mut headers = axum::http::HeaderMap::new();
            headers.insert("x-joblane-worker", token.parse().map_err(|_| failure())?);
            headers
        });
        #[cfg(target_os = "linux")]
        if endpoint == "http://worker" {
            builder = builder.unix_socket(
                std::path::PathBuf::from(std::env::var("JOBLANE_IPC").unwrap_or("/run/ipc".into()))
                    .join("control.sock"),
            );
        }
        #[cfg(not(target_os = "linux"))]
        if endpoint == "http://worker" {
            return Err(failure());
        }
    } else {
        builder = builder.https_only(true);
    }
    let client = builder.build().map_err(|_| failure())?;
    let endpoint = |url: String| {
        mock.map(|(base, _)| format!("{base}/mock/{provider}/{model}"))
            .unwrap_or(url)
    };
    let messages = json!([{"role":"user","content":prompt}]);
    let request = match provider {
        "openai" => client.post(endpoint("https://api.openai.com/v1/responses".into())).bearer_auth(key)
            .json(&json!({"model":model,"input":prompt,"max_output_tokens":256,"store":false})),
        "openrouter" => client.post(endpoint("https://openrouter.ai/api/v1/chat/completions".into())).bearer_auth(key)
            .json(&json!({"model":model,"messages":messages,"max_tokens":256,"provider":{"allow_fallbacks":false}})),
        "anthropic" => client.post(endpoint("https://api.anthropic.com/v1/messages".into())).header("x-api-key",key).header("anthropic-version","2023-06-01")
            .json(&json!({"model":model,"messages":messages,"max_tokens":256})),
        "google" => client.post(endpoint(format!("https://generativelanguage.googleapis.com/v1beta/models/{model}:generateContent")))
            .header("x-goog-api-key", key).json(&json!({"contents":[{"parts":[{"text":prompt}]}],"generationConfig":{"maxOutputTokens":256}})),
        _ => return Err((StatusCode::BAD_REQUEST, "Unsupported AI provider.")),
    };
    let mut response = request.send().await.map_err(|_| failure())?;
    if response.status() == StatusCode::TOO_MANY_REQUESTS {
        return Err((
            StatusCode::TOO_MANY_REQUESTS,
            "Provider quota exhausted. AI request stopped; no fallback was used.",
        ));
    }
    if !response.status().is_success() {
        return Err(failure());
    }
    // Bound untrusted provider responses. Never log bodies, headers or request errors containing keys.
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.map_err(|_| failure())? {
        if bytes.len() + chunk.len() > 131072 {
            return Err(failure());
        }
        bytes.extend_from_slice(&chunk);
    }
    let body: Value = serde_json::from_slice(&bytes).map_err(|_| failure())?;
    let text = match provider {
        "openai" => body["output"]
            .as_array()
            .into_iter()
            .flatten()
            .flat_map(|v| v["content"].as_array().into_iter().flatten())
            .filter_map(|v| v["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        "anthropic" => body["content"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        "google" => body["candidates"][0]["content"]["parts"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|v| v["text"].as_str())
            .collect::<Vec<_>>()
            .join("\n"),
        _ => body["choices"][0]["message"]["content"]
            .as_str()
            .unwrap_or("")
            .to_owned(),
    };
    if text.is_empty() {
        return Err(failure());
    }
    Ok(
        json!({"text":text.replace(key,"[redacted]"),"provider":provider,"mock":mock.is_some(),"billing":"Your provider API account"}),
    )
}
