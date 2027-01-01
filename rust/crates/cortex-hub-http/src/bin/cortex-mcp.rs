//! `cortex-mcp serve --vaults <dir-or-config> --port N`: the Cortex MCP service and the hub's owner surface (sign-in,
//! approvals, forum, panel) in one process, on localhost (or, with `--lan`, behind the access key).
//!
//! TLS and the CA are not in this listener on purpose: it speaks plain HTTP and Docker (Coolify) terminates HTTPS in front
//! of it. The Python hub's own CA, certificates and second (LAN) listener are therefore not ported; behind a reverse
//! proxy, `--lan --lan-name <host> --trusted-proxy <net>` makes the panel hand out `https://<host>/v/<agent>/` links.
use cortex_hub_http::owner::{mcp_filter, Config, Owner};
use cortex_mcp::http::{router, Hub, Source};
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Duration;

const USAGE: &str = "usage: cortex-mcp serve --vaults <folder with the vaults | config.json> [--port N] [--host 127.0.0.1] [--timeout SECONDS] [--data DIR] [--forum FILE] [--bridges FILE] [--approvals FILE] [--oauth FILE] [--base-url URL] [--domain NAME] [--lan] [--lan-name NAME]... [--trusted-proxy NET]... [--mcp-only] [--no-commit] [--engine DIR] [--tls-dir DIR] [--lan-domain NAME] [--lan-address IP] [--lan-public-port N] [--public-https] [--public-port N] [--container]\n\nconfig.json: {\"vaults\": \"<folder>\" | [\"<vault folder>\", ...], \"timeout\": 60}";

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
    cortex_mcp::gitcommit::use_image_hooks();
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("healthcheck") => return run_healthcheck(),
        Some("stdio") => return run_stdio(&args[1..]),
        Some("serve") => {}
        _ => {
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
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
    let (mut domain, mut lan, mut mcp_only, mut no_commit) = (None::<String>, false, false, false);
    let (mut lan_public_port, mut public_https) = (443u16, false);
    // --container: bind --host as given in a container (its own loopback is unreachable); --public-port: the port browsers use
    let (mut container, mut public_port_flag) = (false, None::<u16>);
    let mut engine = std::env::var("CORTEX_ENGINE").ok().map(PathBuf::from);
    let (mut tls_dir, mut lan_domain, mut lan_ip) =
        (None::<PathBuf>, None::<String>, None::<String>);
    let mut lan_names: Vec<String> = std::env::var("CORTEX_LAN_NAMES")
        .unwrap_or_default()
        .split(',')
        .map(|n| n.trim().to_lowercase())
        .filter(|n| !n.is_empty())
        .collect();
    let mut proxies: Vec<String> =
        vec![std::env::var("CORTEX_TRUSTED_PROXIES").unwrap_or_default()];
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
            "--domain" => value().map(|v| domain = Some(v.trim().to_lowercase())),
            "--lan" => {
                lan = true;
                Ok(())
            }
            "--no-commit" => {
                no_commit = true;
                Ok(())
            }
            "--mcp-only" => {
                mcp_only = true;
                Ok(())
            }
            "--engine" => value().map(|v| engine = Some(PathBuf::from(v))),
            "--tls-dir" => value().map(|v| tls_dir = Some(PathBuf::from(v))),
            "--lan-domain" => value().map(|v| lan_domain = Some(v.trim().to_lowercase())),
            "--lan-address" => value().map(|v| lan_ip = Some(v)),
            "--lan-public-port" => value().and_then(|v| {
                v.parse()
                    .map(|p| lan_public_port = p)
                    .map_err(|_| format!("bad port {v}"))
            }),
            "--public-https" => {
                public_https = true;
                Ok(())
            }
            "--container" => {
                container = true;
                Ok(())
            }
            "--public-port" => value().and_then(|v| {
                v.parse()
                    .map(|p| public_port_flag = Some(p))
                    .map_err(|_| format!("bad port {v}"))
            }),
            "--lan-name" => value().map(|v| lan_names.push(v.trim().to_lowercase())),
            "--trusted-proxy" => value().map(|v| proxies.push(v)),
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
    if let Some(e) = &engine {
        std::env::set_var("CORTEX_ENGINE", e); // the engine repository: `brief` brings a vault up to its engine (cortex_mcp::update)
    }
    let Some(vaults) = vaults else {
        eprintln!("cortex-mcp: --vaults is required\n{USAGE}");
        return ExitCode::from(2);
    };
    if !lan && !container && !["127.0.0.1", "localhost", "::1"].contains(&host.as_str()) {
        eprintln!(
            "cortex-mcp: the service listens on localhost only (--lan: behind the access key; --container: inside Docker)"
        );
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
    let root = match &source {
        Source::Root(r) => Some(r.clone()),
        Source::List(l) => l
            .first()
            .and_then(|f| f.parent())
            .filter(|p| l.iter().all(|v| v.parent() == Some(*p)))
            .map(PathBuf::from),
    };
    let mut hub = Hub::new(source, timeout);
    let forum = forum.map(|f| Arc::new(cortex_hub::forum::Store::open(f)));
    if let Some(f) = &forum {
        hub = hub.with_forum(f.clone());
    }
    if let Some(b) = bridges {
        hub = hub.with_bridges(Arc::new(cortex_mcp::bridges::Store::open(b)));
    }
    let approvals = approvals.map(|a| Arc::new(cortex_hub::approvals::Store::open(a)));
    if let Some(a) = &approvals {
        hub = hub.with_approvals(a.clone());
    }
    hub.ensure_tokens();
    if let (Some(f), Some(e)) = (&forum, &engine) {
        // the whats-new threads up to this engine, once each (the Python hub's hub_whatsnew.publish on start)
        let want = cortex_mcp::update::hub_version(e);
        let (opened, refused) = cortex_hub::whatsnew::publish(f, &e.join("whats-new"), Some(&want));
        for line in refused {
            eprintln!("{line}");
        }
        if let (Some(a), Some(z)) = (opened.first(), opened.last()) {
            eprintln!("whats-new: opened {} threads ({a} to {z})", opened.len());
        }
    }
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
    let public_port =
        public_port_flag.unwrap_or_else(|| listener.local_addr().map_or(0, |a| a.port()));
    let cfg = match root.as_ref().filter(|_| !mcp_only) {
        Some(root) => match owner_config(
            root,
            data.as_deref().map(PathBuf::from),
            &Surface {
                domain,
                lan,
                lan_names,
                proxies,
                port: public_port,
                engine,
                tls_dir,
                lan_domain,
                lan_ip,
                lan_public_port,
                public_https,
            },
        ) {
            Ok(c) => Some(c),
            Err(e) => {
                eprintln!("cortex-mcp: {e}");
                return ExitCode::from(2);
            }
        },
        None => None,
    };
    let default_base = cfg.as_ref().map_or_else(
        || format!("http://{addr}"),
        cortex_hub_http::owner::mcp_base_of,
    );
    let mut oauth_store = None;
    if let Some(o) = oauth {
        let alerts = data.as_ref().map(PathBuf::from);
        let base = base.unwrap_or_else(|| default_base.clone());
        let store = Arc::new(cortex_hub::oauth::Store::open(o, {
            let a = cortex_mcp::sessions::alert_to(alerts.clone());
            Box::new(move |k, v, d| a(k, v, d))
        }));
        hub = hub.with_sessions(Arc::new(cortex_mcp::sessions::Sessions::new(
            store.clone(),
            &base,
            alerts,
        )));
        oauth_store = Some(store);
    }
    if let Some(allows) = cfg.as_ref().and_then(mcp_filter) {
        hub = hub.with_allows(allows); // the LAN listener serves the cortexes marked lan
    }
    if cfg.is_some() && !no_commit {
        hub = hub.with_commit(true); // the Cortex hub commits what each finished task learned
    }
    let hub = Arc::new(hub);
    eprintln!(
        "cortex-mcp: serving {} on http://{addr}/mcp/<vault>",
        hub.names().join(", ")
    );
    let mcp = router(hub.clone());
    let owner = cfg.map(|cfg| owner_surface(&hub, cfg, forum, approvals, oauth_store));
    if let Some(owner) = &owner {
        // every vault on the hub's engine and schema, as the Python hub does when it starts; then the schedules of REM and sync
        if let Some(engine) = owner.cfg.engine.as_deref() {
            let vaults: Vec<PathBuf> = owner.vaults().into_values().collect();
            for line in cortex_mcp::update::upgrade_all(engine, &vaults) {
                eprintln!("{line}");
            }
        }
        owner.start_schedulers();
    }
    let served = match owner {
        Some(owner) => {
            eprintln!("cortex-mcp: the owner's surface is on http://{addr}/ (panel, sign-in, approvals, forum)");
            cortex_hub_http::serve(listener, owner, Some(mcp)).await
        }
        None => cortex_mcp::http::serve(listener, hub).await,
    };
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("cortex-mcp: {e}");
            ExitCode::from(1)
        }
    }
}

