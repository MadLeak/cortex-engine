//! `cortex`: equivalente en Rust de `brain.py` (solo lectura por ahora: `recall`).
use cortex_core::vault;
use cortex_index::score::Scorer;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "uso: cortex recall <bóveda> <consulta...> [--mode quick|normal|deep] [--session S] [--by NOMBRE] [--no-body] [--host SISTEMA] [--no-snapshot]\n     cortex read <bóveda> <título> [--no-snapshot]\n     cortex credit <bóveda> <título...> [--session S] [--by NOMBRE]\n     cortex learn <bóveda> --title T --summary S --up U --content C --evidence E [--type T] [--by B] [--truth current|historical] [--contradicts T] [--verify-intent I] [--verify-keywords K...] [--verify L]... [--system S...]\n     cortex session <bóveda> new|status|close [--mode quick|normal|deep] [--session S] [--by NOMBRE]\n     cortex stats|affinity|doctor <bóveda>\n     cortex lint <bóveda> [--fix] [--quiet]\n     cortex activity <bóveda> dreamed|rested|measured [--nodes F] [--note T] [--alarm]\n     cortex questions <bóveda> status|todo|import [archivo] [--limit N]\n     cortex ideas <bóveda> [--min-count N] [--limit N] [--dry-run]\n     cortex externals <bóveda> [--clean]\n     cortex layers <bóveda> [--to N]";

/// Imprime una nota: ruta, capa, resumen y cuerpo.
fn read(args: &[String]) -> Result<(), String> {
    let no_snapshot = args.iter().skip(1).any(|a| a == "--no-snapshot");
    let rest: Vec<String> = args
        .iter()
        .skip(1)
        .filter(|a| *a != "--no-snapshot")
        .cloned()
        .collect();
    let (root, title) = (
        args.first().ok_or(USAGE)?,
        Some(&rest[..]).filter(|t| !t.is_empty()).ok_or(USAGE)?,
    );
    let v = if no_snapshot {
        vault::load(Path::new(root))
    } else {
        cortex_index::snapshot::load_vault(Path::new(root))
    }
    .map_err(|e| format!("no se pudo leer {root}: {e}"))?;
    let key = cortex_core::norm(&title.join(" "));
    let n = v
        .notes
        .get(&key)
        .ok_or_else(|| format!("no hay ninguna nota llamada \"{}\"", title.join(" ")))?;
    println!(
        "# {} ({}, L{})\n{}\n\n{}",
        n.title,
        n.rel,
        n.layer().unwrap_or(0),
        n.summary(),
        n.text.trim()
    );
    Ok(())
}

/// Acredita notas (como `brain.py credit`: confirma provisionales, sin reescribir la memoria caliente).
fn credit(args: &[String]) -> Result<(), String> {
    use cortex_index::state::{self, Sessions};
    let root = args.first().ok_or(USAGE)?;
    let (mut titles, mut session, mut by) = (Vec::new(), None, None);
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--session" => session = Some(it.next().ok_or(USAGE)?.clone()),
            "--by" => by = Some(it.next().ok_or(USAGE)?.clone()),
            _ => titles.push(a.clone()),
        }
    }
    if titles.is_empty() {
        return Err(USAGE.to_string());
    }
    let v = vault::load(Path::new(root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
    let (mut keys, mut missing) = (Vec::new(), Vec::new());
    for t in &titles {
        match v.notes.get(&cortex_core::norm(t)) {
            Some(n) => {
                let k = cortex_index::score::weight_key(n);
                if !keys.contains(&k) {
                    keys.push(k);
                }
            }
            None => missing.push(t.as_str()),
        }
    }
    let ses = Sessions::new(Path::new(root)).with_titles(state::titles_by_key(&v));
    let sid = match session {
        Some(s) => s,
        None => {
            let (sid, notes) = ses.auto(None, false, by.as_deref())?;
            for n in notes {
                println!("{n}");
            }
            sid
        }
    };
    ses.mark_credited(&sid);
    let group = state::random_hex(4);
    state::record(
        Path::new(root),
        "used",
        &keys,
        Some(&sid),
        Some(&group),
        &serde_json::Map::new(),
    )?;
    let tail = if missing.is_empty() {
        String::new()
    } else {
        format!(" · not found: {}", missing.join(", "))
    };
    println!("credited {} nodes{tail}", keys.len());
    for title in cortex_index::write::confirm_provisional(Path::new(root), &keys)? {
        println!("confirmed \"{title}\": provisional → seed");
    }
    Ok(())
}

/// Error de la línea de comandos con su código de salida.
struct CliErr(String, u8);

impl From<String> for CliErr {
    fn from(m: String) -> CliErr {
        CliErr(m, 1)
    }
}

/// Valor de una opción de `learn` (como argparse: la opción sin valor es un error de uso).
fn opt_value<'a>(
    it: &mut std::iter::Peekable<std::slice::Iter<'a, String>>,
    flag: &str,
) -> Result<&'a String, CliErr> {
    it.next()
        .ok_or_else(|| CliErr(format!("{flag}: expected one argument"), 2))
}

