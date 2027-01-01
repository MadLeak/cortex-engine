//! `cortex`: equivalente en Rust de `brain.py` (solo lectura por ahora: `recall`).
mod hub;
mod recall_bench;
use cortex_core::vault;
use cortex_index::score::Scorer;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

const USAGE: &str = "uso: cortex recall <bóveda> <consulta...> [--mode quick|normal|deep] [--session S] [--by NOMBRE] [--no-body] [--all] [--host SISTEMA] [--no-snapshot]\n     cortex read <bóveda> <título> [--session S] [--by NOMBRE] [--cold RAZÓN] [--full]\n     cortex credit <bóveda> <título...> [--session S] [--by NOMBRE]\n     cortex learn <bóveda> --title T --summary S --up U --content C --evidence E [--type T] [--by B] [--truth current|historical] [--contradicts T] [--verify-intent I] [--verify-keywords K...] [--verify L]... [--system S...]\n     cortex session <bóveda> new|status|close [--mode quick|normal|deep] [--session S] [--by NOMBRE]\n     cortex stats|affinity|doctor <bóveda>\n     cortex stats-graph <bóveda>\n     cortex viz <bóveda> --view force|target|aggregate|ego|planet [--node T] [--seed N] [--centrality C] [--hops K] [--budget B] [--iterations I] [--dim 2|3]
     cortex bench-recall <bóveda> [--seed N] [--holdout F] [--cycles N] [--sessions N] [--reads N] [--lambda X] [--json ARCHIVO] [--md ARCHIVO]\n     cortex growth-sim --seed N --steps K [--vault V] [--controller on|off] [--pa X]\n     cortex lint <bóveda> [--fix] [--quiet]\n     cortex activity <bóveda> dreamed|rested|measured [--nodes F] [--note T] [--alarm]\n     cortex questions <bóveda> status|todo|import [archivo] [--limit N]\n     cortex ideas <bóveda> [--min-count N] [--limit N] [--dry-run]\n     cortex externals <bóveda> [--clean]\n     cortex layers <bóveda> [--to N]\n     cortex build <bóveda> [--quiet]\n     cortex precommit <bóveda>\n     cortex prepush <bóveda> <remoto> <url>\n     cortex consolidate <bóveda> [--apply]\n     cortex external <bóveda> add <título> --in BÓVEDA --note NOTA\n     cortex import-memory <bóveda> <carpeta...> [--label L] [--by B] [--commit]\n     cortex migrate <bóveda> [--dry-run] [--commit]\n     cortex new <bóveda> --layer N --title T --summary S [--type T] [--up U] [--aliases A...] [--source S] [--system S...] [--verify-intent I] [--verify-keywords K...] [--verify L]...\n     cortex link <bóveda> <origen> <destino> --type T --reason R\n     cortex unlink <bóveda> <origen> <destino>\n     cortex move <bóveda> <título> --up U\n     cortex promote <bóveda> <título>\n     cortex demote <bóveda> <título> --up U [--type T]\n     cortex rename <bóveda> <antiguo> <nuevo>\n     cortex status <bóveda> <título> provisional|seed|consolidated|obsolete\n     cortex edit <bóveda> <título> [--section S] [--text T | --append T] [--summary S]";

/// `brain.py read`: el cuerpo de un nodo dentro del presupuesto de la sesión (mismo texto, códigos y efectos).
fn read(args: &[String]) -> Result<u8, CliErr> {
    let root = args.first().ok_or_else(|| CliErr(USAGE.to_string(), 1))?;
    let p = parse_maint_args(&args[1..], &["--session", "--by", "--cold"], &["--full"])?;
    if p.pos.is_empty() {
        return Err(CliErr(
            "the following arguments are required: title".into(),
            2,
        ));
    }
    if p.pos.len() > 1 {
        return Err(CliErr(
            format!("unrecognized arguments: {}", p.pos[1..].join(" ")),
            2,
        ));
    }
    let r = cortex_index::read::run(
        Path::new(root),
        &p.pos[0],
        p.flags.contains("--full"),
        p.opts.get("--cold").map(String::as_str),
        p.opts.get("--session").map(String::as_str),
        p.opts.get("--by").map(String::as_str),
    );
    for line in &r.out {
        println!("{line}");
    }
    match r.err {
        None => Ok(0),
        Some((msg, code)) => Err(CliErr(format!("✖ {msg}"), code as u8)),
    }
}

