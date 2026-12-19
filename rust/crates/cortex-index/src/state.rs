//! Archivos de estado de la bóveda (`_brain/state/`) compartidos con Python: escritura atómica, cerrojo,
//! registro de eventos (`usage.jsonl`) y sesiones (puerto de `write_atomic`, `Lock`, `Telemetry.record`,
//! `Sessions` y `auto_credit` de brain_core.py).
use crate::score::weight_key;
use chrono::Timelike;
use cortex_core::vault::Vault;
use serde_json::{Map, Value};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Segundos de inactividad tras los que la sesión automática se renueva (`AUTO_IDLE`).
pub const AUTO_IDLE: u64 = 1800;
/// Un cerrojo más viejo que esto se considera huérfano (`LOCK_STALE_SECONDS`).
pub const STALE_LOCK_SECS: u64 = 120;

/// Parámetros de un modo de consulta (`MODES`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mode {
    pub top: u32,
    pub expand: u32,
    pub neighbors: u32,
    pub hops: u32,
    pub bodies: u32,
    pub session_bodies: u32,
    pub queries: u32,
    pub lines: u32,
    pub chars: u32,
}

/// Modo por nombre: `quick`, `normal` o `deep`.
pub fn mode(name: &str) -> Option<Mode> {
    let m = |v: [u32; 9]| {
        Some(Mode {
            top: v[0],
            expand: v[1],
            neighbors: v[2],
            hops: v[3],
            bodies: v[4],
            session_bodies: v[5],
            queries: v[6],
            lines: v[7],
            chars: v[8],
        })
    };
    match name {
        "quick" => m([5, 0, 0, 0, 1, 8, 8, 8, 900]),
        "normal" => m([8, 3, 3, 1, 5, 20, 10, 20, 900]),
        "deep" => m([15, 6, 4, 2, 12, 40, 15, 45, 4000]),
        _ => None,
    }
}

fn unix_now() -> f64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs_f64())
        .unwrap_or(0.0)
}

/// Bytes pseudoaleatorios (xorshift sembrado con hora, pid, contador y una dirección de pila).
fn random_u64() -> u64 {
    static COUNTER: AtomicU64 = AtomicU64::new(0x9E37_79B9_7F4A_7C15);
    let probe = 0u8;
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos() as u64)
        .unwrap_or(1);
    let c = COUNTER.fetch_add(0x2545_F491_4F6C_DD1D, Ordering::Relaxed);
    let mut x = nanos ^ c ^ ((std::process::id() as u64) << 32) ^ (&probe as *const u8 as u64);
    for _ in 0..3 {
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
    }
    x | 1
}

