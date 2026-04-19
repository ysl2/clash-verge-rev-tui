use anyhow::{Context, Result, anyhow, bail};
use bytes::Bytes;
use http_body_util::{BodyExt, Full};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Uri};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use hyperlocal::{UnixConnector, Uri as UnixUri};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use std::path::PathBuf;

use crate::model::{
    ClashConfig, LiveConfigs, LiveConnectionsEnvelope, LiveProxyEnvelope, LiveRulesEnvelope, LiveVersion,
};

#[derive(Debug, Clone)]
pub enum ControllerTarget {
    Unix { socket_path: PathBuf },
    Http { base_url: String, secret: Option<String> },
}

#[derive(Debug, Clone)]
pub struct LiveBundle {
    pub transport: String,
    pub version: LiveVersion,
    pub configs: LiveConfigs,
    pub proxies: LiveProxyEnvelope,
    pub rules: LiveRulesEnvelope,
    pub connections: LiveConnectionsEnvelope,
}

pub struct ControllerClient {
    http_client: Client<HttpConnector, Full<Bytes>>,
    unix_client: Client<UnixConnector, Full<Bytes>>,
}

impl ControllerClient {
    pub fn new() -> Self {
        let http_client = Client::builder(TokioExecutor::new()).build(HttpConnector::new());
        let unix_client = Client::builder(TokioExecutor::new()).build(UnixConnector);

        Self {
            http_client,
            unix_client,
        }
    }

    pub async fn collect_live(&self, target: &ControllerTarget) -> Result<LiveBundle> {
        let mut succeeded = false;
        let mut errors = Vec::new();

        let version = match self.request_json(target, Method::GET, "/version", None).await {
            Ok(version) => {
                succeeded = true;
                version
            }
            Err(error) => {
                errors.push(format!("/version: {error}"));
                LiveVersion::default()
            }
        };

        let configs = match self.request_json(target, Method::GET, "/configs", None).await {
            Ok(configs) => {
                succeeded = true;
                configs
            }
            Err(error) => {
                errors.push(format!("/configs: {error}"));
                LiveConfigs::default()
            }
        };

        let proxies = match self.request_json(target, Method::GET, "/proxies", None).await {
            Ok(proxies) => {
                succeeded = true;
                proxies
            }
            Err(error) => {
                errors.push(format!("/proxies: {error}"));
                LiveProxyEnvelope::default()
            }
        };

        let rules = match self.request_json(target, Method::GET, "/rules", None).await {
            Ok(rules) => {
                succeeded = true;
                rules
            }
            Err(error) => {
                errors.push(format!("/rules: {error}"));
                LiveRulesEnvelope::default()
            }
        };

        let connections = match self.request_json(target, Method::GET, "/connections", None).await {
            Ok(connections) => {
                succeeded = true;
                connections
            }
            Err(error) => {
                errors.push(format!("/connections: {error}"));
                LiveConnectionsEnvelope::default()
            }
        };

        if !succeeded {
            bail!(
                "controller endpoints unavailable{}",
                if errors.is_empty() {
                    String::new()
                } else {
                    format!(": {}", errors.join("; "))
                }
            );
        }

        Ok(LiveBundle {
            transport: match target {
                ControllerTarget::Unix { .. } => "ipc".to_string(),
                ControllerTarget::Http { .. } => "http".to_string(),
            },
            version,
            configs,
            proxies,
            rules,
            connections,
        })
    }

    pub async fn switch_proxy(&self, target: &ControllerTarget, group: &str, candidate: &str) -> Result<()> {
        let encoded_group = utf8_percent_encode(group, NON_ALPHANUMERIC).to_string();
        let payload = serde_json::json!({ "name": candidate });
        self.request_empty_json(
            target,
            Method::PUT,
            format!("/proxies/{encoded_group}").as_str(),
            Some(payload.to_string()),
        )
        .await?;
        Ok(())
    }

    pub async fn patch_mode(&self, target: &ControllerTarget, mode: &str) -> Result<()> {
        let payload = serde_json::json!({ "mode": mode });
        self.request_empty_json(target, Method::PATCH, "/configs", Some(payload.to_string()))
            .await?;
        Ok(())
    }

    pub async fn patch_tun(&self, target: &ControllerTarget, enabled: bool) -> Result<()> {
        let payload = serde_json::json!({ "tun": { "enable": enabled } });
        self.request_empty_json(target, Method::PATCH, "/configs", Some(payload.to_string()))
            .await?;
        Ok(())
    }