/// Acredita notas (como `brain.py credit`: registra el uso, reescribe la memoria caliente y confirma provisionales).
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
    let settled = cortex_index::write::credit(Path::new(root), &keys, &sid)?;
    let tail = if missing.is_empty() {
        String::new()
    } else {
        format!(" · not found: {}", missing.join(", "))
    };
    println!("credited {} nodes{tail}", keys.len());
    for line in settled {
        println!("{line}");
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

/// Opción de un subcomando de escritura: cómo recoge sus valores (como `argparse`).
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// `store`: un valor.
    One,
    /// `nargs="*"`: todos los valores hasta la siguiente opción.
    Many,
    /// `action="append"`: un valor por aparición.
    Append,
}

/// Opciones y posicionales ya separados.
#[derive(Default)]
struct Parsed {
    pos: Vec<String>,
    vals: BTreeMap<String, Vec<String>>,
}

impl Parsed {
    fn one(&self, flag: &str) -> Option<String> {
        self.vals.get(flag).and_then(|v| v.first().cloned())
    }

    fn many(&self, flag: &str) -> Option<Vec<String>> {
        self.vals.get(flag).cloned()
    }
}

/// Error de uso como el de `argparse`: código 2.
fn usage_err(cmd: &str, msg: String) -> CliErr {
    CliErr(format!("cortex {cmd}: error: {msg}"), 2)
}

fn choices(list: &[&str]) -> String {
    list.iter()
        .map(|c| format!("'{c}'"))
        .collect::<Vec<_>>()
        .join(", ")
}

/// Separa opciones y posicionales (las opciones pueden ir entre ellos, y `--opción=valor` vale).
fn parse_args(
    cmd: &str,
    args: &[String],
    spec: &[(&str, Kind)],
    positionals: &[&str],
    required: &[&str],
) -> Result<Parsed, CliErr> {
    let mut out = Parsed::default();
    let mut extra: Vec<String> = Vec::new();
    let mut it = args.iter().peekable();
    while let Some(tok) = it.next() {
        if !tok.starts_with("--") || tok == "--" {
            out.pos.push(tok.clone());
            continue;
        }
        let (flag, inline) = match tok.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (tok.as_str(), None),
        };
        let Some((_, kind)) = spec.iter().find(|(f, _)| *f == flag) else {
            extra.push(tok.clone());
            continue;
        };
        let mut values: Vec<String> = inline.into_iter().collect();
        match kind {
            Kind::Many => {
                if values.is_empty() {
                    values = opt_list(&mut it);
                }
                out.vals.insert(flag.to_string(), values);
            }
            Kind::One | Kind::Append => {
                if values.is_empty() {
                    match it.next() {
                        Some(v) => values.push(v.clone()),
                        None => {
                            return Err(usage_err(
                                cmd,
                                format!("argument {flag}: expected one argument"),
                            ))
                        }
                    }
                }
                let slot = out.vals.entry(flag.to_string()).or_default();
                if *kind == Kind::One {
                    slot.clear();
                }
                slot.extend(values);
            }
        }
    }
    let missing: Vec<&str> = positionals
        .iter()
        .skip(out.pos.len())
        .copied()
        .chain(
            required
                .iter()
                .copied()
                .filter(|f| !out.vals.contains_key(*f)),
        )
        .collect();
    if !missing.is_empty() {
        return Err(usage_err(
            cmd,
            format!(
                "the following arguments are required: {}",
                missing.join(", ")
            ),
        ));
    }
    extra.extend(out.pos.iter().skip(positionals.len()).cloned());
    out.pos.truncate(positionals.len());
    if !extra.is_empty() {
        return Err(usage_err(
            cmd,
            format!("unrecognized arguments: {}", extra.join(" ")),
        ));
    }
    Ok(out)
}

/// Valida una opción con `choices=`.
fn check_choice(cmd: &str, flag: &str, value: &str, list: &[&str]) -> Result<(), CliErr> {
    if list.contains(&value) {
        return Ok(());
    }
    Err(usage_err(
        cmd,
        format!(
            "argument {flag}: invalid choice: '{value}' (choose from {})",
            choices(list)
        ),
    ))
}

