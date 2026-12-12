//! `cortex-mcp serve --vaults <dir-or-config> --port N`: the Cortex MCP service on localhost.
use cortex_mcp::http::{serve, Hub, Source};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "usage: cortex-mcp serve --vaults <folder with the vaults | config.json> [--port N] [--host 127.0.0.1] [--timeout SECONDS] [--data DIR] [--forum FILE] [--bridges FILE] [--approvals FILE] [--oauth FILE] [--base-url URL]\n\nconfig.json: {\"vaults\": \"<folder>\" | [\"<vault folder>\", ...], \"timeout\": 60}";

/// Where the vaults are: a folder of vaults, or a JSON config naming them.
fn source(arg: &str) -> Result<(Source, Option<f64>), String> {
    let p = PathBuf::from(arg);
    if p.is_file() {
        let text = std::fs::read_to_string(&p).map_err(|e| format!("cannot read {arg}: {e}"))?;
        let cfg: serde_json::Value =
            serde_json::from_str(&text).map_err(|e| format!("{arg} is not json: {e}"))?;
        let base = p.parent().map(PathBuf::from).unwrap_or_default();
        let at = |s: &str| {
            let q = PathBuf::from(s);
            if q.is_absolute() {
                q
            } else {
                base.join(q)
            }
        };
        let source = match &cfg["vaults"] {
            serde_json::Value::String(s) => Source::Root(at(s)),
            serde_json::Value::Array(l) => {
                Source::List(l.iter().filter_map(|v| v.as_str()).map(at).collect())
            }
            _ => {
                return Err(format!(
                    "{arg} needs \"vaults\": a folder or a list of vault folders"
                ))
            }
        };
        return Ok((source, cfg["timeout"].as_f64()));
    }
    if p.is_dir() {
        return Ok((Source::Root(p), None));
    }
    Err(format!("no such folder or file: {arg}"))
}

#[tokio::main]
async fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.first().map(String::as_str) != Some("serve") {
        eprintln!("{USAGE}");
        return ExitCode::from(2);
    }
    let (mut vaults, mut port, mut host, mut timeout, mut forum, mut bridges) = (
        None,
        0u16,
        "127.0.0.1".to_string(),
        None,
        None::<String>,
        None::<String>,
    );
    let (mut data, mut approvals, mut oauth, mut base) = (None, None, None, None::<String>);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        let mut value = || {
            it.next()
                .cloned()
                .ok_or_else(|| format!("{a} needs a value"))
        };
        let r = match a.as_str() {
            "--vaults" => value().map(|v| vaults = Some(v)),
            "--port" => value().and_then(|v| {
                v.parse()
                    .map(|p| port = p)
                    .map_err(|_| format!("bad port {v}"))
            }),
            "--host" => value().map(|v| host = v),
            "--forum" => value().map(|v| forum = Some(v)),
            "--bridges" => value().map(|v| bridges = Some(v)),
            "--data" => value().map(|v| data = Some(v)),
            "--approvals" => value().map(|v| approvals = Some(v)),
            "--oauth" => value().map(|v| oauth = Some(v)),
            "--base-url" => value().map(|v| base = Some(v)),
            "--timeout" => value().and_then(|v| {
                v.parse::<f64>()
                    .map(|t| timeout = Some(t))
                    .map_err(|_| format!("bad timeout {v}"))
            }),
            other => Err(format!("unknown option {other}")),
        };
        if let Err(e) = r {
            eprintln!("cortex-mcp: {e}\n{USAGE}");
            return ExitCode::from(2);
        }
    }
    let Some(vaults) = vaults else {
        eprintln!("cortex-mcp: --vaults is required\n{USAGE}");
        return ExitCode::from(2);
    };
    if !["127.0.0.1", "localhost", "::1"].contains(&host.as_str()) {
        eprintln!("cortex-mcp: the service listens on localhost only");
        return ExitCode::from(2);
    }
    let (source, cfg_timeout) = match source(&vaults) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("cortex-mcp: {e}");
            return ExitCode::from(2);
        }
    };
    let timeout = Duration::from_secs_f64(timeout.or(cfg_timeout).unwrap_or(60.0));
    // --data DIR keeps the hub's state where the Python hub does: forum.json, approvals.json, oauth.json, alerts.jsonl
    let in_data = |name: &str| data.as_ref().map(|d| PathBuf::from(d).join(name));
    let forum = forum.map(PathBuf::from).or_else(|| in_data("forum.json"));
    let bridges = bridges
        .map(PathBuf::from)
        .or_else(|| in_data("bridges.json"));
    let approvals = approvals
        .map(PathBuf::from)
        .or_else(|| in_data("approvals.json"));
    let oauth = oauth.map(PathBuf::from).or_else(|| in_data("oauth.json"));
    let mut hub = Hub::new(source, timeout);
    if let Some(f) = forum {
        hub = hub.with_forum(Arc::new(cortex_hub::forum::Store::open(f)));
    }
    if let Some(b) = bridges {
        hub = hub.with_bridges(Arc::new(cortex_mcp::bridges::Store::open(b)));
    }
    if let Some(a) = approvals {
        hub = hub.with_approvals(Arc::new(cortex_hub::approvals::Store::open(a)));
    }
    hub.ensure_tokens();
    let listener = match tokio::net::TcpListener::bind((host.as_str(), port)).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("cortex-mcp: cannot listen on {host}:{port}: {e}");
            return ExitCode::from(1);
        }
    };
    let addr = listener
        .local_addr()
        .map(|a| a.to_string())
        .unwrap_or_default();
    if let Some(o) = oauth {
        let alerts = data.as_ref().map(PathBuf::from);
        let base = base.unwrap_or_else(|| format!("http://{addr}"));
        let store = cortex_hub::oauth::Store::open(o, {
            let a = cortex_mcp::sessions::alert_to(alerts.clone());
            Box::new(move |k, v, d| a(k, v, d))
        });
        hub = hub.with_sessions(Arc::new(cortex_mcp::sessions::Sessions::new(
            Arc::new(store),
            &base,
            alerts,
        )));
    }
    let hub = Arc::new(hub);
    eprintln!(
        "cortex-mcp: serving {} on http://{addr}/mcp/<vault>",
        hub.names().join(", ")
    );
    match serve(listener, hub).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cortex-mcp: {e}");
            ExitCode::from(1)
        }
    }
}
