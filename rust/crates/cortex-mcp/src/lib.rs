//! The Cortex engine as an MCP server over streamable HTTP: the `cortex` tool (brief, ask, read, recall, credit,
//! learn, finish, ...) and `cortex_curate`, one path per vault, one bearer token per vault. Rust port of
//! scripts/cortex_mcp.py; the engine calls are in-process (cortex-index) instead of a `brain.py` subprocess.
pub mod actions;
pub mod approvals;
pub mod bridge_views;
pub mod bridges;
pub mod combined;
pub mod difflib;
pub mod engine;
pub mod gitcommit;
pub mod http;
pub mod protocol;
pub mod rem;
pub mod schema;
pub mod sessions;
pub mod settings;
pub mod sync;
pub mod token;
pub mod update;
pub mod verbs;