/// Los subcomandos que escriben el grafo: `new`, `link`, `unlink`, `move`, `promote`, `demote`, `rename`,
/// `status` y `edit` (todos como `brain.py`, sin `--vault`: la bóveda es el primer argumento).
fn curate(cmd: &str, args: &[String]) -> Result<(), CliErr> {
    use cortex_index::curate as c;
    use cortex_index::write::VERIFY_INTENTS;
    let root = args.first().ok_or(USAGE.to_string())?;
    let rest = &args[1..];
    let root = Path::new(root);
    let msg = match cmd {
        "new" => {
            let p = parse_args(
                cmd,
                rest,
                &[
                    ("--layer", Kind::One),
                    ("--type", Kind::One),
                    ("--up", Kind::One),
                    ("--title", Kind::One),
                    ("--summary", Kind::One),
                    ("--aliases", Kind::Many),
                    ("--source", Kind::One),
                    ("--system", Kind::Many),
                    ("--verify-intent", Kind::One),
                    ("--verify-keywords", Kind::Many),
                    ("--verify", Kind::Append),
                ],
                &[],
                &["--layer", "--title", "--summary"],
            )?;
            let layer_raw = p.one("--layer").unwrap_or_default();
            let layer: i64 = layer_raw.trim().parse().map_err(|_| {
                usage_err(
                    cmd,
                    format!("argument --layer: invalid int value: '{layer_raw}'"),
                )
            })?;
            if !(1..=5).contains(&layer) {
                return Err(usage_err(
                    cmd,
                    format!(
                        "argument --layer: invalid choice: {layer} (choose from 1, 2, 3, 4, 5)"
                    ),
                ));
            }
            if let Some(i) = p.one("--verify-intent") {
                check_choice(cmd, "--verify-intent", &i, &VERIFY_INTENTS)?;
            }
            c::new(
                root,
                &c::NewArgs {
                    layer,
                    typ: p.one("--type"),
                    up: p.one("--up"),
                    title: p.one("--title").unwrap_or_default(),
                    summary: p.one("--summary").unwrap_or_default(),
                    aliases: p.many("--aliases"),
                    source: p.one("--source"),
                    system: p.many("--system"),
                    verify_intent: p.one("--verify-intent"),
                    verify_keywords: p.many("--verify-keywords"),
                    verify: p.many("--verify"),
                },
            )
        }
        "link" => {
            let p = parse_args(
                cmd,
                rest,
                &[("--type", Kind::One), ("--reason", Kind::One)],
                &["source", "target"],
                &["--type", "--reason"],
            )?;
            let typ = p.one("--type").unwrap_or_default();
            check_choice(cmd, "--type", &typ, &c::SYNAPSES)?;
            c::link(
                root,
                &c::LinkArgs {
                    source: p.pos[0].clone(),
                    target: p.pos[1].clone(),
                    typ,
                    reason: p.one("--reason").unwrap_or_default(),
                },
            )
        }
        "unlink" => {
            let p = parse_args(cmd, rest, &[], &["source", "target"], &[])?;
            c::unlink(root, &p.pos[0], &p.pos[1])
        }
        "move" => {
            let p = parse_args(cmd, rest, &[("--up", Kind::One)], &["title"], &["--up"])?;
            c::move_node(root, &p.pos[0], &p.one("--up").unwrap_or_default())
        }
        "promote" => {
            let p = parse_args(cmd, rest, &[], &["title"], &[])?;
            c::promote(root, &p.pos[0])
        }
        "demote" => {
            let p = parse_args(
                cmd,
                rest,
                &[("--up", Kind::One), ("--type", Kind::One)],
                &["title"],
                &["--up"],
            )?;
            c::demote(
                root,
                &p.pos[0],
                &p.one("--up").unwrap_or_default(),
                p.one("--type").as_deref(),
            )
        }
        "rename" => {
            let p = parse_args(cmd, rest, &[], &["old", "new"], &[])?;
            c::rename(root, &p.pos[0], &p.pos[1])
        }
        "status" => {
            let p = parse_args(cmd, rest, &[], &["title", "status"], &[])?;
            check_choice(cmd, "status", &p.pos[1], &c::STATUSES)?;
            c::status(root, &p.pos[0], &p.pos[1])
        }
        "edit" => {
            let p = parse_args(
                cmd,
                rest,
                &[
                    ("--section", Kind::One),
                    ("--text", Kind::One),
                    ("--append", Kind::One),
                    ("--summary", Kind::One),
                ],
                &["title"],
                &[],
            )?;
            c::edit(
                root,
                &c::EditArgs {
                    title: p.pos[0].clone(),
                    section: p.one("--section"),
                    text: p.one("--text"),
                    append: p.one("--append"),
                    summary: p.one("--summary"),
                },
            )
        }
        other => return Err(CliErr(format!("comando desconocido: {other}"), 1)),
    };
    match msg {
        Ok(m) => {
            println!("{m}");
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
            "--all" => opts.all = true,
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
struct MaintArgs {
    pos: Vec<String>,
    opts: std::collections::HashMap<String, String>,
    flags: std::collections::HashSet<String>,
}

fn parse_maint_args(
    args: &[String],
    valued: &[&str],
    flagged: &[&str],
) -> Result<MaintArgs, CliErr> {
    let mut p = MaintArgs {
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

fn int_opt(p: &MaintArgs, name: &str, default: i64) -> Result<i64, CliErr> {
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
                let p = parse_maint_args(rest, &["--mode", "--session", "--by"], &[])?;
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
                let p = parse_maint_args(rest, &[], &["--fix", "--quiet"])?;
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
                let p = parse_maint_args(rest, &["--nodes", "--note"], &["--alarm"])?;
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
                let p = parse_maint_args(rest, &["--limit"], &[])?;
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
                let p = parse_maint_args(rest, &["--min-count", "--limit"], &["--dry-run"])?;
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
                let p = parse_maint_args(rest, &[], &["--clean"])?;
                m::cmd_externals(
                    root,
                    &m::ExternalsArgs {
                        clean: p.flags.contains("--clean"),
                    },
                    &mut out,
                )
            }
            "layers" => {
                let p = parse_maint_args(rest, &["--to"], &[])?;
                let to = match p.opts.get("--to") {
                    None => None,
                    Some(_) => Some(int_opt(&p, "--to", 0)?),
                };
                m::layers::cmd_layers(root, &m::layers::LayersArgs { to }, &mut out)
            }
            "build" => {
                let p = parse_maint_args(rest, &[], &["--quiet"])?;
                cortex_index::build::cmd_build(
                    root,
                    &cortex_index::build::BuildArgs {
                        quiet: p.flags.contains("--quiet"),
                    },
                    &mut out,
                )
            }
            "precommit" => {
                parse_maint_args(rest, &[], &[])?;
                cortex_index::build::cmd_precommit(root, &mut out)
            }
            "prepush" => {
                let p = parse_maint_args(rest, &[], &[])?;
                let missing: Vec<&str> = ["remote", "url"].into_iter().skip(p.pos.len()).collect();
                if !missing.is_empty() {
                    return Err(CliErr(
                        format!(
                            "the following arguments are required: {}",
                            missing.join(", ")
                        ),
                        2,
                    ));
                }
                cortex_index::build::cmd_prepush(
                    &cortex_index::build::PrepushArgs {
                        remote: p.pos[0].clone(),
                        url: p.pos[1].clone(),
                    },
                    &mut out,
                )
            }
            "consolidate" => {
                let p = parse_maint_args(rest, &[], &["--apply"])?;
                cortex_index::consolidate::cmd_consolidate(
                    root,
                    &cortex_index::consolidate::ConsolidateArgs {
                        apply: p.flags.contains("--apply"),
                    },
                    &mut out,
                )
            }
            "external" => {
                let p = parse_maint_args(rest, &["--in", "--note"], &[])?;
                let mut missing: Vec<&str> =
                    ["action", "title"].into_iter().skip(p.pos.len()).collect();
                missing.extend(
                    ["--in", "--note"]
                        .into_iter()
                        .filter(|f| !p.opts.contains_key(*f)),
                );
                if !missing.is_empty() {
                    return Err(CliErr(
                        format!(
                            "the following arguments are required: {}",
                            missing.join(", ")
                        ),
                        2,
                    ));
                }
                choice("action", &p.pos[0], &["add"])?;
                cortex_index::consolidate::cmd_external_add(
                    root,
                    &cortex_index::consolidate::ExternalAddArgs {
                        title: p.pos[1].clone(),
                        in_vault: p.opts["--in"].clone(),
                        note: p.opts["--note"].clone(),
                    },
                    &mut out,
                )
            }
            "import-memory" => {
                let p = parse_maint_args(rest, &["--label", "--by"], &["--commit"])?;
                if p.pos.is_empty() {
                    return Err(CliErr(
                        "the following arguments are required: folders".into(),
                        2,
                    ));
                }
                cortex_index::memory::cmd_import_memory(
                    root,
                    &cortex_index::memory::ImportArgs {
                        folders: p.pos.clone(),
                        label: p.opts.get("--label").cloned(),
                        by: p.opts.get("--by").cloned(),
                        commit: p.flags.contains("--commit"),
                    },
                    &mut out,
                )
            }
            "migrate" => {
                let p = parse_maint_args(rest, &[], &["--dry-run", "--commit"])?;
                cortex_index::migrate::cmd_migrate(
                    root,
                    &cortex_index::migrate::MigrateArgs {
                        dry_run: p.flags.contains("--dry-run"),
                        commit: p.flags.contains("--commit"),
                    },
                    &mut out,
                )
            }
            other => return Err(CliErr(format!("comando desconocido: {other}\n{USAGE}"), 1)),
        };
    for line in &out {
        println!("{line}");
    }
    res.map_err(|e| CliErr(format!("✖ {}", e.msg), e.code))
}

/// Estadística del grafo de enlaces: comunidades, PageRank desde la primera nota y betweenness.
fn stats_graph(args: &[String]) -> Result<(), String> {
    use cortex_stats::betweenness::{betweenness, BetweennessConfig};
    use cortex_stats::community::{communities, CommunityConfig};
    use cortex_stats::pagerank::{personalized_pagerank, top_k, PprConfig};
    let root = args.first().ok_or(USAGE)?;
    let v = vault::load(Path::new(root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
    let (titles, g) = cortex_graph::vault_graph(&v);
    if titles.is_empty() {
        return Err(format!("la bóveda {root} no tiene notas"));
    }
    let edges = cortex_graph::degree_stats(&g).edges;
    let comm = communities(&g, &CommunityConfig::default()).ok_or("comunidades desactivadas")?;
    println!("notes={} links={}", titles.len(), edges);
    println!("communities={} Q={:.4}", comm.count, comm.modularity);
    let ppr =
        personalized_pagerank(&g, &[0], &PprConfig::default()).ok_or("pagerank desactivado")?;
    println!("pagerank from \"{}\":", titles[0]);
    for i in top_k(&ppr.p, 5) {
        println!("  {:.6}  {}", ppr.p[i], titles[i]);
    }
    let bc = betweenness(&g, &BetweennessConfig::default());
    println!("betweenness:");
    for i in top_k(&bc, 5) {
        println!("  {:.4}  {}", bc[i], titles[i]);
    }
    Ok(())
}

/// Datos del panel (cortex-viz): JSON versionado y determinista por semilla.
fn viz(args: &[String]) -> Result<(), String> {
    use cortex_viz::{Options, View};
    let mut opts = Options::default();
    let mut view = View::Force;
    let mut roots: Vec<&String> = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or(format!("falta el valor de {name}"))
        };
        let num = |name: &str, v: String| {
            v.parse::<u64>()
                .map_err(|_| format!("{name} no es un entero"))
        };
        match a.as_str() {
            "--view" => {
                let v = val("--view")?;
                view = View::parse(&v).ok_or(format!(
                    "--view: force|target|aggregate|ego|planet|constellation, no {v}"
                ))?;
            }
            "--centrality" => {
                let v = val("--centrality")?;
                opts.centrality = cortex_viz::Centrality::parse(&v).ok_or(format!(
                    "--centrality: degree|strength|pagerank|betweenness|coreness, no {v}"
                ))?;
            }
            "--node" => opts.node = Some(val("--node")?),
            "--seed" => opts.seed = num("--seed", val("--seed")?)?,
            "--hops" => opts.hops = num("--hops", val("--hops")?)? as usize,
            "--budget" => opts.budget = num("--budget", val("--budget")?)? as usize,
            "--iterations" => opts.iterations = num("--iterations", val("--iterations")?)? as usize,
            "--dim" => {
                opts.dim = match val("--dim")?.as_str() {
                    "2" => 2,
                    "3" => 3,
                    d => return Err(format!("--dim: 2|3, no {d}")),
                }
            }
            o if o.starts_with("--") => return Err(format!("argumento desconocido: {o}\n{USAGE}")),
            _ => roots.push(a),
        }
    }
    let load = |root: &String| -> Result<cortex_viz::VizInput, String> {
        let v = vault::load(Path::new(root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
        Ok(cortex_viz::VizInput::from_vault(Path::new(root), &v))
    };
    if view == View::Constellation {
        if roots.is_empty() {
            return Err(USAGE.to_string());
        }
        let inputs = roots
            .iter()
            .map(|r| load(r))
            .collect::<Result<Vec<_>, _>>()?;
        let planets: Vec<cortex_viz::Planet> = roots
            .iter()
            .zip(&inputs)
            .map(|(r, inp)| cortex_viz::Planet {
                name: Path::new(r.as_str())
                    .file_name()
                    .map_or(r.to_string(), |n| n.to_string_lossy().into_owned()),
                inp,
            })
            .collect();
        print!("{}", cortex_viz::render_constellation(&planets, &opts));
        return Ok(());
    }
    let root = roots.first().ok_or(USAGE)?;
    if roots.len() > 1 {
        return Err(format!("{} acepta una sola bóveda\n{USAGE}", view.name()));
    }
    let inp = load(root)?;
    print!("{}", cortex_viz::render(&inp, view, &opts)?);
    Ok(())
}

/// Simulador de crecimiento orgánico (cortex-growth): salida determinista por semilla.
fn growth_sim(args: &[String]) -> Result<(), String> {
    let (mut seed, mut steps, mut vault) = (0u64, 100usize, None);
    let (mut controller, mut pa) = (true, 1.0f64);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut val = |name: &str| {
            it.next()
                .cloned()
                .ok_or(format!("falta el valor de {name}"))
        };
        match a.as_str() {
            "--seed" => {
                seed = val("--seed")?
                    .parse()
                    .map_err(|_| "--seed no es un entero")?
            }
            "--steps" => {
                steps = val("--steps")?
                    .parse()
                    .map_err(|_| "--steps no es un entero")?
            }
            "--vault" => vault = Some(val("--vault")?),
            "--pa" => pa = val("--pa")?.parse().map_err(|_| "--pa no es un número")?,
            "--controller" => match val("--controller")?.as_str() {
                "on" => controller = true,
                "off" => controller = false,
                o => return Err(format!("--controller: on|off, no {o}")),
            },
            o => return Err(format!("argumento desconocido: {o}\n{USAGE}")),
        }
    }
    let mut p = cortex_growth::sim::SimParams::new(seed, steps);
    p.controller = controller;
    p.pa = pa;
    if let Some(root) = vault {
        let v =
            vault::load(Path::new(&root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
        let (titles, g) = cortex_graph::vault_graph(&v);
        if titles.is_empty() {
            return Err(format!("la bóveda {root} no tiene notas"));
        }
        let mut edges = Vec::new();
        for u in 0..titles.len() {
            for &t in cortex_graph::Graph::neighbors(&g, cortex_core::NodeId(u as u32)) {
                let w = t.0 as usize;
                if u != w {
                    edges.push((u.min(w), u.max(w)));
                }
            }
        }
        edges.sort_unstable();
        edges.dedup();
        p.initial = Some((titles.len(), edges));
    }
    print!("{}", cortex_growth::sim::run(&p).render());
    Ok(())
}

fn packs_cmd(args: &[String]) -> Result<u8, CliErr> {
    let engine = std::env::var("CORTEX_ENGINE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/opt/cortex"));
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(CliErr(
            "usage: cortex packs <list|install|status|update|seal> ...".into(),
            2,
        ));
    };
    let rest = &args[1..];
    match sub {
        "list" => {
            for p in cortex_index::packs::load_packs(&engine).values() {
                let s = if p.starter { " (starter)" } else { "" };
                println!("{:<14} {:<8} {}{s}", p.name, p.version, p.summary);
            }
            Ok(0)
        }
        "status" => {
            let Some(v) = rest.first() else {
                return Err(CliErr("usage: cortex packs status <vault>".into(), 2));
            };
            let lines = cortex_index::packs::status(&engine, Path::new(v))
                .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            Ok(0)
        }
        "install" => {
            if rest.len() < 2 {
                return Err(CliErr(
                    "usage: cortex packs install <vault> <pack>...".into(),
                    2,
                ));
            }
            let root = Path::new(&rest[0]);
            let lines = cortex_index::packs::install(&engine, root, &rest[1..])
                .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            let mut b = Vec::new();
            let _ = cortex_index::build::cmd_build(
                root,
                &cortex_index::build::BuildArgs { quiet: true },
                &mut b,
            );
            Ok(0)
        }
        "update" => {
            let dry_run = rest.iter().any(|x| x == "--dry-run");
            let pos: Vec<String> = rest.iter().filter(|x| *x != "--dry-run").cloned().collect();
            let Some(v) = pos.first() else {
                return Err(CliErr(
                    "usage: cortex packs update <vault> [<pack>...] [--dry-run]".into(),
                    2,
                ));
            };
            let root = Path::new(v);
            let lines = cortex_index::packs::update(&engine, root, &pos[1..], dry_run)
                .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            if !dry_run {
                let mut b = Vec::new();
                let _ = cortex_index::build::cmd_build(
                    root,
                    &cortex_index::build::BuildArgs { quiet: true },
                    &mut b,
                );
            }
            Ok(0)
        }
        "seal" => {
            if rest.len() < 2 {
                return Err(CliErr("usage: cortex packs seal <vault> <path>".into(), 2));
            }
            let root = Path::new(&rest[0]);
            let lines = cortex_index::packs::seal(root, &rest[1])
                .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            Ok(0)
        }
        other => Err(CliErr(format!("unknown packs command: {other}"), 2)),
    }
}

fn skills_cmd(args: &[String]) -> Result<u8, CliErr> {
    let engine = std::env::var("CORTEX_ENGINE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/opt/cortex"));
    let Some(sub) = args.first().map(String::as_str) else {
        return Err(CliErr(
            "usage: cortex skills <list|check|build|export> ...".into(),
            2,
        ));
    };
    let rest = &args[1..];
    match sub {
        "list" => {
            let Some(v) = rest.first() else {
                return Err(CliErr("usage: cortex skills list <vault>".into(), 2));
            };
            let lines = cortex_index::skills::listing(Path::new(v))
                .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            Ok(0)
        }
        "check" => {
            let Some(v) = rest.first() else {
                return Err(CliErr(
                    "usage: cortex skills check <vault> [<skill>]".into(),
                    2,
                ));
            };
            let (ok, lines) =
                cortex_index::skills::check(Path::new(v), rest.get(1).map(String::as_str))
                    .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            Ok(u8::from(!ok))
        }
        "build" | "export" => {
            let mut target = None::<String>;
            let mut out_dir = None::<String>;
            let mut split = false;
            let mut dry_run = false;
            let mut pos = Vec::new();
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--target" => {
                        target = rest.get(i + 1).cloned();
                        i += 2;
                    }
                    "--out" => {
                        out_dir = rest.get(i + 1).cloned();
                        i += 2;
                    }
                    "--split" => {
                        split = true;
                        i += 1;
                    }
                    "--dry-run" => {
                        dry_run = true;
                        i += 1;
                    }
                    other => {
                        pos.push(other.to_string());
                        i += 1;
                    }
                }
            }
            let (Some(target), Some(out_dir)) = (target, out_dir) else {
                return Err(CliErr("--target and --out are required".into(), 2));
            };
            let lines = if sub == "export" {
                let Some(pack) = pos.first() else {
                    return Err(CliErr(
                        "usage: cortex skills export <pack> --target T --out DIR".into(),
                        2,
                    ));
                };
                cortex_index::skills::export(
                    &engine,
                    pack,
                    &target,
                    Path::new(&out_dir),
                    split,
                    dry_run,
                )
            } else {
                if pos.len() < 2 {
                    return Err(CliErr(
                        "usage: cortex skills build <vault> <skill> --target T --out DIR".into(),
                        2,
                    ));
                }
                cortex_index::skills::build(
                    Path::new(&pos[0]),
                    &pos[1],
                    &target,
                    Path::new(&out_dir),
                    split,
                    dry_run,
                )
            }
            .map_err(|e| CliErr(format!("✖ {}", e.msg), 1))?;
            println!("{}", lines.join("\n"));
            Ok(0)
        }
        other => Err(CliErr(format!("unknown skills command: {other}"), 2)),
    }
}

