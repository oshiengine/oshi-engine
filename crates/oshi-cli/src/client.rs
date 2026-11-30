//! Thin API client used by every command that talks to a running engine.

use anyhow::{Context, bail};
use oshi_core::paths::DataPaths;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

pub struct Api {
    http: reqwest::Client,
    pub base: String,
    pub token: String,
}

impl Api {
    pub fn new(
        paths: &DataPaths,
        url: Option<String>,
        key: Option<String>,
    ) -> anyhow::Result<Self> {
        let base = match url {
            Some(u) => u,
            None => {
                let cfg =
                    oshi_core::config::EngineConfig::load_effective(paths).unwrap_or_default();
                format!("http://{}", cfg.server.bind)
            }
        };
        let token = match key {
            Some(k) => k,
            None => std::fs::read_to_string(paths.cli_key())
                .map(|s| s.trim().to_string())
                .map_err(|_| anyhow::anyhow!(oshi_i18n::t("cli-no-key")))?,
        };
        Ok(Self {
            http: reqwest::Client::builder()
                .timeout(std::time::Duration::from_secs(120))
                .build()?,
            base: base.trim_end_matches('/').to_string(),
            token,
        })
    }

    async fn handle<T: DeserializeOwned>(
        &self,
        resp: Result<reqwest::Response, reqwest::Error>,
    ) -> anyhow::Result<T> {
        let resp = match resp {
            Ok(r) => r,
            Err(e) if e.is_connect() => {
                bail!(oshi_i18n::ta("cli-not-running", &[("url", &self.base)]))
            }
            Err(e) => return Err(e.into()),
        };
        let status = resp.status();
        let body: Value = resp.json().await.unwrap_or(Value::Null);
        if !status.is_success() {
            let msg = body
                .pointer("/error/message")
                .and_then(|m| m.as_str())
                .unwrap_or("request failed");
            bail!("{status}: {msg}");
        }
        serde_json::from_value(body).context("unexpected response")
    }

    pub async fn get<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let r = self
            .http
            .get(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await;
        self.handle(r).await
    }

    pub async fn send<T: DeserializeOwned, B: Serialize>(
        &self,
        method: reqwest::Method,
        path: &str,
        body: &B,
    ) -> anyhow::Result<T> {
        let r = self
            .http
            .request(method, format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .json(body)
            .send()
            .await;
        self.handle(r).await
    }

    pub async fn post<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> anyhow::Result<T> {
        self.send(reqwest::Method::POST, path, body).await
    }

    pub async fn put<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> anyhow::Result<T> {
        self.send(reqwest::Method::PUT, path, body).await
    }

    pub async fn patch<T: DeserializeOwned, B: Serialize>(
        &self,
        path: &str,
        body: &B,
    ) -> anyhow::Result<T> {
        self.send(reqwest::Method::PATCH, path, body).await
    }

    /// Posts raw bytes, e.g. a file upload.
    pub async fn post_bytes<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        bytes: Vec<u8>,
        content_type: &str,
    ) -> anyhow::Result<T> {
        let r = self
            .http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .query(query)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(bytes)
            .send()
            .await;
        self.handle(r).await
    }

    /// Puts raw bytes, e.g. a file that replaces another.
    pub async fn put_bytes<T: DeserializeOwned>(
        &self,
        path: &str,
        bytes: Vec<u8>,
        content_type: &str,
    ) -> anyhow::Result<T> {
        let r = self
            .http
            .put(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .header(reqwest::header::CONTENT_TYPE, content_type)
            .body(bytes)
            .send()
            .await;
        self.handle(r).await
    }

    pub async fn delete<T: DeserializeOwned>(&self, path: &str) -> anyhow::Result<T> {
        let r = self
            .http
            .delete(format!("{}{path}", self.base))
            .bearer_auth(&self.token)
            .send()
            .await;
        self.handle(r).await
    }

    pub fn ws_url(&self, path: &str) -> String {
        let base = self
            .base
            .replacen("https://", "wss://", 1)
            .replacen("http://", "ws://", 1);
        format!("{base}{path}")
    }
}