/// `os.urandom(n).hex()` para `n` de 1 a 8.
pub fn random_hex(n: usize) -> String {
    let bytes = random_u64().to_le_bytes();
    bytes[..n.min(8)]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// Hora local ingenua actual sin fracción (`now()` de Python). Si la variable `CORTEX_FAKE_NOW` trae un
/// `AAAA-MM-DDTHH:MM:SS`, devuelve ese instante: reloj inyectado que usan SOLO las pruebas (golden), y solo si
/// el crate se compiló con la característica `test-clock` (o en sus pruebas); en cualquier otra compilación la
/// variable se ignora.
pub fn now_naive() -> chrono::NaiveDateTime {
    #[cfg(any(test, feature = "test-clock"))]
    if let Ok(fake) = std::env::var("CORTEX_FAKE_NOW") {
        if let Ok(t) = chrono::NaiveDateTime::parse_from_str(fake.trim(), "%Y-%m-%dT%H:%M:%S") {
            return t;
        }
    }
    chrono::Local::now()
        .naive_local()
        .with_nanosecond(0)
        .unwrap_or_default()
}

/// `now().isoformat()` de Python: hora local ingenua, con segundos y sin fracción.
pub fn now_iso() -> String {
    now_naive().format("%Y-%m-%dT%H:%M:%S").to_string()
}

/// Carpeta de estado de una bóveda.
pub fn state_dir(root: &Path) -> PathBuf {
    root.join("_brain").join("state")
}

/// `read_state_text`: un archivo de registro entero; los bytes que no son UTF-8 se reemplazan (quien lo lee salta las
/// líneas que no entiende) y un archivo que no está es texto vacío.
pub fn read_state_text(path: &Path) -> String {
    String::from_utf8_lossy(&fs::read(path).unwrap_or_default()).into_owned()
}

/// Serializa como `json.dumps` de Python (separadores `, ` y `: `, sin escapar no ASCII).
pub fn dumps(v: &Value) -> String {
    match v {
        Value::Array(a) => format!("[{}]", a.iter().map(dumps).collect::<Vec<_>>().join(", ")),
        Value::Object(o) => format!(
            "{{{}}}",
            o.iter()
                .map(|(k, v)| format!("{}: {}", Value::String(k.clone()), dumps(v)))
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => other.to_string(),
    }
}

/// `text` con los saltos de la plataforma, como los deja `Path.write_text(text, encoding="utf-8")` de Python (sin
/// `newline=`): CRLF en Windows y LF en el resto. Solo las notas que Python escribe así (las capturas de `_inbox`
/// de `learn`, `ideas` e `import-memory`) lo usan; el estado y las notas del grafo van siempre en LF.
pub fn platform_newlines(text: &str) -> String {
    newlines_for(text, cfg!(windows))
}

fn newlines_for(text: &str, crlf: bool) -> String {
    if crlf {
        text.replace('\n', "\r\n")
    } else {
        text.to_string()
    }
}

#[cfg(test)]
mod newline_tests {
    use super::newlines_for;

    #[test]
    fn inbox_newlines_follow_the_platform() {
        assert_eq!(newlines_for("a\nb\n", true), "a\r\nb\r\n");
        assert_eq!(newlines_for("a\nb\n", false), "a\nb\n");
        assert_eq!(super::platform_newlines("x"), "x");
    }
}

/// Escribe `text` (saltos LF) en un temporal único de la misma carpeta y lo mueve sobre `path`.
pub fn write_atomic(path: &Path, text: &str) -> io::Result<()> {
    write_swap(path, text, false)
}

/// Como `write_atomic`, y además fuerza los bytes a disco antes del cambio: un corte de luz no deja un archivo vacío
/// con el nombre final. Para notas y configuración; las cachés no lo necesitan, se rehacen.
pub fn write_durable(path: &Path, text: &str) -> io::Result<()> {
    write_swap(path, text, true)
}

fn write_swap(path: &Path, text: &str, durable: bool) -> io::Result<()> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", random_hex(2)));
    let write = |p: &Path| -> io::Result<()> {
        let mut f = fs::File::create(p)?;
        f.write_all(text.as_bytes())?;
        if durable {
            f.sync_all()?;
        }
        Ok(())
    };
    if let Err(e) = write(&tmp) {
        if e.kind() != io::ErrorKind::NotFound {
            return Err(e);
        }
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        write(&tmp)?;
    }
    replace_retry(&tmp, path)
}

/// `replace_retry` de un temporal: si el cambio falla, lo borra.
fn replace_retry(src: &Path, dest: &Path) -> io::Result<()> {
    rename_retry(src, dest).inspect_err(|_| {
        let _ = fs::remove_file(src);
    })
}

/// `fs::rename` que en Windows reintenta unos milisegundos si el destino está abierto.
fn rename_retry(src: &Path, dest: &Path) -> io::Result<()> {
    let mut attempt = 0u64;
    loop {
        match fs::rename(src, dest) {
            Err(e)
                if cfg!(windows) && e.kind() == io::ErrorKind::PermissionDenied && attempt < 39 =>
            {
                attempt += 1;
                std::thread::sleep(Duration::from_millis(5 * attempt));
            }
            r => return r,
        }
    }
}

/// `replace_together`: varios cambios de nombre que hacen uno solo (una nota y su carpeta de detalles). Si uno falla,
/// los ya hechos se deshacen: un cambio rechazado nunca separa una nota de sus detalles.
pub fn replace_together(steps: &[(PathBuf, PathBuf)]) -> io::Result<()> {
    for (i, (src, dest)) in steps.iter().enumerate() {
        if let Err(e) = rename_retry(src, dest) {
            for (src, dest) in steps[..i].iter().rev() {
                let _ = fs::rename(dest, src);
            }
            return Err(e);
        }
    }
    Ok(())
}

/// Cerrojo entre procesos: archivo `.lock` creado en exclusiva con el testigo de su dueño. Al soltarlo solo se borra
/// el propio: quien fue tan lento que le rompieron el cerrojo no borra el de quien lo relevó. Romper uno huérfano es
/// un cambio de nombre, que solo uno de los que esperan consigue.
#[derive(Debug)]
pub struct Lock {
    path: PathBuf,
    token: String,
}

impl Lock {
    /// 100 intentos cada 100 ms; un cerrojo de más de `STALE_LOCK_SECS` se rompe como huérfano.
    pub fn acquire(path: &Path) -> Result<Lock, String> {
        Lock::acquire_with(path, 100, Duration::from_millis(100), STALE_LOCK_SECS)
    }

    pub fn acquire_with(
        path: &Path,
        tries: u32,
        wait: Duration,
        stale_secs: u64,
    ) -> Result<Lock, String> {
        let token = format!("{}-{}", std::process::id(), random_hex(6));
        for _ in 0..tries {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(path)
            {
                Ok(mut f) => {
                    if let Err(e) = f.write_all(token.as_bytes()) {
                        drop(f);
                        let _ = fs::remove_file(path);
                        return Err(format!("could not write the lock: {e}"));
                    }
                    return Ok(Lock {
                        path: path.to_path_buf(),
                        token,
                    });
                }
                Err(e) if e.kind() == io::ErrorKind::NotFound => {
                    if let Some(parent) = path.parent() {
                        let _ = fs::create_dir_all(parent);
                    }
                }
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        || e.kind() == io::ErrorKind::PermissionDenied =>
                {
                    let age = fs::metadata(path)
                        .and_then(|m| m.modified())
                        .map(|t| SystemTime::now().duration_since(t).unwrap_or_default());
                    match age {
                        Ok(a) if a.as_secs_f64() > stale_secs as f64 => {
                            let name = path.file_name().unwrap_or_default().to_string_lossy();
                            let broken = path.with_file_name(format!("{name}.{token}.broken"));
                            if fs::rename(path, &broken).is_ok() {
                                let _ = fs::remove_file(&broken);
                            } else {
                                std::thread::sleep(wait);
                            }
                        }
                        Ok(_) => std::thread::sleep(wait),
                        Err(_) => {}
                    }
                }
                Err(e) => return Err(format!("could not create the lock: {e}")),
            }
        }
        Err("could not acquire the vault lock (another session writing?)".to_string())
    }

    /// Cerrojo de la bóveda (`state/.lock`).
    pub fn vault(root: &Path) -> Result<Lock, String> {
        Lock::acquire(&state_dir(root).join(".lock"))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        if fs::read(&self.path).is_ok_and(|b| b == self.token.as_bytes()) {
            let _ = fs::remove_file(&self.path);
        }
    }
}

/// `Telemetry.record` sin consulta.
pub fn record(
    root: &Path,
    event: &str,
    keys: &[String],
    session: Option<&str>,
    group: Option<&str>,
    extra: &Map<String, Value>,
) -> Result<(), String> {
    record_q(root, event, keys, session, group, extra, None)
}

/// `Telemetry.record`: una línea JSON por clave en `state/usage.jsonl`, bajo el cerrojo, y la señal del panel
/// (`log_activity`: `state/activity.js`, con la consulta de un recall si la hay). Python registra con la bóveda
/// cargada ANTES de la operación, así que un nodo recién plantado (`planted`) aún no tiene señal.
pub fn record_q(
    root: &Path,
    event: &str,
    keys: &[String],
    session: Option<&str>,
    group: Option<&str>,
    extra: &Map<String, Value>,
    query: Option<&str>,
) -> Result<(), String> {
    if keys.is_empty() && query.is_none() {
        return Ok(());
    }
    let t = Value::String(now_iso());
    let mut out = String::new();
    for k in keys {
        let mut e: Vec<(String, Value)> = vec![
            ("t".into(), t.clone()),
            (
                "s".into(),
                session.map_or(Value::Null, |s| Value::String(s.into())),
            ),
            ("e".into(), Value::String(event.into())),
            ("k".into(), Value::String(k.clone())),
        ];
        if let Some(g) = group.filter(|g| !g.is_empty()) {
            e.push(("g".into(), Value::String(g.into())));
        }
        for (ek, ev) in extra {
            match e.iter_mut().find(|(n, _)| n == ek) {
                Some(slot) => slot.1 = ev.clone(),
                None => e.push((ek.clone(), ev.clone())),
            }
        }
        let fields: Vec<String> = e
            .iter()
            .map(|(n, v)| format!("{}: {}", Value::String(n.clone()), dumps(v)))
            .collect();
        out.push_str(&format!("{{{}}}\n", fields.join(", ")));
    }
    // antes del cerrojo: cargar la bóveda puede reescribir su instantánea, que toma el mismo cerrojo
    let titles = if event == "planted" {
        crate::activity::Titles::new()
    } else {
        crate::activity::titles_of(root)
    };
    let _lock = Lock::vault(root)?;
    if !keys.is_empty() {
        let path = state_dir(root).join("usage.jsonl");
        let open = || fs::OpenOptions::new().append(true).create(true).open(&path);
        let mut f = match open() {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                fs::create_dir_all(state_dir(root)).map_err(|e| e.to_string())?;
                open().map_err(|e| e.to_string())?
            }
            Err(e) => return Err(e.to_string()),
        };
        f.write_all(out.as_bytes()).map_err(|e| e.to_string())?;
    }
    crate::activity::log_activity(
        root,
        &crate::maint::vault_name(root),
        event,
        keys,
        session,
        query,
        &titles,
    )
    .map_err(|e| e.to_string())
}

