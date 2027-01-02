//! The Cortex hub's owner surface over HTTP: sign-in and its session cookie, the CSRF token, the LAN scope, people and
//! passkeys, the agents' approval page, the approvals' decisions and the forum's owner routes. `app` puts the gate in
//! front of them and hands MCP, discovery and the token endpoint to cortex-mcp's router.
pub mod owner;
pub mod pages;

use axum::body::{to_bytes, Body};
use axum::extract::{ConnectInfo, Request, State};
use axum::response::sse::{Event, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::Router;
use owner::{Owner, Req, Resp, Stamps};
use std::convert::Infallible;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tower::ServiceExt;

struct App {
    owner: Arc<Owner>,
    mcp: Option<Router>,
    listeners: Arc<AtomicUsize>,
}

/// How often the data is looked at while somebody listens, and how many may listen at once.
const LOOK_EVERY: Duration = Duration::from_secs(2);
const LISTENERS: usize = 64;

/// A place among the listeners, given back when the page goes away.
struct Place(Arc<AtomicUsize>);

impl Drop for Place {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Listener {
    owner: Arc<Owner>,
    target: String,
    headers: Vec<(String, String)>,
    socket: String,
    seen: Option<Stamps>,
    _place: Place,
}

impl Listener {
    async fn look(&self) -> Option<Stamps> {
        let (owner, target, headers, socket) = (
            self.owner.clone(),
            self.target.clone(),
            self.headers.clone(),
            self.socket.clone(),
        );
        tokio::task::spawn_blocking(move || {
            owner.stamps(&Req {
                method: "GET",
                target: &target,
                headers: &headers,
                body: b"",
                socket: &socket,
            })
        })
        .await
        .ok()
        .flatten()
    }

    /// The next event: "ready" at once, then "change" with the names of what moved. Ends when the session does.
    async fn next(mut self) -> Option<(Result<Event, Infallible>, Listener)> {
        let Some(before) = self.seen.take() else {
            self.seen = Some(self.look().await?);
            return Some((Ok(Event::default().event("ready").data("ready")), self));
        };
        loop {
            tokio::time::sleep(LOOK_EVERY).await;
            let now = self.look().await?;
            let moved: Vec<&str> = now
                .iter()
                .filter(|(k, v)| before.get(*k) != Some(*v))
                .map(|(k, _)| *k)
                .collect();
            if !moved.is_empty() {
                let event = Event::default().event("change").data(moved.join(","));
                self.seen = Some(now);
                return Some((Ok(event), self));
            }
        }
    }
}

/// `GET /api/events`: says which parts of the pages changed, so that they reload at once. It carries no content.
async fn events(
    app: &App,
    target: String,
    headers: Vec<(String, String)>,
    socket: String,
) -> Response {
    if app.listeners.fetch_add(1, Ordering::SeqCst) >= LISTENERS {
        app.listeners.fetch_sub(1, Ordering::SeqCst);
        return plain(503, "too many listeners");
    }
    let place = Place(app.listeners.clone());
    let listener = Listener {
        owner: app.owner.clone(),
        target,
        headers,
        socket,
        seen: None,
        _place: place,
    };
    let probe = listener.look().await;
    if probe.is_none() {
        return plain(401, "sign in first");
    }
    let stream = futures_util::stream::unfold(listener, Listener::next);
    (
        [("Cache-Control", "no-store"), ("X-Accel-Buffering", "no")],
        Sse::new(stream).keep_alive(KeepAlive::default()),
    )
        .into_response()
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
    if method == "GET" && path == "/api/events" {
        return events(&app, target, headers, socket).await;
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
    Router::new().fallback(handle).with_state(Arc::new(App {
        owner,
        mcp,
        listeners: Arc::default(),
    }))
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
