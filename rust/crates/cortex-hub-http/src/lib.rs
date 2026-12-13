//! The Cortex hub's owner surface over HTTP: sign-in and its session cookie, the CSRF token, the LAN scope, people and
//! passkeys, the agents' approval page, the approvals' decisions and the forum's owner routes. `app` puts the gate in
//! front of them and hands MCP, discovery and the token endpoint to cortex-mcp's router.
pub mod owner;
pub mod pages;

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Request, State};
use axum::response::Response;
use axum::Router;
use owner::{Owner, Req, Resp};
use std::sync::Arc;
use tower::ServiceExt;

struct App {
    owner: Arc<Owner>,
    mcp: Option<Router>,
}

fn into_response(r: Resp) -> Response {
    let r = r.sanitized();
    let mut b = Response::builder()
        .status(r.code)
        .header("Content-Type", r.ctype)
        .header("Cache-Control", "no-store")
        .header("X-Content-Type-Options", "nosniff")
        .header("Referrer-Policy", "no-referrer")
        .header("Content-Security-Policy", "frame-ancestors 'self'");
    for (k, v) in &r.headers {
        b = b.header(k.as_str(), v.as_str());
    }
    b.body(Body::from(r.body))
        .unwrap_or_else(|_| Response::new(Body::from("refused: a bad header value")))
}

fn plain(code: u16, text: &str) -> Response {
    into_response(Resp::text_pub(code, text))
}

async fn handle(State(app): State<Arc<App>>, req: Request) -> Response {
    let method = req.method().as_str().to_string();
    let target = req
        .uri()
        .path_and_query()
        .map_or_else(|| "/".to_string(), |p| p.as_str().to_string());
    let socket = req
        .extensions()
        .get::<ConnectInfo<std::net::SocketAddr>>()
        .map(|c| c.0.ip().to_string())
        .unwrap_or_default();
    let headers: Vec<(String, String)> = req
        .headers()
        .iter()
        .filter_map(|(k, v)| Some((k.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let path = target.split(['?', '#']).next().unwrap_or("").to_string();
    let probe = Req {
        method: &method,
        target: &target,
        headers: &headers,
        body: b"",
        socket: &socket,
    };
    if let Some(refused) = app.owner.gate(&probe) {
        return into_response(refused);
    }
    if app.owner.is_mcp(&path) || app.owner.oauth_public(&path) {
        return match &app.mcp {
            Some(router) => router
                .clone()
                .oneshot(req)
                .await
                .unwrap_or_else(|e| match e {}),
            None => plain(404, "not found"),
        };
    }
    if method == "POST" {
        let limit = Owner::body_limit(&path);
        let declared = headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case("content-length"))
            .map(|(_, v)| v.trim().parse::<i64>());
        match declared {
            Some(Err(_)) => return plain(400, "bad Content-Length"),
            Some(Ok(n)) if n < 0 => return plain(400, "bad Content-Length"),
            Some(Ok(n)) if n as usize > limit => return plain(413, "request too large"),
            _ => {}
        }
    }
    let body = match to_bytes(req.into_body(), Owner::body_limit(&path) + 1).await {
        Ok(b) if b.len() <= Owner::body_limit(&path) => b,
        _ => return plain(413, "request too large"),
    };
    let r = Req {
        method: &method,
        target: &target,
        headers: &headers,
        body: &body,
        socket: &socket,
    };
    into_response(tokio::task::block_in_place(|| app.owner.handle(&r)))
}

/// The hub's router: the gate and the owner's routes, and `mcp` (cortex-mcp's `http::router`) for `/mcp/<vault>`,
/// discovery, registration and the token endpoint.
pub fn app(owner: Arc<Owner>, mcp: Option<Router>) -> Router {
    Router::new()
        .fallback(handle)
        .with_state(Arc::new(App { owner, mcp }))
}

/// Serves the hub on this listener until it is dropped.
pub async fn serve(
    listener: tokio::net::TcpListener,
    owner: Arc<Owner>,
    mcp: Option<Router>,
) -> std::io::Result<()> {
    axum::serve(
        listener,
        app(owner, mcp).into_make_service_with_connect_info::<std::net::SocketAddr>(),
    )
    .await
}