/// Nombre de agente como parte de un archivo: `claude-code`, `codex`, `my-agent`.
pub fn agent_slug(by: Option<&str>) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in by.unwrap_or("").to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else {
            dash = true;
        }
    }
    let s: String = out.chars().take(40).collect();
    let s = s.trim_matches('-').to_string();
    if s.is_empty() {
        "agent".to_string()
    } else {
        s
    }
}

/// Clave de peso -> título de cada nota, para el crédito automático.
pub fn titles_by_key(v: &Vault) -> BTreeMap<String, String> {
    v.notes
        .values()
        .map(|n| (weight_key(n), n.title.clone()))
        .collect()
}

/// Datos de una sesión (objeto JSON).
pub type Data = Map<String, Value>;

/// Sesiones de `state/sessions/` y sus punteros (`task-<slug>.json`, `auto.json`, `auto-<slug>.json`).
#[derive(Debug, Clone)]
pub struct Sessions {
    root: PathBuf,
    dir: PathBuf,
    titles: BTreeMap<String, String>,
}

impl Sessions {
    pub fn new(root: &Path) -> Sessions {
        Sessions {
            root: root.to_path_buf(),
            dir: state_dir(root).join("sessions"),
            titles: BTreeMap::new(),
        }
    }

    /// Títulos por clave de peso, para que `close` y `auto` acrediten la última nota leída.
    pub fn with_titles(mut self, titles: BTreeMap<String, String>) -> Sessions {
        self.titles = titles;
        self
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn new_session(&self, mode: &str) -> Result<String, String> {
        let sid = format!("s{}-{}", now_naive().format("%Y%m%d-%H%M%S"), random_hex(2));
        let mut d = Data::new();
        d.insert("mode".into(), mode.into());
        d.insert("created".into(), now_iso().into());
        for k in ["queries", "query_bodies", "total_bodies"] {
            d.insert(k.into(), 0.into());
        }
        d.insert("visited".into(), Value::Array(vec![]));
        d.insert("credited".into(), false.into());
        self.save(&sid, &d)?;
        Ok(sid)
    }

    /// Segundos de espera de la sesión automática (`auto_idle_minutes` de config.json).
    pub fn idle_seconds(&self) -> f64 {
        let cfg = fs::read_to_string(self.root.join("_brain").join("config.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok());
        let minutes = cfg
            .as_ref()
            .and_then(|c| c.get("auto_idle_minutes"))
            .and_then(|m| match m {
                Value::Number(n) => n.as_f64(),
                Value::String(s) => s.trim().parse().ok(),
                _ => None,
            });
        minutes.map_or(AUTO_IDLE as f64, |m| (m * 60.0).max(1.0))
    }

    pub fn task_pointer(&self, by: &str) -> PathBuf {
        self.dir.join(format!("task-{}.json", agent_slug(Some(by))))
    }

    fn read_json(path: &Path) -> Option<Value> {
        serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
    }

    fn pointer_sid(path: &Path) -> Option<String> {
        Self::read_json(path)?
            .get("sid")?
            .as_str()
            .map(String::from)
    }

    /// La sesión de tarea de este agente si sigue abierta.
    pub fn open_task(&self, by: Option<&str>) -> Option<String> {
        let by = by.filter(|b| !b.is_empty())?;
        let sid = Self::pointer_sid(&self.task_pointer(by))?;
        let data = self.load(&sid).ok()?;
        (!truthy(data.get("closed"))).then_some(sid)
    }

    /// Abre la sesión de una tarea: cierra la anterior del agente y apunta a la nueva.
    pub fn open(&self, mode: &str, by: Option<&str>) -> Result<(String, Vec<String>), String> {
        let by = by.filter(|b| !b.is_empty());
        let notes = match by {
            Some(_) if self.open_task(by).is_some() => self.close(None, by)?,
            _ => vec![],
        };
        let sid = self.new_session(mode)?;
        if let Some(by) = by {
            let mut data = self.load(&sid)?;
            data.insert("by".into(), by.into());
            self.save(&sid, &data)?;
            let ptr = Value::Object(Map::from_iter([(
                "sid".to_string(),
                Value::String(sid.clone()),
            )]));
            write_atomic(&self.task_pointer(by), &dumps(&ptr)).map_err(|e| e.to_string())?;
        }
        Ok((sid, notes))
    }

    /// Termina una sesión (la dada o la de tarea del agente): crédito automático si nadie acreditó.
    pub fn close(&self, sid: Option<&str>, by: Option<&str>) -> Result<Vec<String>, String> {
        let Some(sid) = sid.map(String::from).or_else(|| self.open_task(by)) else {
            return Ok(vec![]);
        };
        let mut data = self.load(&sid)?;
        if truthy(data.get("closed")) {
            return Ok(vec![]);
        }
        let notes = self.auto_credit(&sid, &data)?;
        data.insert("closed".into(), true.into());
        self.save(&sid, &data)?;
        let owner = by
            .filter(|b| !b.is_empty())
            .map(String::from)
            .or_else(|| data.get("by").and_then(Value::as_str).map(String::from));
        if let Some(owner) = owner {
            let ptr = self.task_pointer(&owner);
            if Self::pointer_sid(&ptr).as_deref() == Some(sid.as_str()) {
                let _ = fs::remove_file(ptr);
            }
        }
        Ok(notes)
    }

    /// La sesión de una llamada sin `--session`: la de tarea abierta del agente o su sesión de respaldo
    /// (renovada tras la inactividad o si hace falta un modo más hondo).
    pub fn auto(
        &self,
        want: Option<&str>,
        touch: bool,
        by: Option<&str>,
    ) -> Result<(String, Vec<String>), String> {
        let by = by.filter(|b| !b.is_empty());
        if let Some(task) = self.open_task(by) {
            return Ok((task, vec![]));
        }
        let ptr_path = match by {
            Some(b) => self.dir.join(format!("auto-{}.json", agent_slug(Some(b)))),
            None => self.dir.join("auto.json"),
        };
        let mut notes = vec![];
        let cur = Self::read_json(&ptr_path).filter(|c| c.get("sid").is_some_and(Value::is_string));
        let data = cur
            .as_ref()
            .and_then(|c| c.get("sid").and_then(Value::as_str))
            .and_then(|s| self.load(s).ok());
        let touched = cur
            .as_ref()
            .and_then(|c| c.get("touched"))
            .and_then(Value::as_f64)
            .unwrap_or(0.0);
        let idle = cur.is_none() || unix_now() - touched > self.idle_seconds();
        let deeper = match (&data, want.and_then(mode)) {
            (Some(d), Some(w)) => d
                .get("mode")
                .and_then(Value::as_str)
                .and_then(mode)
                .is_some_and(|have| w.bodies > have.bodies),
            _ => false,
        };
        if let (Some(c), Some(d)) = (&cur, &data) {
            if idle || deeper {
                let sid = c["sid"].as_str().unwrap_or_default();
                notes.extend(self.auto_credit(sid, d)?);
            }
        }
        let mut cur = match (cur, &data) {
            (Some(c), Some(_)) if !idle && !deeper => c,
            _ => {
                let sid = self.new_session(want.unwrap_or("normal"))?;
                Value::Object(Map::from_iter([("sid".to_string(), Value::String(sid))]))
            }
        };
        if touch {
            cur["touched"] = Value::from(unix_now());
            write_atomic(&ptr_path, &dumps(&cur)).map_err(|e| e.to_string())?;
        }
        Ok((cur["sid"].as_str().unwrap_or_default().to_string(), notes))
    }

    pub fn load(&self, sid: &str) -> Result<Data, String> {
        let unknown =
            || format!("unknown session \"{sid}\": create one with `brain.py session new`");
        let ok_id = sid.len() > 1
            && sid.starts_with('s')
            && sid
                .chars()
                .all(|c| c.is_alphanumeric() || c == '_' || c == '-');
        if !ok_id {
            return Err(unknown());
        }
        let text =
            fs::read_to_string(self.dir.join(format!("{sid}.json"))).map_err(|_| unknown())?;
        match serde_json::from_str::<Value>(&text) {
            Ok(Value::Object(o)) => Ok(o),
            _ => Err(format!("session \"{sid}\" is not a JSON object")),
        }
    }

    pub fn save(&self, sid: &str, data: &Data) -> Result<(), String> {
        write_atomic(
            &self.dir.join(format!("{sid}.json")),
            &dumps(&Value::Object(data.clone())),
        )
        .map_err(|e| e.to_string())
    }

    /// Borra las sesiones sin tocar desde hace más de `days` días.
    pub fn clean(&self, days: u64) {
        let Ok(rd) = fs::read_dir(&self.dir) else {
            return;
        };
        let limit = Duration::from_secs(days * 86400);
        for p in rd.flatten().map(|e| e.path()) {
            if p.extension().is_some_and(|x| x == "json") {
                let old = fs::metadata(&p)
                    .and_then(|m| m.modified())
                    .map(|t| SystemTime::now().duration_since(t).unwrap_or_default() > limit)
                    .unwrap_or(false);
                if old {
                    let _ = fs::remove_file(&p);
                }
            }
        }
    }

    /// Una sesión que leyó cuerpos y no acreditó nada acredita el último leído (donde paró el embudo).
    pub fn auto_credit(&self, sid: &str, data: &Data) -> Result<Vec<String>, String> {
        if truthy(data.get("credited")) {
            return Ok(vec![]);
        }
        let Some(key) = data
            .get("visited")
            .and_then(Value::as_array)
            .and_then(|v| v.last())
            .and_then(Value::as_str)
        else {
            return Ok(vec![]);
        };
        let Some(title) = self.titles.get(key) else {
            return Ok(vec![]);
        };
        record(
            &self.root,
            "used",
            &[key.to_string()],
            Some(sid),
            Some(&random_hex(4)),
            &Map::new(),
        )?;
        Ok(vec![format!(
            "# previous session credited automatically: \"{title}\" (the last body it read)"
        )])
    }

    /// Marca una sesión como acreditada; `false` si no existe.
    pub fn mark_credited(&self, sid: &str) -> bool {
        match self.load(sid) {
            Ok(mut d) => {
                d.insert("credited".into(), true.into());
                self.save(sid, &d).is_ok()
            }
            Err(_) => false,
        }
    }
}

/// Verdad al estilo Python de un valor opcional.
fn truthy(v: Option<&Value>) -> bool {
    match v {
        None | Some(Value::Null) => false,
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_f64().is_some_and(|f| f != 0.0),
        Some(Value::String(s)) => !s.is_empty(),
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    type Shape = BTreeMap<String, String>;

    fn golden() -> Value {
        let p = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../../fixtures/golden/state.json"
        );
        serde_json::from_str(&fs::read_to_string(p).unwrap()).unwrap()
    }

    fn tmp(tag: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("cortex-state-{tag}-{}", random_hex(4)));
        fs::create_dir_all(&p).unwrap();
        p
    }

    fn tname(v: &Value) -> &'static str {
        match v {
            Value::String(_) => "str",
            Value::Bool(_) => "bool",
            Value::Null => "null",
            Value::Array(_) => "list",
            Value::Object(_) => "dict",
            Value::Number(n) if n.is_f64() => "float",
            Value::Number(_) => "int",
        }
    }

    fn shape(o: &Map<String, Value>) -> Shape {
        o.iter()
            .map(|(k, v)| (k.clone(), tname(v).to_string()))
            .collect()
    }

    fn shape_of(v: &Value) -> Shape {
        shape(v.as_object().unwrap())
    }

    fn expect(g: &Value) -> Shape {
        g.as_object()
            .unwrap()
            .iter()
            .map(|(k, v)| (k.clone(), v.as_str().unwrap().to_string()))
            .collect()
    }

    /// Copia las muestras de Python a una bóveda temporal.
    fn python_vault() -> PathBuf {
        let root = tmp("py");
        let g = golden();
        let dir = state_dir(&root).join("sessions");
        fs::create_dir_all(&dir).unwrap();
        for (name, d) in g["samples"]["sessions"].as_object().unwrap() {
            fs::write(dir.join(name), dumps(d)).unwrap();
        }
        let usage: Vec<String> = g["samples"]["usage"]
            .as_array()
            .unwrap()
            .iter()
            .map(dumps)
            .collect();
        fs::write(
            state_dir(&root).join("usage.jsonl"),
            usage.join("\n") + "\n",
        )
        .unwrap();
        root
    }

    #[test]
    fn modes_match_python() {
        let g = golden();
        let keys = [
            "top",
            "expand",
            "neighbors",
            "hops",
            "bodies",
            "session_bodies",
            "queries",
            "lines",
            "chars",
        ];
        for (name, m) in g["modes"].as_object().unwrap() {
            let r = mode(name).unwrap();
            let got = [
                r.top,
                r.expand,
                r.neighbors,
                r.hops,
                r.bodies,
                r.session_bodies,
                r.queries,
                r.lines,
                r.chars,
            ];
            for (k, v) in keys.iter().zip(got) {
                assert_eq!(m[k].as_u64().unwrap(), v as u64, "{name}.{k}");
            }
        }
        assert_eq!(g["auto_idle"].as_u64().unwrap(), AUTO_IDLE);
    }

    #[test]
    fn loads_python_sessions_and_usage() {
        let root = python_vault();
        let g = golden();
        let ses = Sessions::new(&root);
        let mut loaded = 0;
        for (name, d) in g["samples"]["sessions"].as_object().unwrap() {
            if name.starts_with("auto") || name.starts_with("task") {
                continue;
            }
            let data = ses.load(name.trim_end_matches(".json")).unwrap();
            assert_eq!(Value::Object(data), *d);
            loaded += 1;
        }
        assert!(loaded >= 3);
        assert_eq!(
            ses.task_pointer("Claude Code").file_name().unwrap(),
            "task-claude-code.json"
        );
        // the task session Python left open is found through its pointer
        let sid = g["samples"]["sessions"]["task-claude-code.json"]["sid"]
            .as_str()
            .unwrap();
        let closed = truthy(ses.load(sid).unwrap().get("closed"));
        assert_eq!(ses.open_task(Some("Claude Code")).is_some(), !closed);
        // every event line Python wrote parses, and the existing usage reader accepts the instant
        let text = fs::read_to_string(state_dir(&root).join("usage.jsonl")).unwrap();
        for line in text.lines() {
            let e: Value = serde_json::from_str(line).unwrap();
            assert!(e["k"].is_string() && e["e"].is_string());
            assert!(crate::usage::parse_instant(e["t"].as_str().unwrap()).is_some());
        }
        // the automatic pointer Python wrote is honoured while it is fresh
        let ptr = ses.dir().join("auto.json");
        let cur: Value = serde_json::from_str(&fs::read_to_string(&ptr).unwrap()).unwrap();
        let mut fresh = cur.clone();
        fresh["touched"] = Value::from(unix_now());
        fs::write(&ptr, dumps(&fresh)).unwrap();
        let (got, _) = ses.auto(None, false, None).unwrap();
        assert_eq!(got, cur["sid"].as_str().unwrap());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn rust_files_have_python_shapes() {
        let root = tmp("rs");
        let g = golden();
        let ses = Sessions::new(&root);
        let by = "Claude Code";

        let open = ses.new_session("normal").unwrap();
        assert_eq!(
            shape(&ses.load(&open).unwrap()),
            expect(&g["session_shapes"]["open"])
        );

        let (sid, _) = ses.open("quick", Some(by)).unwrap();
        let mut with_by = expect(&g["session_shapes"]["open"]);
        with_by.insert("by".into(), "str".into());
        assert_eq!(shape(&ses.load(&sid).unwrap()), with_by);
        let ptr = fs::read_to_string(ses.task_pointer(by)).unwrap();
        assert_eq!(
            shape_of(&serde_json::from_str(&ptr).unwrap()),
            expect(&g["pointer_shapes"]["task"])
        );
        assert_eq!(ses.open_task(Some(by)), Some(sid.clone()));

        let (auto_sid, _) = ses.auto(None, true, None).unwrap();
        let ptr = fs::read_to_string(ses.dir().join("auto.json")).unwrap();
        assert_eq!(
            shape_of(&serde_json::from_str(&ptr).unwrap()),
            expect(&g["pointer_shapes"]["auto"])
        );
        assert_eq!(ses.auto(None, true, None).unwrap().0, auto_sid);

        ses.close(Some(&sid), Some(by)).unwrap();
        assert_eq!(
            shape(&ses.load(&sid).unwrap()),
            expect(&g["session_shapes"]["closed"])
        );
        assert!(!ses.task_pointer(by).exists());
        assert_eq!(ses.open_task(Some(by)), None);

        let k = vec!["k1".to_string()];
        record(&root, "read", &k, Some(&sid), None, &Map::new()).unwrap();
        record(&root, "used", &k, Some(&sid), Some("ab12cd34"), &Map::new()).unwrap();
        let extra = Map::from_iter([("note".to_string(), Value::from("x"))]);
        let two = vec!["k1".to_string(), "t:other".to_string()];
        record(&root, "activated", &two, Some(&sid), None, &extra).unwrap();
        let text = fs::read_to_string(state_dir(&root).join("usage.jsonl")).unwrap();
        assert!(!text.contains('\r'));
        let lines: Vec<Value> = text
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(lines.len(), 4);
        assert_eq!(shape_of(&lines[0]), expect(&g["usage_shapes"]["base"]));
        assert_eq!(shape_of(&lines[1]), expect(&g["usage_shapes"]["grouped"]));
        assert_eq!(shape_of(&lines[2]), expect(&g["usage_shapes"]["extra"]));
        // the instant is Python's now().isoformat(): local, seconds, no fraction
        let t = lines[0]["t"].as_str().unwrap();
        assert_eq!(t.len(), 19);
        assert!(crate::usage::parse_instant(t).is_some());
        // key order and separators as json.dumps writes them
        assert!(text.starts_with("{\"t\": \""));
        assert!(text.lines().next().unwrap().contains("\", \"s\": \""));
        assert!(!state_dir(&root).join(".lock").exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn auto_credit_records_the_last_visited() {
        let root = tmp("credit");
        let titles = BTreeMap::from([("id-1".to_string(), "Slugs".to_string())]);
        let ses = Sessions::new(&root).with_titles(titles);
        let (sid, _) = ses.open("normal", Some("codex")).unwrap();
        let mut d = ses.load(&sid).unwrap();
        d.insert("visited".into(), Value::from(vec!["id-0", "id-1"]));
        ses.save(&sid, &d).unwrap();
        let notes = ses.close(None, Some("codex")).unwrap();
        assert_eq!(
            notes,
            vec!["# previous session credited automatically: \"Slugs\" (the last body it read)"]
        );
        let line = fs::read_to_string(state_dir(&root).join("usage.jsonl")).unwrap();
        let e: Value = serde_json::from_str(line.trim()).unwrap();
        assert_eq!(e["e"], "used");
        assert_eq!(e["k"], "id-1");
        assert_eq!(e["s"], sid.as_str());
        assert_eq!(e["g"].as_str().unwrap().len(), 8);
        assert!(ses.close(Some(&sid), None).unwrap().is_empty());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn open_closes_the_previous_task_session() {
        let root = tmp("reopen");
        let ses = Sessions::new(&root);
        let (a, _) = ses.open("normal", Some("Codex")).unwrap();
        let (b, _) = ses.open("normal", Some("Codex")).unwrap();
        assert_ne!(a, b);
        assert!(truthy(ses.load(&a).unwrap().get("closed")));
        assert_eq!(ses.open_task(Some("Codex")), Some(b));
        assert!(ses.load("../x").is_err() && ses.load("nope").is_err());
        assert_eq!(agent_slug(Some("Claude Code!")), "claude-code");
        assert_eq!(agent_slug(None), "agent");
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn clean_removes_only_old_sessions() {
        let root = tmp("clean");
        let ses = Sessions::new(&root);
        let old = ses.new_session("normal").unwrap();
        let fresh = ses.new_session("normal").unwrap();
        let f = fs::File::options()
            .write(true)
            .open(ses.dir().join(format!("{old}.json")))
            .unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(5 * 86400))
            .unwrap();
        drop(f);
        ses.clean(3);
        assert!(ses.load(&old).is_err() && ses.load(&fresh).is_ok());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn lock_acquire_and_release() {
        let root = tmp("lock");
        let path = root.join("sub").join(".lock");
        let l = Lock::acquire(&path).unwrap();
        assert!(path.exists());
        assert!(Lock::acquire_with(&path, 3, Duration::from_millis(5), 30).is_err());
        drop(l);
        assert!(!path.exists());
        drop(Lock::acquire(&path).unwrap());
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn stale_lock_is_taken_over() {
        let root = tmp("stale");
        let path = root.join(".lock");
        fs::write(&path, "").unwrap();
        let f = fs::File::options().write(true).open(&path).unwrap();
        f.set_modified(SystemTime::now() - Duration::from_secs(60))
            .unwrap();
        drop(f);
        let l = Lock::acquire_with(&path, 5, Duration::from_millis(5), 30).unwrap();
        assert!(path.exists());
        drop(l);
        assert!(!path.exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn write_atomic_uses_lf_and_makes_folders() {
        let root = tmp("atomic");
        let p = root.join("a").join("b.json");
        write_atomic(&p, "x\ny\n").unwrap();
        assert_eq!(fs::read(&p).unwrap(), b"x\ny\n");
        write_atomic(&p, "z").unwrap();
        assert_eq!(fs::read_to_string(&p).unwrap(), "z");
        assert_eq!(fs::read_dir(p.parent().unwrap()).unwrap().count(), 1);
        fs::remove_dir_all(root).unwrap();
    }
}