/// Valores de una opción `nargs="*"`: hasta la siguiente opción (`--algo`).
fn opt_list(it: &mut std::iter::Peekable<std::slice::Iter<'_, String>>) -> Vec<String> {
    let mut out = Vec::new();
    while let Some(v) = it.peek() {
        if v.starts_with("--") {
            break;
        }
        out.push((*v).clone());
        it.next();
    }
    out
}

/// `cortex learn`: una lección propia del agente (L3 provisional), como `brain.py learn`.
fn learn(args: &[String]) -> Result<(), CliErr> {
    use cortex_index::write::{LearnArgs, VERIFY_INTENTS};
    let root = args.first().ok_or(USAGE.to_string())?;
    let mut a = LearnArgs {
        truth: "current".into(),
        ..LearnArgs::default()
    };
    let (mut have, mut it) = (Vec::<&str>::new(), args[1..].iter().peekable());
    while let Some(flag) = it.next() {
        let f = flag.as_str();
        match f {
            "--title" => a.title = opt_value(&mut it, f)?.clone(),
            "--summary" => a.summary = opt_value(&mut it, f)?.clone(),
            "--up" => a.up = opt_value(&mut it, f)?.clone(),
            "--content" => a.content = opt_value(&mut it, f)?.clone(),
            "--evidence" => a.evidence = opt_value(&mut it, f)?.clone(),
            "--type" => {
                let t = opt_value(&mut it, f)?;
                if !["decision", "error", "example", "fact", "procedure"].contains(&t.as_str()) {
                    return Err(CliErr(format!("argument --type: invalid choice: '{t}'"), 2));
                }
                a.typ = Some(t.clone());
            }
            "--by" => a.by = Some(opt_value(&mut it, f)?.clone()),
            "--truth" => {
                let t = opt_value(&mut it, f)?;
                if t != "current" && t != "historical" {
                    return Err(CliErr(
                        format!("argument --truth: invalid choice: '{t}'"),
                        2,
                    ));
                }
                a.truth = t.clone();
            }
            "--contradicts" => a.contradicts = Some(opt_value(&mut it, f)?.clone()),
            "--verify-intent" => {
                let t = opt_value(&mut it, f)?;
                if !VERIFY_INTENTS.contains(&t.as_str()) {
                    return Err(CliErr(
                        format!("argument --verify-intent: invalid choice: '{t}'"),
                        2,
                    ));
                }
                a.verify_intent = Some(t.clone());
            }
            "--verify-keywords" => a.verify_keywords = Some(opt_list(&mut it)),
            "--verify" => a
                .verify
                .get_or_insert_with(Vec::new)
                .push(opt_value(&mut it, f)?.clone()),
            "--system" => a.system = Some(opt_list(&mut it)),
            other => {
                return Err(CliErr(
                    format!("unrecognized arguments: {other}\n{USAGE}"),
                    2,
                ))
            }
        }
        have.push(f);
    }
    for required in ["--title", "--summary", "--up", "--content", "--evidence"] {
        if !have.contains(&required) {
            return Err(CliErr(
                format!("the following arguments are required: {required}"),
                2,
            ));
        }
    }
    match cortex_index::write::learn_coded(Path::new(root), &a) {
        Ok(msg) => {
            println!("{msg}");
            Ok(())
        }
        Err(e) => Err(CliErr(format!("✖ {}", e.msg), e.code)),
    }
}

fn default_host() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else {
        "linux"
    }
}

