//! `cortex`: equivalente en Rust de `brain.py` (solo lectura por ahora: `recall`).
use cortex_core::vault;
use cortex_index::score::Scorer;
use std::collections::BTreeMap;
use std::path::Path;
use std::process::ExitCode;

const USAGE: &str = "uso: cortex recall <bóveda> <consulta...> [--top N] [--host SISTEMA]\n     cortex read <bóveda> <título>";

/// Imprime una nota: ruta, capa, resumen y cuerpo.
fn read(args: &[String]) -> Result<(), String> {
    let (root, title) = (
        args.first().ok_or(USAGE)?,
        args.get(1..).filter(|t| !t.is_empty()).ok_or(USAGE)?,
    );
    let v = vault::load(Path::new(root)).map_err(|e| format!("no se pudo leer {root}: {e}"))?;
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
    let scorer = Scorer::new(&v, Path::new(root), &host, max_layer);
    let weights =
        cortex_index::usage::load_weights(&v, Path::new(root), cortex_index::usage::now_local());
    let ranked = scorer.score(&words.join(" "), &weights);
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

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let res = match args.first().map(String::as_str) {
        Some("recall") => recall(&args[1..]),
        Some("bench") => bench(&args[1..]),
        Some("read") => read(&args[1..]),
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
