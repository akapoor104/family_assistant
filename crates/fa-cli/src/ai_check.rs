//! `fa-cli ai check`: whether each AI step the settings turn on can be
//! reached, accepts its key and has its model, without spending anything.
//!
//! It reads the same `FA_*` settings as the server and asks each service
//! for its model list through the `fa-gateway` adapters (hard rule 7: no
//! other code talks to a model service). Listing models costs nothing and
//! sends no family data. Jev has no such call, so only its key's presence
//! is reported. Run inside the server container (`deploy/fa ai check`),
//! where the settings and the `ai` network already are.

use std::time::Duration;

use anyhow::Result;
use fa_gateway::{Anthropic, Gemini, OpenAiCompatible, Provider, ProviderError, Secret};

/// What one check found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Works.
    Ok,
    /// Not set up, which is allowed: plugins carry on without it.
    Off,
    /// Works, or cannot be checked, but needs a look.
    Warn,
    /// Set up and not working.
    Fail,
}

impl Level {
    fn word(self) -> &'static str {
        match self {
            Self::Ok => "ok",
            Self::Off => "off",
            Self::Warn => "warn",
            Self::Fail => "fail",
        }
    }
}

/// One line of the report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// `local`, `speech`, `jev` or `cloud`.
    pub step: &'static str,
    /// How it went.
    pub level: Level,
    /// What was found and, when something is wrong, what to do.
    pub message: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{:<5} {:<7} {}",
            self.level.word(),
            self.step,
            self.message
        )
    }
}

/// Whether `wanted` is in `offered`. Ollama lists `name:tag` and treats a
/// bare name as `name:latest`.
fn has_model(offered: &[String], wanted: &str) -> bool {
    offered
        .iter()
        .any(|m| m == wanted || *m == format!("{wanted}:latest"))
}

/// A few of `offered`, for the message.
fn some(offered: &[String]) -> String {
    let mut list: Vec<&str> = offered.iter().take(8).map(String::as_str).collect();
    if offered.len() > 8 {
        list.push("...");
    }
    if list.is_empty() {
        "none".into()
    } else {
        list.join(", ")
    }
}

/// Words for a failed listing, with the fix.
fn failure(error: &ProviderError, key_setting: Option<&str>, url_setting: &str) -> String {
    match (error, key_setting) {
        (ProviderError::Unauthorized, Some(key)) => {
            format!(
                "the key was refused (401/403). Fix: put a valid key in {key} in deploy/.env, then deploy/fa restart"
            )
        }
        (ProviderError::Unauthorized, None) => {
            format!("the server refused the request (401/403); check {url_setting}")
        }
        (ProviderError::Network, _) => format!(
            "could not be reached. Fix: check {url_setting} and that the server is running (deploy/fa ai status)"
        ),
        (ProviderError::RateLimited, _) => "the service is rate limiting; try again later".into(),
        (ProviderError::Overloaded, _) => "the service is overloaded; try again later".into(),
        (other, _) => format!("{other}; check {url_setting}"),
    }
}

/// Lists models with `provider` and judges the answer.
async fn probe(
    step: &'static str,
    provider: &dyn Provider,
    key_setting: Option<&str>,
    url_setting: &str,
    model_must_exist: bool,
    fix_missing: &str,
) -> Finding {
    let wanted = provider.model().to_owned();
    match provider.list_models().await {
        Ok(offered) if wanted.is_empty() || has_model(&offered, &wanted) => Finding {
            step,
            level: Level::Ok,
            message: if wanted.is_empty() {
                format!("reachable; models: {}", some(&offered))
            } else {
                format!("reachable; model {wanted} is there")
            },
        },
        Ok(offered) => Finding {
            step,
            level: if model_must_exist {
                Level::Fail
            } else {
                Level::Warn
            },
            message: format!(
                "reachable, but model {wanted} is not in its list (has: {}). {fix_missing}",
                some(&offered)
            ),
        },
        Err(e) => Finding {
            step,
            level: Level::Fail,
            message: failure(&e, key_setting, url_setting),
        },
    }
}

