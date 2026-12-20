use crate::config::Config;
use crate::error::ApiError;
use axum::http::StatusCode;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AuthUser {
    pub sub: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub email: String,
    #[serde(default)]
    pub name: String,
}

#[derive(Debug, Clone)]
pub enum IntrospectOutcome {
    Active(AuthUser),
    Denied(String),
    Invalid,
    Unavailable(String),
}

#[derive(Clone)]
pub struct SsoClient {
    pub issuer: String,
    pub client_id: String,
    pub client_secret: String,
    pub redirect_uri: String,
    http: reqwest::Client,
}

impl SsoClient {
    pub fn from_config(cfg: &Config) -> Self {
        let http = reqwest::Client::builder()
            .connect_timeout(Duration::from_secs(4))
            .timeout(Duration::from_secs(12))
            .build()
            .unwrap_or_else(|_| reqwest::Client::new());
        Self {
            issuer: cfg.sso.issuer.trim_end_matches('/').to_string(),
            client_id: cfg.sso.client_id.clone(),
            client_secret: cfg.sso.client_secret.clone(),
            redirect_uri: cfg.sso.redirect_uri.clone(),
            http,
        }
    }

    async fn post_json(&self, path: &str, body: Value) -> Result<(StatusCode, Value), ApiError> {
        let url = format!("{}{}", self.issuer, path);
        let resp = self
            .http
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                tracing::error!(error = %e, path, "调用门户接口失败");
                ApiError::ServiceUnavailable("无法连接 AIMS 统一门户".to_string())
            })?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        let value: Value = serde_json::from_str(&text).unwrap_or_else(|_| {
            json!({ "error": if text.is_empty() { "门户返回空响应".to_string() } else { text.chars().take(300).collect::<String>() } })
        });
        Ok((status, value))
    }

    fn map_error(status: StatusCode, body: &Value) -> ApiError {
        let message = body
            .get("error")
            .and_then(|v| v.as_str())
            .unwrap_or("门户请求失败")
            .to_string();
        let code = body.get("code").and_then(|v| v.as_str()).unwrap_or("");
        if code == "access_denied" || status == StatusCode::FORBIDDEN {
            return ApiError::Forbidden(message);
        }
        match status.as_u16() {
            400 => ApiError::BadRequest(message),
            401 => ApiError::Unauthorized(message),
            403 => ApiError::Forbidden(message),
            404 => ApiError::BadRequest(message),
            429 => ApiError::Upstream {
                status: StatusCode::TOO_MANY_REQUESTS,
                message,
            },
            _ => ApiError::ServiceUnavailable(format!("门户返回异常（{}）：{}", status.as_u16(), message)),
        }
    }

    /// 用授权码 + PKCE verifier 换取令牌（client_secret 只在服务端使用）。
    pub async fn exchange_code(&self, code: &str, code_verifier: &str) -> Result<Value, ApiError> {
        if self.client_secret.is_empty() {
            return Err(ApiError::ServiceUnavailable(
                "服务端未配置 SSO_CLIENT_SECRET".to_string(),
            ));
        }
        let body = json!({
            "grant_type": "authorization_code",
            "code": code,
            "redirect_uri": self.redirect_uri,
            "client_id": self.client_id,
            "client_secret": self.client_secret,
            "code_verifier": code_verifier,
        });
        let (status, value) = self.post_json("/oauth/token", body).await?;
        if !status.is_success() {
            return Err(Self::map_error(status, &value));
        }
        if value.get("access_token").and_then(|v| v.as_str()).is_none() {
            return Err(ApiError::ServiceUnavailable("门户令牌响应缺少 access_token".to_string()));
        }
        Ok(value)
    }

    pub async fn refresh(&self, refresh_token: &str) -> Result<Value, ApiError> {
        if self.client_secret.is_empty() {
            return Err(ApiError::ServiceUnavailable(
                "服务端未配置 SSO_CLIENT_SECRET".to_string(),
            ));
        }
        let body = json!({
            "grant_type": "refresh_token",
            "refresh_token": refresh_token,
            "client_id": self.client_id,
            "client_secret": self.client_secret,
        });
        let (status, value) = self.post_json("/oauth/token", body).await?;
        if !status.is_success() {
            return Err(Self::map_error(status, &value));
        }
        if value.get("access_token").and_then(|v| v.as_str()).is_none() {
            return Err(ApiError::ServiceUnavailable("门户刷新响应缺少 access_token".to_string()));
        }
        Ok(value)
    }

    /// 批量上报审计事件到门户 /api/audit/events。
    pub async fn report_audit(&self, events: Vec<Value>) -> Result<(u64, u64), String> {
        if self.client_secret.is_empty() {
            return Err("SSO_CLIENT_SECRET 未配置".to_string());
        }
        let body = json!({
            "client_id": self.client_id,
            "client_secret": self.client_secret,
            "events": events,
        });
        let url = format!("{}/api/audit/events", self.issuer);
        let resp = self
            .http
            .post(&url)
            .json(&body)
            .send()
            .await
            .map_err(|e| format!("上报门户失败: {e}"))?;
        let status = resp.status();
        let text = resp.text().await.unwrap_or_default();
        if !status.is_success() {
            return Err(format!(
                "门户返回 {}: {}",
                status.as_u16(),
                text.chars().take(200).collect::<String>()
            ));
        }
        let value: Value = serde_json::from_str(&text).unwrap_or_default();
        let accepted = value.get("accepted").and_then(|v| v.as_u64()).unwrap_or(0);
        let duplicates = value.get("duplicates").and_then(|v| v.as_u64()).unwrap_or(0);
        Ok((accepted, duplicates))
    }

    /// 实时自省：同时校验令牌签名/过期、aud、会话、用户、应用与授权。
    pub async fn introspect(&self, token: &str) -> IntrospectOutcome {
        if self.client_secret.is_empty() {
            return IntrospectOutcome::Unavailable("SSO_CLIENT_SECRET 未配置".to_string());
        }
        let body = json!({
            "client_id": self.client_id,
            "client_secret": self.client_secret,
            "token": token,
        });
        match self.post_json("/oauth/introspect", body).await {
            Ok((status, value)) => {
                if !status.is_success() {
                    tracing::error!(status = status.as_u16(), "门户 /oauth/introspect 返回异常");
                    return IntrospectOutcome::Unavailable(format!(
                        "门户返回 {}",
                        status.as_u16()
                    ));
                }
                let active = value.get("active").and_then(|v| v.as_bool()).unwrap_or(false);
                let can_access = value
                    .get("can_access")
                    .and_then(|v| v.as_bool())
                    .unwrap_or(false);
                if active && can_access {
                    let user = AuthUser {
                        sub: value
                            .get("sub")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        username: value
                            .get("username")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        email: value
                            .get("email")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                        name: value
                            .get("name")
                            .and_then(|v| v.as_str())
                            .unwrap_or("")
                            .to_string(),
                    };
                    IntrospectOutcome::Active(user)
                } else {
                    let reason = value
                        .get("reason")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if matches!(
                        reason.as_str(),
                        "no_grant" | "app_disabled" | "user_disabled" | "user_not_found" | "app_not_found"
                    ) {
                        IntrospectOutcome::Denied(reason)
                    } else {
                        IntrospectOutcome::Invalid
                    }
                }
            }
            Err(ApiError::ServiceUnavailable(msg)) => IntrospectOutcome::Unavailable(msg),
            Err(other) => IntrospectOutcome::Unavailable(other.to_string()),
        }
    }
}
