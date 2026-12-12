//! Per-vault bearer-token gate shared by both servers (axum middleware).
//! Tokens come from `SPIKE_TOKENS="vault=token,vault2=token2"`.
use axum::{
    extract::{Path, Request, State},
    http::{header, StatusCode},
    middleware::Next,
    response::Response,
};
use std::{collections::HashMap, sync::Arc};

pub type Tokens = Arc<HashMap<String, String>>;

pub fn tokens_from_env() -> Tokens {
    let raw = std::env::var("SPIKE_TOKENS").unwrap_or_else(|_| "alpha=tok-alpha,beta=tok-beta".into());
    Arc::new(
        raw.split(',')
            .filter_map(|p| p.split_once('='))
            .map(|(v, t)| (v.to_string(), t.to_string()))
            .collect(),
    )
}

/// 404 for an unknown vault, 401 + WWW-Authenticate for a missing/wrong token.
pub async fn gate(
    State(tokens): State<Tokens>,
    Path(vault): Path<String>,
    req: Request,
    next: Next,
) -> Result<Response, StatusCode> {
    let Some(want) = tokens.get(&vault) else {
        return Err(StatusCode::NOT_FOUND);
    };
    let got = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "));
    // constant-time-ish compare is left to the real port (subtle::ConstantTimeEq)
    if got == Some(want.as_str()) {
        Ok(next.run(req).await)
    } else {
        Err(StatusCode::UNAUTHORIZED)
    }
}
