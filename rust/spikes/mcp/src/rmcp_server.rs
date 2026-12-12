mod auth;
use axum::{middleware, routing::any_service, Router};
use rmcp::{
    handler::server::tool::Extension,
    tool, tool_router,
    transport::streamable_http_server::{
        session::local::LocalSessionManager, StreamableHttpServerConfig, StreamableHttpService,
    },
};
use std::sync::Arc;

#[derive(Clone, Default)]
struct Spike;

#[tool_router(server_handler)]
impl Spike {
    #[tool(description = "Liveness check; replies pong")]
    fn ping(&self, Extension(parts): Extension<http::request::Parts>) -> String {
        // the per-vault path reaches the tool through the request parts rmcp injects
        let vault = parts.uri.path().rsplit('/').next().unwrap_or("?");
        format!("pong:{vault}")
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let port = std::env::args().nth(1).unwrap_or_else(|| "3101".into());
    let svc = StreamableHttpService::new(
        || Ok(Spike),
        Arc::new(LocalSessionManager::default()),
        StreamableHttpServerConfig::default(),
    );
    let app = Router::new()
        .route("/mcp/{vault}", any_service(svc))
        .layer(middleware::from_fn_with_state(auth::tokens_from_env(), auth::gate));
    let l = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    axum::serve(l, app).await
}
