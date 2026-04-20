use anyhow::{Context as _, Result, anyhow, bail};
use bytes::Bytes;
use http_body_util::{BodyExt as _, Full};
use hyper::header::{AUTHORIZATION, CONTENT_TYPE, HeaderValue};
use hyper::{Method, Request, Uri};
use hyper_util::client::legacy::Client;
use hyper_util::client::legacy::connect::HttpConnector;
use hyper_util::rt::TokioExecutor;
use hyperlocal::{UnixConnector, Uri as UnixUri};
use percent_encoding::{NON_ALPHANUMERIC, utf8_percent_encode};
use serde::de::DeserializeOwned;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::str::FromStr as _;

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
        let mut targets = Vec::with_capacity(3);

        if let Some(path) = configured_socket_path(&socket_path, clash) {
            push_target(&mut targets, ControllerTarget::Unix { socket_path: path });
        }

        if let Some(base_url) = normalized_http_controller(clash.external_controller.as_deref()) {
            push_target(
                &mut targets,
                ControllerTarget::Http {
                    base_url,
                    secret: clash.secret.clone(),
                },
            );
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

pub fn configured_socket_path(default_socket_path: &Path, clash: &ClashConfig) -> Option<PathBuf> {
    parse_nonempty_path(clash.external_controller_unix.as_deref()).or_else(|| {
        if default_socket_path.as_os_str().is_empty() {
            None
        } else {
            Some(default_socket_path.to_path_buf())
        }
    })
}

fn body_to_full(body: Option<String>) -> Full<Bytes> {
    match body {
        Some(body) => Full::new(Bytes::from(body)),
        None => Full::new(Bytes::new()),
    }
}

fn parse_nonempty_path(value: Option<&str>) -> Option<PathBuf> {
    value
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(PathBuf::from)
}

fn normalized_http_controller(value: Option<&str>) -> Option<String> {
    let value = value.map(str::trim).filter(|value| !value.is_empty())?;
    if value.starts_with("http://") || value.starts_with("https://") {
        return Some(value.trim_end_matches('/').to_string());
    }

    let mut normalized = if value.starts_with(':') {
        format!("127.0.0.1{value}")
    } else {
        value.to_string()
    };

    if let Ok(mut socket) = SocketAddr::from_str(&normalized) {
        if socket.ip().is_unspecified() {
            socket.set_ip(IpAddr::V4(Ipv4Addr::new(127, 0, 0, 1)));
        }
        normalized = socket.to_string();
    }

    Some(format!("http://{normalized}"))
}

fn push_target(targets: &mut Vec<ControllerTarget>, target: ControllerTarget) {
    if targets.iter().any(|existing| same_target(existing, &target)) {
        return;
    }
    targets.push(target);
}

fn same_target(left: &ControllerTarget, right: &ControllerTarget) -> bool {
    match (left, right) {
        (
            ControllerTarget::Unix { socket_path: left_path },
            ControllerTarget::Unix {
                socket_path: right_path,
            },
        ) => left_path == right_path,
        (
            ControllerTarget::Http { base_url: left_url, .. },
            ControllerTarget::Http {
                base_url: right_url, ..
            },
        ) => left_url == right_url,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::{ControllerClient, configured_socket_path, normalized_http_controller};
    use crate::model::ClashConfig;
    use std::path::PathBuf;

    #[test]
    fn ignores_blank_http_controller() {
        assert_eq!(normalized_http_controller(Some("   ")), None);
    }

    #[test]
    fn normalizes_short_http_controller() {
        assert_eq!(
            normalized_http_controller(Some(":9097")),
            Some("http://127.0.0.1:9097".to_string())
        );
    }

    #[test]
    fn prefers_explicit_unix_socket_path() {
        let clash = ClashConfig {
            external_controller_unix: Some("/tmp/custom.sock".to_string()),
            ..ClashConfig::default()
        };
        assert_eq!(
            configured_socket_path(PathBuf::from("/tmp/default.sock").as_path(), &clash),
            Some(PathBuf::from("/tmp/custom.sock"))
        );
    }

    #[test]
    fn deduplicates_equivalent_targets() {
        let clash = ClashConfig {
            external_controller_unix: Some("/tmp/verge.sock".to_string()),
            external_controller: Some("   ".to_string()),
            ..ClashConfig::default()
        };
        let targets = ControllerClient::preferred_targets(PathBuf::from("/tmp/verge.sock"), &clash);
        assert_eq!(targets.len(), 1);
    }
}
