use crate::error::ApiError;
use crate::sso::{AuthUser, IntrospectOutcome};
use crate::state::AppState;
use crate::util::{client_ip_from_headers, header_string};
use axum::extract::{Request, State};
use axum::http::header::AUTHORIZATION;
use axum::middleware::Next;
use axum::response::Response;
use std::net::SocketAddr;
use std::sync::Arc;

#[derive(Debug, Clone)]
pub struct AuthContext {
    pub user: AuthUser,
    pub token: String,
    pub ip: Option<String>,
    pub user_agent: Option<String>,
}

pub fn request_ip(headers: &axum::http::HeaderMap, req: &Request) -> Option<String> {
    if let Some(ip) = client_ip_from_headers(headers) {
        return Some(ip);
    }
    req.extensions()
        .get::<axum::extract::ConnectInfo<SocketAddr>>()
        .map(|info| info.0.ip().to_string())
}

pub fn request_user_agent(headers: &axum::http::HeaderMap) -> Option<String> {
    header_string(headers, "user-agent").map(|s| s.chars().take(512).collect())
}

pub async fn require_sso(
    State(state): State<Arc<AppState>>,
    mut req: Request,
    next: Next,
) -> Response {
    let headers = req.headers().clone();
    let token = headers
        .get(AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    let Some(token) = token else {
        return ApiError::Unauthorized("未登录或缺少门户访问令牌".to_string()).into_response();
    };
    match state.sso.introspect(&token).await {
        IntrospectOutcome::Active(user) => {
            let ctx = AuthContext {
                user,
                token,
                ip: request_ip(&headers, &req),
                user_agent: request_user_agent(&headers),
            };
            req.extensions_mut().insert(ctx);
            next.run(req).await
        }
        IntrospectOutcome::Denied(reason) => {
            tracing::warn!(reason = %reason, "门户授权校验未通过");
            ApiError::Forbidden("当前账号无权限访问该应用或应用已停用".to_string()).into_response()
        }
        IntrospectOutcome::Invalid => {
            ApiError::Unauthorized("访问令牌无效或已过期".to_string()).into_response()
        }
        IntrospectOutcome::Unavailable(msg) => {
            tracing::error!(error = %msg, "门户鉴权服务不可用");
            ApiError::ServiceUnavailable("AIMS 统一门户鉴权服务暂时不可用".to_string())
                .into_response()
        }
    }
}

use axum::response::IntoResponse;