/// What the command line says about the owner's surface.
struct Surface {
    domain: Option<String>,
    lan: bool,
    lan_names: Vec<String>,
    proxies: Vec<String>,
    port: u16,
    engine: Option<PathBuf>,
    tls_dir: Option<PathBuf>,
    lan_domain: Option<String>,
    lan_ip: Option<String>,
    lan_public_port: u16,
    public_https: bool,
}

/// The owner's configuration, the way the Python hub's `main` sets its `Hub` class.
fn owner_config(
    root: &std::path::Path,
    data: Option<PathBuf>,
    s: &Surface,
) -> Result<Config, String> {
    if s.lan && data.is_none() {
        return Err(
            "the LAN scope needs --data: the access key and which vaults are marked lan".into(),
        );
    }
    if !s.lan_names.is_empty() && !s.lan {
        return Err("--lan-name needs --lan".into());
    }
    let mut proxies = Vec::new();
    for item in s.proxies.iter().flat_map(|p| p.split(',')) {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        proxies.push(
            cortex_hub::oauth::parse_proxy(item)
                .ok_or_else(|| format!("--trusted-proxy {item}: an address or a network"))?,
        );
    }
    if !s.lan_names.is_empty() && proxies.is_empty() {
        return Err("--lan-name needs --trusted-proxy (CORTEX_TRUSTED_PROXIES): without it every client behind the reverse proxy shares its address".into());
    }
    let mut cfg = Config::localhost(root);
    cfg.data = data.clone();
    cfg.public_port = s.port;
    cfg.lan = s.lan;
    cfg.lan_names = s.lan_names.clone();
    cfg.trusted_proxies = proxies;
    // TLS ends at the reverse proxy in front: the links it serves are https, on the port its browsers use
    cfg.tls = s.public_https;
    cfg.lan_public_port = s.lan_public_port;
    if s.lan && s.public_https {
        cfg.public_port = s.lan_public_port;
    }
    cfg.engine = s.engine.clone();
    cfg.tls_dir = s.tls_dir.clone();
    cfg.lan_domain = s.lan_domain.clone();
    cfg.lan_ip = s.lan_ip.clone();
    if let Ok(o) = std::env::var("CORTEX_OWNER") {
        if !o.trim().is_empty() {
            cfg.owner = o;
        }
    }
    let domain = s.domain.clone().unwrap_or_else(|| "localhost".into());
    cfg.domain = Some(domain.clone());
    cfg.allowed.insert(domain);
    for n in &s.lan_names {
        cfg.allowed.insert(n.clone());
    }
    if s.lan {
        // the LAN listener answers to its own address too
        if let Some(ip) = &s.lan_ip {
            cfg.allowed.insert(ip.clone());
        }
    }
    if s.lan {
        let dir = data.clone().expect("checked above");
        let kf = dir.join("access.key");
        if !kf.is_file() {
            let mut b = [0u8; 24];
            getrandom::fill(&mut b).map_err(|e| format!("no random source: {e}"))?;
            let key = cortex_hub::webauthn::b64u(&b);
            std::fs::create_dir_all(&dir)
                .map_err(|e| format!("cannot make {}: {e}", dir.display()))?;
            std::fs::write(&kf, format!("{key}\n"))
                .map_err(|e| format!("cannot write the access key: {e}"))?;
            eprintln!(
                "new access key in {}: read it on this machine to sign in",
                kf.display()
            );
        }
        cfg.key = std::fs::read_to_string(&kf)
            .ok()
            .map(|k| k.trim().to_string())
            .filter(|k| !k.is_empty());
    }
    Ok(cfg)
}

