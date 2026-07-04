use std::sync::Arc;

/// Resolved model endpoint. `provider` picks defaults; explicit fields/env override.
#[derive(Clone)]
pub struct AiConfig {
    pub base_url: String,
    pub model: String,
    pub api_key: String,
}

impl std::fmt::Debug for AiConfig {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // never expose the API key in logs/debug output
        f.debug_struct("AiConfig")
            .field("base_url", &self.base_url)
            .field("model", &self.model)
            .field("api_key", &"<redacted>")
            .finish()
    }
}

/// Resolve config from explicit CLI values (each optional) falling back to env.
/// Precedence for each field: explicit arg > provider-specific env > provider default.
/// Provider default is DeepSeek. Errors if no API key is found.
pub fn resolve(
    provider: Option<&str>,
    base_url: Option<&str>,
    model: Option<&str>,
) -> Result<AiConfig, String> {
    let provider = provider
        .map(str::to_string)
        .or_else(|| std::env::var("TESTTUI_PROVIDER").ok())
        .unwrap_or_else(|| "deepseek".to_string());

    let (def_base, def_model, key_envs): (&str, &str, &[&str]) = match provider.as_str() {
        "deepseek" => ("https://api.deepseek.com", "deepseek-chat", &["DEEPSEEK_API_KEY", "HARNESS_API_KEY"]),
        "openai" => ("https://api.openai.com/v1", "gpt-4o-mini", &["OPENAI_API_KEY", "HARNESS_API_KEY"]),
        "dashscope" => ("https://dashscope.aliyuncs.com/compatible-mode/v1", "deepseek-v4-flash", &["DASHSCOPE_API_KEY", "HARNESS_API_KEY"]),
        "ollama" => ("http://localhost:11434/v1", "qwen2.5-coder:7b", &["OLLAMA_API_KEY"]),
        other => return Err(format!("unknown provider {other:?} (use deepseek|openai|dashscope|ollama)")),
    };

    let base = base_url.map(str::to_string)
        .or_else(|| std::env::var("HARNESS_BASE_URL").ok())
        .unwrap_or_else(|| def_base.to_string());
    let model = model.map(str::to_string)
        .or_else(|| std::env::var("HARNESS_MODEL").ok())
        .unwrap_or_else(|| def_model.to_string());
    let key = key_envs.iter().find_map(|e| std::env::var(e).ok())
        .or_else(|| if provider == "ollama" { Some("ollama".to_string()) } else { None })
        .ok_or_else(|| format!("no API key: set one of {key_envs:?}"))?;

    Ok(AiConfig { base_url: base, model, api_key: key })
}

#[cfg(feature = "ai")]
pub fn build_model(cfg: &AiConfig) -> Arc<dyn harness_core::Model> {
    Arc::new(harness_models::OpenAiCompat::with_key(
        cfg.base_url.clone(), cfg.model.clone(), cfg.api_key.clone(),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dashscope_defaults() {
        // no explicit base/model; force the dashscope provider; supply a key via env
        std::env::set_var("DASHSCOPE_API_KEY", "k");
        let c = resolve(Some("dashscope"), None, None).unwrap();
        assert_eq!(c.base_url, "https://dashscope.aliyuncs.com/compatible-mode/v1");
        assert_eq!(c.model, "deepseek-v4-flash");
        assert_eq!(c.api_key, "k");
        std::env::remove_var("DASHSCOPE_API_KEY");
    }

    #[test]
    fn explicit_overrides_win() {
        std::env::set_var("DEEPSEEK_API_KEY", "k2");
        let c = resolve(Some("deepseek"), Some("http://x/v1"), Some("m")).unwrap();
        assert_eq!(c.base_url, "http://x/v1");
        assert_eq!(c.model, "m");
        std::env::remove_var("DEEPSEEK_API_KEY");
    }

    #[test]
    fn missing_key_errors() {
        // ensure no fallback keys are set in the test env for a fresh provider
        std::env::remove_var("OPENAI_API_KEY");
        std::env::remove_var("HARNESS_API_KEY");
        assert!(resolve(Some("openai"), None, None).is_err());
    }
}