    pub async fn reload_config(&self, target: &ControllerTarget, path: &str) -> Result<()> {
        let payload = serde_json::json!({ "path": path, "force": true });
        self.request_empty_json(target, Method::PUT, "/configs", Some(payload.to_string()))
            .await?;
        Ok(())
    }

    pub async fn restart_core(&self, target: &ControllerTarget) -> Result<()> {
        self.request_empty_json(target, Method::POST, "/restart", None).await?;
        Ok(())
    }

    pub async fn close_all_connections(&self, target: &ControllerTarget) -> Result<()> {
        self.request_empty_json(target, Method::DELETE, "/connections", None)
            .await?;
        Ok(())
    }

    pub async fn test_proxy_delay(
        &self,
        target: &ControllerTarget,
        name: &str,
        url: &str,
        timeout_ms: u32,
    ) -> Result<u32> {
        let encoded_name = utf8_percent_encode(name, NON_ALPHANUMERIC).to_string();
        let encoded_url = utf8_percent_encode(url, NON_ALPHANUMERIC).to_string();
        let path = format!("/proxies/{encoded_name}/delay?url={encoded_url}&timeout={timeout_ms}");
        let value: serde_json::Value = self.request_json(target, Method::GET, path.as_str(), None).await?;
        let delay = value
            .get("delay")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| anyhow!("controller returned an invalid delay payload"))?;
        Ok(delay as u32)
    }

    async fn request_empty_json(
        &self,
        target: &ControllerTarget,
        method: Method,
        path: &str,
        body: Option<String>,
    ) -> Result<()> {
        let _: serde_json::Value = self.request_json(target, method, path, body).await.or_else(|error| {
            if error.to_string().contains("EOF while parsing") {
                Ok(serde_json::Value::Null)
            } else {
                Err(error)
            }
        })?;
        Ok(())
    }

    pub fn preferred_targets(socket_path: PathBuf, clash: &ClashConfig) -> Vec<ControllerTarget> {
        let mut targets = Vec::with_capacity(2);
        if socket_path.exists() {
            targets.push(ControllerTarget::Unix { socket_path });
        }

        if let Some(controller) = clash.external_controller.clone() {
            let base_url = if controller.starts_with("http://") || controller.starts_with("https://") {
                controller
            } else {
                format!("http://{controller}")
            };
            targets.push(ControllerTarget::Http {
                base_url,
                secret: clash.secret.clone(),
            });
        }

        targets
    }

    async fn request_json<T: DeserializeOwned>(
        &self,
        target: &ControllerTarget,
        method: Method,
        path: &str,
        body: Option<String>,
    ) -> Result<T> {
        let request = match target {
            ControllerTarget::Unix { socket_path } => {
                let uri: Uri = UnixUri::new(socket_path, path).into();
                Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(CONTENT_TYPE, "application/json")
                    .body(body_to_full(body))
                    .context("failed to build unix socket request")?
            }
            ControllerTarget::Http { base_url, secret } => {
                let uri = format!("{base_url}{path}");
                let mut builder = Request::builder()
                    .method(method)
                    .uri(uri)
                    .header(CONTENT_TYPE, "application/json");

                if let Some(secret) = secret
                    && !secret.is_empty()
                {
                    let value = HeaderValue::from_str(format!("Bearer {secret}").as_str())
                        .context("failed to build authorization header")?;
                    builder = builder.header(AUTHORIZATION, value);
                }

                builder
                    .body(body_to_full(body))
                    .context("failed to build http request")?
            }
        };

        let response = match target {
            ControllerTarget::Unix { .. } => self.unix_client.request(request).await,
            ControllerTarget::Http { .. } => self.http_client.request(request).await,
        }
        .context("controller request failed")?;

        let status = response.status();
        let bytes = response
            .into_body()
            .collect()
            .await
            .context("failed to read controller response body")?
            .to_bytes();

        if !status.is_success() {
            let body = String::from_utf8_lossy(&bytes);
            bail!("controller returned {status}: {body}");
        }

        if bytes.is_empty() {
            return serde_json::from_value(serde_json::Value::Null).map_err(|error| anyhow!(error));
        }

        serde_json::from_slice::<T>(&bytes).with_context(|| format!("failed to decode controller response for {path}"))
    }
}

fn body_to_full(body: Option<String>) -> Full<Bytes> {
    match body {
        Some(body) => Full::new(Bytes::from(body)),
        None => Full::new(Bytes::new()),
    }
}