/// The owner's surface on the same hub: the Python hub's `Hub` handler configured the way its `main` does.
fn owner_surface(
    hub: &Arc<Hub>,
    cfg: Config,
    forum: Option<Arc<cortex_hub::forum::Store>>,
    approvals: Option<Arc<cortex_hub::approvals::Store>>,
    oauth: Option<Arc<cortex_hub::oauth::Store>>,
) -> Arc<Owner> {
    let users = Arc::new(match &cfg.data {
        Some(d) => cortex_hub::users::Store::open(d.join("users.json")),
        None => cortex_hub::users::Store::memory(),
    });
    let mut owner = Owner::new(cfg, users).with_mcp(hub.clone());
    if let Some(o) = oauth {
        owner = owner.with_oauth(o);
    }
    if let Some(f) = forum {
        owner = owner.with_forum(f);
    }
    if let Some(a) = approvals {
        owner = owner.with_approvals(a);
    }
    Arc::new(owner)
}

fn run_healthcheck() -> ExitCode {
    use std::net::{SocketAddr, TcpStream};
    for port in [8443u16, 9443u16] {
        let addr = SocketAddr::from(([127, 0, 0, 1], port));
        if TcpStream::connect_timeout(&addr, Duration::from_secs(3)).is_ok() {
            return ExitCode::SUCCESS;
        }
    }
    ExitCode::from(1)
}