fn recall(args: &[String]) -> Result<(), String> {
    let root = args.first().ok_or(USAGE)?;
    let mut words = Vec::new();
    let mut opts = cortex_index::recall::RecallOpts::default();
    let mut it = args.iter().skip(1);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mode" => opts.mode = Some(it.next().ok_or(USAGE)?.clone()),
            "--session" => opts.session = Some(it.next().ok_or(USAGE)?.clone()),
            "--by" => opts.by = Some(it.next().ok_or(USAGE)?.clone()),
            "--host" => opts.host = Some(it.next().ok_or(USAGE)?.to_lowercase()),
            "--no-body" => opts.no_body = true,
            "--no-snapshot" => opts.no_snapshot = true,
            _ => words.push(a.as_str()),
        }
    }
    if words.is_empty() {
        return Err(USAGE.to_string());
    }
    for line in cortex_index::recall::run(Path::new(root), &words.join(" "), &opts)? {
        println!("{line}");
    }
    Ok(())
}

/// Medición de rendimiento: carga, índice y consulta media sobre una bóveda (herramienta de desarrollo).
fn bench(args: &[String]) -> Result<(), String> {
    use std::time::Instant;
    let root = args.first().ok_or("uso: cortex bench <bóveda>")?;
    let t = Instant::now();
    let v = vault::load(Path::new(root)).map_err(|e| e.to_string())?;
    let load = t.elapsed();
    let t = Instant::now();
    let scorer = Scorer::new(&v, Path::new(root), default_host(), 3);
    let index = t.elapsed();
    let qs = [
        "term12 term99 garden",
        "slug water soil",
        "term2500 memory",
        "network graph recall index",
    ];
    let t = Instant::now();
    let runs = 40;
    for i in 0..runs {
        scorer.score(qs[i % qs.len()], &BTreeMap::new());
    }
    let q = t.elapsed() / runs as u32;
    println!(
        "nodes={} load={:.0}ms index={:.0}ms score/query={:.2}ms",
        v.notes.len(),
        load.as_secs_f64() * 1e3,
        index.as_secs_f64() * 1e3,
        q.as_secs_f64() * 1e3
    );
    Ok(())
}

/// Argumentos de un comando de mantenimiento, como los reparte argparse: posicionales, opciones con valor y banderas.
struct Parsed {
    pos: Vec<String>,
    opts: std::collections::HashMap<String, String>,
    flags: std::collections::HashSet<String>,
}

fn parse_args(args: &[String], valued: &[&str], flagged: &[&str]) -> Result<Parsed, CliErr> {
    let mut p = Parsed {
        pos: Vec::new(),
        opts: Default::default(),
        flags: Default::default(),
    };
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (name, inline) = match a.split_once('=') {
            Some((n, v)) if n.starts_with("--") => (n.to_string(), Some(v.to_string())),
            _ => (a.clone(), None),
        };
        if valued.contains(&name.as_str()) {
            let v = match inline {
                Some(v) => v,
                None => it
                    .next()
                    .ok_or_else(|| CliErr(format!("argument {name}: expected one argument"), 2))?
                    .clone(),
            };
            p.opts.insert(name, v);
        } else if flagged.contains(&name.as_str()) && inline.is_none() {
            p.flags.insert(name);
        } else if a.starts_with("--") {
            return Err(CliErr(format!("unrecognized arguments: {a}\n{USAGE}"), 2));
        } else {
            p.pos.push(a.clone());
        }
    }
    Ok(p)
}

fn int_opt(p: &Parsed, name: &str, default: i64) -> Result<i64, CliErr> {
    match p.opts.get(name) {
        None => Ok(default),
        Some(v) => v
            .trim()
            .parse::<i64>()
            .map_err(|_| CliErr(format!("argument {name}: invalid int value: '{v}'"), 2)),
    }
}

fn choice(what: &str, v: &str, choices: &[&str]) -> Result<(), CliErr> {
    if choices.contains(&v) {
        return Ok(());
    }
    let list: Vec<String> = choices.iter().map(|c| format!("'{c}'")).collect();
    Err(CliErr(
        format!(
            "argument {what}: invalid choice: '{v}' (choose from {})",
            list.join(", ")
        ),
        2,
    ))
}

