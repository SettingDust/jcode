//! Paid search APIs share Kagi's no-redirect, no-retry session client.
use super::{SearchResult, WebSearchEngine as Engine};
use crate::config::WebSearchConfig;
use anyhow::{Result, anyhow, ensure};
use serde_json::{Value, json};

fn agents_key(bytes: &[u8], engine: Engine) -> Option<String> {
    let auth: Value = serde_json::from_slice(bytes).ok()?;
    let entry = auth.get(format!("websearch-{}", engine.as_str()))?;
    Some(entry.get("key")?.as_str()?.trim().to_owned())
}

fn key(
    engine: Engine,
    config: &WebSearchConfig,
    env: impl FnOnce(&str) -> Option<String>,
) -> Result<String> {
    let (direct, name) = match engine {
        Engine::Firecrawl => (&config.firecrawl_api_key, &config.firecrawl_api_key_env),
        Engine::Exa => (&config.exa_api_key, &config.exa_api_key_env),
        Engine::Tavily => (&config.tavily_api_key, &config.tavily_api_key_env),
        Engine::Tinyfish => (&config.tinyfish_api_key, &config.tinyfish_api_key_env),
        _ => anyhow::bail!("Unsupported API search engine"),
    };
    direct
        .clone()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            if !config.agents_auth { return None; }
            let path = jcode_env::home_dir()?.join(".agents/auth.json");
            agents_key(&std::fs::read(path).ok()?,engine).filter(|s| !s.is_empty())
        })
        .or_else(|| env(name.trim()))
        .map(|s| s.trim().to_owned())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            anyhow!(
                "Configure websearch.{0}_api_key or websearch.{0}_api_key_env",
                engine.as_str()
            )
        })
}

fn request(
    client: &reqwest::Client,
    engine: Engine,
    query: &str,
    count: usize,
    key: &str,
) -> Result<reqwest::Request> {
    let builder = match engine {
        Engine::Firecrawl => client
            .post("https://api.firecrawl.dev/v2/search")
            .json(&json!({"query":query,"limit":count})),
        Engine::Exa => client.post("https://api.exa.ai/search").json(
            &json!({"query":query,"numResults":count,"contents":{"text":{"maxCharacters":600}}}),
        ),
        Engine::Tavily => client
            .post("https://api.tavily.com/search")
            .json(&json!({"query":query,"max_results":count})),
        Engine::Tinyfish => client
            .get("https://api.search.tinyfish.ai/")
            .query(&[("query", query)]),
        _ => anyhow::bail!("Unsupported API search engine"),
    };
    let (name, value) = if matches!(engine, Engine::Exa | Engine::Tinyfish) {
        ("x-api-key", key.to_owned())
    } else {
        ("authorization", format!("Bearer {key}"))
    };
    let mut header = reqwest::header::HeaderValue::from_str(&value)
        .map_err(|_| anyhow!("Invalid search credential"))?;
    header.set_sensitive(true);
    builder
        .header(name, header)
        .build()
        .map_err(|_| anyhow!("Search request construction failed"))
}

pub(super) async fn search(
    client: &reqwest::Client,
    engine: Engine,
    query: &str,
    count: usize,
    config: &WebSearchConfig,
) -> Result<Vec<SearchResult>> {
    if count == 0 {
        return Ok(vec![]);
    }
    let secret = key(engine, config, |name| jcode_env::var(name).ok())?;
    let req = request(client, engine, query, count, &secret)?;
    let response = client
        .execute(req)
        .await
        .map_err(|_| anyhow!("{} search request failed", engine.as_str()))?;
    ensure!(
        response.status().is_success(),
        "{} search failed: HTTP {}",
        engine.as_str(),
        response.status().as_u16()
    );
    let body: Value = response
        .json()
        .await
        .map_err(|_| anyhow!("Invalid search response JSON"))?;
    parse(&body, count, &secret)
}

fn parse(body: &Value, count: usize, secret: &str) -> Result<Vec<SearchResult>> {
    let rows = body
        .pointer("/data/web")
        .or_else(|| body.get("results"))
        .or_else(|| body.get("data"))
        .and_then(Value::as_array)
        .ok_or_else(|| anyhow!("Missing search results"))?;
    Ok(rows
        .iter()
        .filter_map(|row| {
            let url = row.get("url")?.as_str()?.trim();
            if url.is_empty() || url.contains(secret) {
                return None;
            }
            let title = row["title"]
                .as_str()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(url);
            let snippet = ["description", "text", "content", "snippet"]
                .iter()
                .find_map(|field| row[*field].as_str())
                .or_else(|| row.pointer("/highlights/0").and_then(Value::as_str))
                .unwrap_or_default();
            Some(SearchResult {
                url: url.to_owned(),
                title: title.replace(secret, "[redacted]"),
                snippet: snippet.replace(secret, "[redacted]"),
            })
        })
        .take(count)
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn inline_then_env() {
        let mut cfg: WebSearchConfig =
            serde_json::from_value(json!({"exa_api_key":" token ","exa_api_key_env":"CUSTOM"}))
                .unwrap();
        assert_eq!(key(Engine::Exa, &cfg, |_| panic!()).unwrap(), "token");
        cfg.exa_api_key = Some(" ".into());
        assert_eq!(
            key(Engine::Exa, &cfg, |name| {
                assert_eq!(name, "CUSTOM");
                Some(" fallback ".into())
            })
            .unwrap(),
            "fallback"
        );
        assert!(key(Engine::Exa, &cfg, |_| None).is_err());
    }
    #[test]
    fn sensitive_headers_and_payloads() {
        let client = reqwest::Client::new();
        for (engine, field, header) in [
            (Engine::Firecrawl, "limit", "authorization"),
            (Engine::Exa, "numResults", "x-api-key"),
            (Engine::Tavily, "max_results", "authorization"),
            (Engine::Tinyfish, "", "x-api-key"),
        ] {
            let req = request(&client, engine, "a b", 3, "private-token").unwrap();
            assert!(req.headers()[header].is_sensitive());
            assert!(!format!("{req:?}").contains("private-token"));
            if field.is_empty() {
                assert_eq!(req.url().query(), Some("query=a+b"));
            } else {
                let body: Value =
                    serde_json::from_slice(req.body().unwrap().as_bytes().unwrap()).unwrap();
                assert_eq!(body[field], 3);
                assert_eq!(body["query"], "a b");
                assert!(!body.to_string().contains("private-token"));
            }
        }
    }
    #[test]
    fn normalizes_results_and_filters_echoed_credentials() {
        for field in ["description", "text", "content", "snippet"] {
            let rows = json!([{}, {"url":"https://private-token"},{"url":"https://ok",(field):"match private-token"},{"url":"extra"}]);
            let body = if field == "description" {
                json!({"data":{"web":rows}})
            } else {
                json!({"results":rows})
            };
            let results = parse(&body, 1, "private-token").unwrap();
            assert_eq!(results.len(), 1);
            assert_eq!(results[0].title, "https://ok");
            assert_eq!(results[0].snippet, "match [redacted]");
        }
    }
}

#[test]
fn websearch_agents_auth_scopes_keys_to_the_selected_engine() {
    let fixture = br#"{"websearch-exa":{"key":" sample "},"other":{"key":"ignored"}}"#;
    assert_eq!(agents_key(fixture,Engine::Exa).as_deref(), Some("sample"));
    assert!(agents_key(fixture,Engine::Tinyfish).is_none());
    assert!(agents_key(b"bad",Engine::Exa).is_none());
}
