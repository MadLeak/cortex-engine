//! `cortex`: equivalente en Rust de `brain.py` (solo lectura por ahora: `recall`).
use cortex_core::vault;
use cortex_index::score::Scorer;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "uso: cortex recall <bóveda> <consulta...> [--top N] [--host SISTEMA]";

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
    let mut words = Vec::new();
    let mut top = 5usize;
    let mut host = std::env::var("CORTEX_SYSTEM").unwrap_or_else(|_| default_host().to_string());
    let mut it = args.iter().skip(1);
    let root = args.first().ok_or(USAGE)?;
    while let Some(a) = it.next() {
        match a.as_str() {
            "--top" => top = it.next().and_then(|n| n.parse().ok()).ok_or(USAGE)?,
            "--host" => host = it.next().ok_or(USAGE)?.to_lowercase(),
            _ => words.push(a.as_str()),
        }
    }
    if words.is_empty() {
        return Err(USAGE.to_string());
    }
    let v = vault::load(Path::new(root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
    let max_layer = v
        .notes
        .values()
        .filter_map(|n| n.layer())
        .max()
        .unwrap_or(3)
        .clamp(3, 5);
    let scorer = Scorer::new(&v, &host, max_layer);
    let ranked = scorer.score(&words.join(" "), &BTreeMap::new());
    if ranked.is_empty() {
        println!("(sin resultados)");
    }
    for (s, k) in ranked.into_iter().take(top) {
        let n = &v.notes[&k];
        println!(
            "[L{}] {} — {} ({s:.3})",
            n.layer().unwrap_or(0),
            n.title,
            n.summary()
        );
    }
    Ok(())
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("recall") => recall(&args[1..]),
        Some("--version") | None => {
            println!("cortex {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Some(other) => Err(format!("comando desconocido: {other}\n{USAGE}")),
    };
    match res {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("{e}");
            ExitCode::FAILURE
        }
    }
}