/// Runs every check, reading settings with `get` (empty counts as unset).
pub async fn run(get: impl Fn(&str) -> Option<String>) -> Result<Vec<Finding>> {
    let get = |name: &str| {
        get(name)
            .map(|v| v.trim().to_owned())
            .filter(|v| !v.is_empty())
    };
    let http = reqwest::Client::builder()
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::none())
        .build()?;
    let mut out = Vec::new();

    // Step 2: the local model.
    out.push(match (get("FA_LOCAL_MODEL_URL"), get("FA_LOCAL_MODEL")) {
        (Some(url), Some(model)) => {
            let p = OpenAiCompatible::new(http.clone(), "local", url, None, model);
            probe(
                "local",
                &p,
                None,
                "FA_LOCAL_MODEL_URL",
                true,
                "Fix: deploy/fa ai update (downloads the model in FA_LOCAL_MODEL)",
            )
            .await
        }
        (None, None) => Finding {
            step: "local",
            level: Level::Off,
            message: "FA_LOCAL_MODEL_URL empty: step 2 off; plugins carry on".into(),
        },
        _ => Finding {
            step: "local",
            level: Level::Fail,
            message: "set both FA_LOCAL_MODEL_URL and FA_LOCAL_MODEL, or neither".into(),
        },
    });

    // The speech server.
    out.push(match get("FA_SPEECH_URL") {
        Some(url) => {
            let model = get("FA_SPEECH_MODEL").unwrap_or_default();
            let p = OpenAiCompatible::new(http.clone(), "speech", url, None, model);
            probe(
                "speech",
                &p,
                None,
                "FA_SPEECH_URL",
                false,
                "It may download on first use; deploy/fa ai update fetches it now",
            )
            .await
        }
        None => Finding {
            step: "speech",
            level: Level::Off,
            message: "FA_SPEECH_URL empty: voice off (the button is hidden)".into(),
        },
    });

    // Step 3: Jev, which has no call that costs nothing.
    out.push(match get("FA_JEV_API_KEY") {
        Some(_) => Finding {
            step: "jev",
            level: Level::Warn,
            message: "key set; Jev has no free check, so a bad key shows on the System screen after first use".into(),
        },
        None => Finding {
            step: "jev",
            level: Level::Off,
            message: "FA_JEV_API_KEY empty: step 3 off; plugins carry on".into(),
        },
    });

    // Step 4: the cloud model.
    out.push(match get("FA_CLOUD_API_KEY") {
        None => Finding {
            step: "cloud",
            level: Level::Off,
            message: "FA_CLOUD_API_KEY empty: step 4 and web research off; plugins carry on".into(),
        },
        Some(key) => {
            let key = Secret::new(key);
            let provider = get("FA_CLOUD_PROVIDER").map(|p| p.to_ascii_lowercase());
            let model = get("FA_CLOUD_MODEL");
            let note = "Aliases may be missing from the list; check FA_CLOUD_MODEL";
            match provider.as_deref() {
                None | Some("anthropic") => {
                    let url =
                        get("FA_CLOUD_URL").unwrap_or_else(|| fa_gateway::ANTHROPIC_URL.into());
                    let model = model.unwrap_or_else(|| fa_gateway::ANTHROPIC_MODEL.into());
                    let p = Anthropic::new(http.clone(), url, key, model);
                    probe(
                        "cloud",
                        &p,
                        Some("FA_CLOUD_API_KEY"),
                        "FA_CLOUD_URL",
                        false,
                        note,
                    )
                    .await
                }
                Some("gemini") | Some("openai") if model.is_none() => Finding {
                    step: "cloud",
                    level: Level::Fail,
                    message: "FA_CLOUD_MODEL is required for openai and gemini".into(),
                },
                Some("gemini") => {
                    let url = get("FA_CLOUD_URL").unwrap_or_else(|| fa_gateway::GEMINI_URL.into());
                    let p = Gemini::new(http.clone(), url, key, model.unwrap_or_default());
                    probe(
                        "cloud",
                        &p,
                        Some("FA_CLOUD_API_KEY"),
                        "FA_CLOUD_URL",
                        false,
                        note,
                    )
                    .await
                }
                Some("openai") => {
                    let url = get("FA_CLOUD_URL").unwrap_or_else(|| fa_gateway::OPENAI_URL.into());
                    let p = OpenAiCompatible::new(
                        http.clone(),
                        "openai",
                        url,
                        Some(key),
                        model.unwrap_or_default(),
                    );
                    probe(
                        "cloud",
                        &p,
                        Some("FA_CLOUD_API_KEY"),
                        "FA_CLOUD_URL",
                        false,
                        note,
                    )
                    .await
                }
                Some(other) => Finding {
                    step: "cloud",
                    level: Level::Fail,
                    message: format!(
                        "FA_CLOUD_PROVIDER {other:?} is not anthropic, openai or gemini"
                    ),
                },
            }
        }
    });
    Ok(out)
}

/// Whether any finding failed.
#[must_use]
pub fn failed(findings: &[Finding]) -> bool {
    findings.iter().any(|f| f.level == Level::Fail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ollama_names_match_with_or_without_latest() {
        let offered = vec!["llama3.2:latest".to_owned(), "qwen3:8b".to_owned()];
        assert!(has_model(&offered, "llama3.2"));
        assert!(has_model(&offered, "qwen3:8b"));
        assert!(!has_model(&offered, "qwen3"));
    }

    #[tokio::test]
    async fn nothing_set_means_everything_off_and_nothing_sent() {
        let findings = run(|_| None).await.unwrap();
        assert_eq!(findings.len(), 4);
        assert!(findings.iter().all(|f| f.level == Level::Off));
        assert!(!failed(&findings));
    }

    #[tokio::test]
    async fn half_settings_fail_with_the_fix() {
        let findings = run(|name| match name {
            "FA_LOCAL_MODEL" => Some("llama3.2".into()),
            "FA_CLOUD_API_KEY" => Some("k".into()),
            "FA_CLOUD_PROVIDER" => Some("gemini".into()),
            _ => None,
        })
        .await
        .unwrap();
        assert_eq!(findings[0].level, Level::Fail);
        assert!(findings[0].message.contains("FA_LOCAL_MODEL_URL"));
        assert_eq!(findings[3].level, Level::Fail);
        assert!(findings[3].message.contains("FA_CLOUD_MODEL"));
        assert!(failed(&findings));
    }

    #[tokio::test]
    async fn an_unreachable_server_says_how_to_fix_it() {
        // Port 9 on loopback: nothing listens, so the connection is refused.
        let findings = run(|name| match name {
            "FA_LOCAL_MODEL_URL" => Some("http://127.0.0.1:9/v1".into()),
            "FA_LOCAL_MODEL" => Some("llama3.2".into()),
            _ => None,
        })
        .await
        .unwrap();
        assert_eq!(findings[0].level, Level::Fail);
        assert!(findings[0].message.contains("could not be reached"));
    }

    #[test]
    fn a_refused_key_names_the_setting_and_never_the_key() {
        let text = failure(
            &ProviderError::Unauthorized,
            Some("FA_CLOUD_API_KEY"),
            "FA_CLOUD_URL",
        );
        assert!(text.contains("FA_CLOUD_API_KEY"));
        assert!(!text.contains("sk-"));
    }
}