/// Comandos de lectura y mantenimiento (`session`, `stats`, `lint`, `doctor`, ...): imprimen lo que imprime
/// `brain.py` y salen con su código.
fn maint(cmd: &str, args: &[String]) -> Result<u8, CliErr> {
    use cortex_index::maint as m;
    let root = args.first().ok_or(USAGE.to_string())?;
    let root = Path::new(root);
    let rest = &args[1..];
    let mut out: Vec<String> = Vec::new();
    let res =
        match cmd {
            "session" => {
                let p = parse_args(rest, &["--mode", "--session", "--by"], &[])?;
                let action = p.pos.first().ok_or_else(|| {
                    CliErr("the following arguments are required: action".into(), 2)
                })?;
                choice("action", action, &["new", "status", "close"])?;
                let mode = p.opts.get("--mode").cloned().unwrap_or("normal".into());
                choice("--mode", &mode, &["quick", "normal", "deep"])?;
                m::cmd_session(
                    root,
                    &m::SessionArgs {
                        action: action.clone(),
                        mode,
                        session: p.opts.get("--session").cloned(),
                        by: p.opts.get("--by").cloned(),
                    },
                    &mut out,
                )
            }
            "stats" => m::cmd_stats(root, &mut out),
            "affinity" => m::cmd_affinity(root, &mut out),
            "doctor" => m::doctor::cmd_doctor(root, &mut out),
            "lint" => {
                let p = parse_args(rest, &[], &["--fix", "--quiet"])?;
                m::audit::cmd_lint(
                    root,
                    &m::audit::LintArgs {
                        fix: p.flags.contains("--fix"),
                        quiet: p.flags.contains("--quiet"),
                    },
                    &mut out,
                )
            }
            "activity" => {
                let p = parse_args(rest, &["--nodes", "--note"], &["--alarm"])?;
                let event = p.pos.first().ok_or_else(|| {
                    CliErr("the following arguments are required: event".into(), 2)
                })?;
                choice("event", event, &["dreamed", "rested", "measured"])?;
                m::cmd_activity(
                    root,
                    &m::ActivityArgs {
                        event: event.clone(),
                        nodes: p.opts.get("--nodes").cloned(),
                        note: p.opts.get("--note").cloned(),
                        alarm: p.flags.contains("--alarm"),
                    },
                    &mut out,
                )
            }
            "questions" => {
                let p = parse_args(rest, &["--limit"], &[])?;
                let action = p.pos.first().ok_or_else(|| {
                    CliErr("the following arguments are required: action".into(), 2)
                })?;
                choice("action", action, &["status", "todo", "import"])?;
                m::cmd_questions(
                    root,
                    &m::QuestionsArgs {
                        action: action.clone(),
                        file: p.pos.get(1).cloned(),
                        limit: int_opt(&p, "--limit", 100)?,
                    },
                    &mut out,
                )
            }
            "ideas" => {
                let p = parse_args(rest, &["--min-count", "--limit"], &["--dry-run"])?;
                m::ideas::cmd_ideas(
                    root,
                    &m::ideas::IdeasArgs {
                        min_count: int_opt(&p, "--min-count", 4)?,
                        limit: int_opt(&p, "--limit", 5)?,
                        dry_run: p.flags.contains("--dry-run"),
                    },
                    &mut out,
                )
            }
            "externals" => {
                let p = parse_args(rest, &[], &["--clean"])?;
                m::cmd_externals(
                    root,
                    &m::ExternalsArgs {
                        clean: p.flags.contains("--clean"),
                    },
                    &mut out,
                )
            }
            "layers" => {
                let p = parse_args(rest, &["--to"], &[])?;
                let to = match p.opts.get("--to") {
                    None => None,
                    Some(_) => Some(int_opt(&p, "--to", 0)?),
                };
                m::layers::cmd_layers(root, &m::layers::LayersArgs { to }, &mut out)
            }
            other => return Err(CliErr(format!("comando desconocido: {other}\n{USAGE}"), 1)),
        };
    for line in &out {
        println!("{line}");
    }
    res.map_err(|e| CliErr(format!("✖ {}", e.msg), e.code))
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("recall") => recall(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("bench") => bench(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("read") => read(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("credit") => credit(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("learn") => learn(&args[1..]).map(|()| 0),
        Some(
            c @ ("session" | "stats" | "affinity" | "doctor" | "lint" | "activity" | "questions"
            | "ideas" | "externals" | "layers"),
        ) => maint(c, &args[1..]),
        Some("--version") | None => {
            println!("cortex {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some(other) => Err(CliErr(format!("comando desconocido: {other}\n{USAGE}"), 1)),
    };
    match res {
        Ok(code) => ExitCode::from(code),
        Err(CliErr(msg, code)) => {
            eprintln!("{msg}");
            ExitCode::from(code)
        }
    }
}