fn run_stdio(args: &[String]) -> ExitCode {
    use std::io::{BufRead, Write};
    let mut vault: Option<PathBuf> = None;
    let mut by: Option<String> = None;
    let mut curator = true;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--vault" => vault = it.next().map(PathBuf::from),
            "--by" => by = it.next().cloned(),
            "--role" => {
                if let Some(r) = it.next() {
                    curator = r != "reader";
                }
            }
            _ => {}
        }
    }
    let Some(vault) = vault else {
        eprintln!("usage: cortex-mcp stdio --vault <path> [--by <agent>] [--role curator|reader]");
        return ExitCode::from(2);
    };
    let name = vault
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "cortex".into());
    let st = cortex_mcp::actions::St {
        vault,
        by,
        curator,
        name,
        version: cortex_mcp::actions::ENGINE_VERSION.to_string(),
        timeout: Duration::from_secs(60),
        commit: true,
        approvals: None,
        forum: None,
        bridges: None,
        gates: None,
        task_reads: Arc::new(std::sync::Mutex::new(Vec::new())),
        allows: None,
    };
    let headers = cortex_mcp::protocol::Headers::default();
    let stdin = std::io::stdin();
    let mut stdout = std::io::stdout();
    for line in stdin.lock().lines() {
        let Ok(line) = line else { break };
        let t = line.trim();
        if t.is_empty() {
            continue;
        }
        let msg: serde_json::Value = match serde_json::from_str(t) {
            Ok(v) => v,
            Err(e) => {
                let err = serde_json::json!({
                    "jsonrpc": "2.0",
                    "id": serde_json::Value::Null,
                    "error": {"code": -32700, "message": format!("parse error: {e}")}
                });
                let _ = writeln!(stdout, "{err}");
                let _ = stdout.flush();
                continue;
            }
        };
        if let Some(resp) = cortex_mcp::protocol::answer(&msg, &st, &headers, false) {
            if let Ok(text) = serde_json::to_string(&resp) {
                let _ = writeln!(stdout, "{text}");
                let _ = stdout.flush();
            }
        }
    }
    ExitCode::SUCCESS
}