fn new_vault_cmd(args: &[String]) -> Result<u8, CliErr> {
    let engine = std::env::var("CORTEX_ENGINE")
        .map(PathBuf::from)
        .unwrap_or_else(|_| PathBuf::from("/opt/cortex"));
    let Some(dest) = args.first() else {
        return Err(CliErr("usage: cortex new-vault <dest> [--name NAME] [--agent A] [--owner O] [--learner L] [--from DIR] [--no-git] [--no-packs]".into(), 2));
    };
    let mut a = cortex_index::new_vault::NewVaultArgs {
        dest: PathBuf::from(dest),
        ..Default::default()
    };
    let mut i = 1;
    while i < args.len() {
        match args[i].as_str() {
            "--name" => {
                a.name = args.get(i + 1).cloned();
                i += 2;
            }
            "--agent" => {
                if let Some(v) = args.get(i + 1) {
                    a.agent = v.clone();
                }
                i += 2;
            }
            "--owner" => {
                if let Some(v) = args.get(i + 1) {
                    a.owner = v.clone();
                }
                i += 2;
            }
            "--curator" => {
                if let Some(v) = args.get(i + 1) {
                    a.curator = v.clone();
                }
                i += 2;
            }
            "--learner" => {
                a.learner = args.get(i + 1).cloned();
                i += 2;
            }
            "--from" => {
                a.from = args.get(i + 1).map(PathBuf::from);
                i += 2;
            }
            "--git-name" => {
                a.git_name = args.get(i + 1).cloned();
                i += 2;
            }
            "--git-email" => {
                a.git_email = args.get(i + 1).cloned();
                i += 2;
            }
            "--no-git" => {
                a.no_git = true;
                i += 1;
            }
            "--no-packs" => {
                a.no_packs = true;
                i += 1;
            }
            "--sibling" => {
                if let Some(item) = args.get(i + 1) {
                    if let Some((k, v)) = item.split_once('=') {
                        a.siblings.push((k.into(), v.into()));
                    }
                }
                i += 2;
            }
            other => return Err(CliErr(format!("unknown option: {other}"), 2)),
        }
    }
    let log = cortex_index::new_vault::create_vault(&engine, &a).map_err(|e| CliErr(e.msg, 1))?;
    println!("{log}");
    Ok(0)
}

