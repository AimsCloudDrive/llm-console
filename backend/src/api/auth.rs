use crate::audit::{self, ActorInfo, AuditRecord};
use crate::auth::AuthContext;
use crate::error::{ApiError, ApiResult};
use crate::state::AppState;
use crate::util::{client_ip_from_headers, header_string, truncate_str};
use axum::extract::{ConnectInfo, State};
use axum::http::HeaderMap;
use axum::{Extension, Json};
use serde::Deserialize;
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(Debug, Deserialize)]
pub struct CallbackInput {
    pub code: String,
    pub code_verifier: String,
    #[serde(default)]
    pub redirect_uri: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Deserialize)]
pub struct RefreshInput {
    pub refresh_token: String,
}

pub async fn sso_config(State(state): State<Arc<AppState>>) -> Json<Value> {
    Json(json!({
        "issuer": state.sso.issuer,
        "client_id": state.sso.client_id,
        "redirect_uri": state.sso.redirect_uri,
    }))
}

pub async fn sso_callback(
    State(state): State<Arc<AppState>>,
    ConnectInfo(addr): ConnectInfo<SocketAddr>,
    headers: HeaderMap,
    Json(input): Json<CallbackInput>,
) -> ApiResult<Json<Value>> {
    if input.code.trim().is_empty() || input.code_verifier.trim().is_empty() {
        return Err(ApiError::BadRequest("缺少授权码或 code_verifier".to_string()));
    }
    if let Some(redirect) = input.redirect_uri.as_deref() {
        if !redirect.is_empty() && redirect != state.sso.redirect_uri {
            return Err(ApiError::BadRequest("redirect_uri 与客户端登记不一致".to_string()));
        }
    }
    let _ = input.state;
    let ip = client_ip_from_headers(&headers).or_else(|| Some(addr.ip().to_string()));
    let ua = header_string(&headers, "user-agent").map(|s| s.chars().take(512).collect());

    match state.sso.exchange_code(input.code.trim(), input.code_verifier.trim()).await {
        Ok(token_response) => {
            let user = token_response.get("user").cloned().unwrap_or(Value::Null);
            let actor = ActorInfo {
                actor_type: "user".to_string(),
                actor_sub: user.get("sub").and_then(|v| v.as_str()).map(|s| s.to_string()),
                actor_username: user
                    .get("username")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string()),
                ip: ip.clone(),
                user_agent: ua.clone(),
            };
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: "app.login",
                    outcome: "success",
                    target_type: Some("app"),
                    target_id: Some(&state.sso.client_id),
                    detail: json!({ "client_id": state.sso.client_id }),
                    reason: None,
                    request_id: None,
                },
            )
            .await;
            Ok(Json(token_response))
        }
        Err(err) => {
            let actor = ActorInfo {
                actor_type: "user".to_string(),
                actor_sub: None,
                actor_username: None,
                ip,
                user_agent: ua,
            };
            let message = truncate_str(&err.to_string(), 200);
            audit::record(
                &state,
                &actor,
                AuditRecord {
                    action: "app.login",
                    outcome: "failure",
                    target_type: Some("app"),
                    target_id: Some(&state.sso.client_id),
                    detail: json!({ "error": message }),
                    reason: None,
                    request_id: None,
                },
            )
            .await;
            Err(err)
        }
    }
}

pub async fn sso_refresh(
    State(state): State<Arc<AppState>>,
    Json(input): Json<RefreshInput>,
) -> ApiResult<Json<Value>> {
    if input.refresh_token.trim().is_empty() {
        return Err(ApiError::BadRequest("缺少 refresh_token".to_string()));
    }
    let value = state.sso.refresh(input.refresh_token.trim()).await?;
    Ok(Json(value))
}

pub async fn me(Extension(ctx): Extension<AuthContext>) -> Json<Value> {
    Json(json!({ "user": ctx.user }))
}
