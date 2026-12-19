mod auth;
use axum::middleware;
use mcpkit::prelude::*;
use mcpkit_axum::McpRouter;

struct Spike;

#[mcp_server(name = "spike", version = "0.0.0")]
impl Spike {
    #[tool(description = "Liveness check; replies pong")]
    async fn ping(&self) -> ToolOutput {
        ToolOutput::text("pong")
    }
}

// The macro only implements the traits you use; mcpkit-axum demands all four, so stub the empty two.
impl ResourceHandler for Spike {
    async fn list_resources(&self, _: &Context<'_>) -> Result<Vec<Resource>, McpError> {
        Ok(vec![])
    }
    async fn read_resource(&self, uri: &str, _: &Context<'_>) -> Result<Vec<ResourceContents>, McpError> {
        Err(McpError::resource_not_found(uri))
    }
}
impl PromptHandler for Spike {
    async fn list_prompts(&self, _: &Context<'_>) -> Result<Vec<Prompt>, McpError> {
        Ok(vec![])
    }
    async fn get_prompt(
        &self,
        name: &str,
        _: Option<serde_json::Map<String, serde_json::Value>>,
        _: &Context<'_>,
    ) -> Result<GetPromptResult, McpError> {
        Err(McpError::invalid_params("get_prompt", format!("no prompt {name}")))
    }
}

#[tokio::main]
async fn main() -> std::io::Result<()> {
    let port = std::env::args().nth(1).unwrap_or_else(|| "3102".into());
    let app = McpRouter::new(Spike)
        .post_path("/mcp/{vault}")
        .sse_path("/sse/{vault}")
        .into_router()
        .layer(middleware::from_fn_with_state(auth::tokens_from_env(), auth::gate));
    let l = tokio::net::TcpListener::bind(format!("127.0.0.1:{port}")).await?;
    axum::serve(l, app).await
}