fn main() -> ExitCode {
    cortex_mcp::gitcommit::use_image_hooks();
    let args: Vec<String> = std::env::args().skip(1).collect();
    ExitCode::from(dispatch(&args))
}

/// One command of this program, reported and turned into its exit code.
fn dispatch(args: &[String]) -> u8 {
    let res = match args.first().map(String::as_str) {
        Some("hub") => hub::run(&args[1..], dispatch).map_err(CliErr::from),
        Some("packs") => packs_cmd(&args[1..]),
        Some("skills") => skills_cmd(&args[1..]),
        Some("new-vault") => new_vault_cmd(&args[1..]),
        Some("recall") => recall(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("bench") => bench(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("read") => read(&args[1..]),
        Some("stats-graph") => stats_graph(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("viz") => viz(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("bench-recall") => recall_bench::cli(&args[1..], USAGE)
            .map(|()| 0)
            .map_err(CliErr::from),
        Some("growth-sim") => growth_sim(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("credit") => credit(&args[1..]).map(|()| 0).map_err(CliErr::from),
        Some("learn") => learn(&args[1..]).map(|()| 0),
        Some(
            c @ ("session" | "stats" | "affinity" | "doctor" | "lint" | "activity" | "questions"
            | "ideas" | "externals" | "layers" | "build" | "precommit" | "prepush"
            | "consolidate" | "external" | "import-memory" | "migrate"),
        ) => maint(c, &args[1..]),
        Some(
            cmd @ ("new" | "link" | "unlink" | "move" | "promote" | "demote" | "rename" | "status"
            | "edit"),
        ) => curate(cmd, &args[1..]).map(|()| 0),
        Some("--version") | None => {
            println!("cortex {}", env!("CARGO_PKG_VERSION"));
            Ok(0)
        }
        Some(other) => Err(CliErr(format!("comando desconocido: {other}\n{USAGE}"), 1)),
    };
    match res {
        Ok(code) => code,
        Err(CliErr(msg, code)) => {
            eprintln!("{msg}");
            code
        }
    }
}
