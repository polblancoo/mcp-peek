//! Lee los logs JSONL de Claude Code (`~/.claude/projects/*/*.jsonl`) y
//! resume tokens, herramientas y costo estimado por sesión.

pub mod budget;
pub mod config;
pub mod export;
pub mod mcp;
pub mod pricing;
pub mod windows;

use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};

pub use pricing::{Price, PriceTable};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct Usage {
    pub input: u64,
    pub output: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

impl Usage {
    pub fn total(&self) -> u64 {
        self.input + self.output + self.cache_read + self.cache_write
    }
    fn add(&mut self, o: &Usage) {
        self.input += o.input;
        self.output += o.output;
        self.cache_read += o.cache_read;
        self.cache_write += o.cache_write;
    }
    fn max_with(&mut self, o: &Usage) {
        self.input = self.input.max(o.input);
        self.output = self.output.max(o.output);
        self.cache_read = self.cache_read.max(o.cache_read);
        self.cache_write = self.cache_write.max(o.cache_write);
    }
}

/// Un mensaje del asistente con su hora, tokens y costo (para medir ventanas de tiempo).
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Event {
    /// Segundos desde epoch (UTC); 0 si el log no traía hora válida.
    pub ts: u64,
    pub usage: Usage,
    pub cost: f64,
}

/// `YYYY-MM-DDTHH:MM:SS[.fff]Z` → segundos desde epoch.
pub fn parse_ts(s: &str) -> Option<u64> {
    let b = s.as_bytes();
    if s.len() < 19
        || b[4] != b'-'
        || b[7] != b'-'
        || !matches!(b[10], b'T' | b' ')
        || b[13] != b':'
        || b[16] != b':'
    {
        return None;
    }
    let n = |a: usize, z: usize| s.get(a..z)?.parse::<i64>().ok();
    let (y, mo, d, h, mi, se) = (
        n(0, 4)?,
        n(5, 7)?,
        n(8, 10)?,
        n(11, 13)?,
        n(14, 16)?,
        n(17, 19)?,
    );
    u64::try_from(days_from_civil(y, mo, d) * 86_400 + h * 3600 + mi * 60 + se).ok()
}

struct MsgAcc {
    ts: u64,
    model: String,
    usage: Usage,
}

#[derive(Debug, Clone, Default)]
pub struct Session {
    pub id: String,
    pub project: String,
    pub path: PathBuf,
    pub started: String,
    pub ended: String,
    pub model: String,
    pub messages: u32,
    pub usage: Usage,
    pub tools: BTreeMap<String, u32>,
    pub cost: f64,
    /// Un evento por mensaje, ordenado por hora.
    pub timeline: Vec<Event>,
}

impl Session {
    pub fn tool_calls(&self) -> u32 {
        self.tools.values().sum()
    }
}

fn u(v: &Value, k: &str) -> u64 {
    v.get(k).and_then(Value::as_u64).unwrap_or(0)
}

/// Parsea una sesión con los precios built-in.
pub fn parse_session(id: &str, fallback_project: &str, text: &str) -> Session {
    parse_session_with(id, fallback_project, text, &PriceTable::builtin())
}

/// Parsea el contenido de un archivo `.jsonl` de una sesión con una tabla de precios.
pub fn parse_session_with(
    id: &str,
    fallback_project: &str,
    text: &str,
    prices: &PriceTable,
) -> Session {
    let mut s = Session {
        id: id.to_string(),
        project: fallback_project.to_string(),
        ..Default::default()
    };
    // Claude Code escribe una línea por bloque: el mismo message.id se repite,
    // así que nos quedamos con el máximo por mensaje.
    let mut per_msg: HashMap<String, MsgAcc> = HashMap::new();
    let mut models: HashMap<String, u32> = HashMap::new();
    let mut seen_tools: HashSet<String> = HashSet::new();
    let mut got_cwd = false;

    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        if let Some(ts) = v.get("timestamp").and_then(Value::as_str) {
            if s.started.is_empty() || ts < s.started.as_str() {
                s.started = ts.to_string();
            }
            if ts > s.ended.as_str() {
                s.ended = ts.to_string();
            }
        }
        if !got_cwd
            && let Some(cwd) = v.get("cwd").and_then(Value::as_str)
            && let Some(name) = Path::new(cwd).file_name().and_then(|n| n.to_str())
        {
            s.project = name.to_string();
            got_cwd = true;
        }
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(msg) = v.get("message") else {
            continue;
        };
        if let Some(model) = msg.get("model").and_then(Value::as_str)
            && !model.starts_with('<')
        {
            *models.entry(model.to_string()).or_default() += 1;
        }
        if let (Some(mid), Some(us)) = (msg.get("id").and_then(Value::as_str), msg.get("usage")) {
            let cur = Usage {
                input: u(us, "input_tokens"),
                output: u(us, "output_tokens"),
                cache_read: u(us, "cache_read_input_tokens"),
                cache_write: u(us, "cache_creation_input_tokens"),
            };
            let ts = v
                .get("timestamp")
                .and_then(Value::as_str)
                .and_then(parse_ts)
                .unwrap_or(0);
            let model = msg
                .get("model")
                .and_then(Value::as_str)
                .filter(|m| !m.starts_with('<'))
                .unwrap_or("");
            let acc = per_msg.entry(mid.to_string()).or_insert_with(|| MsgAcc {
                ts,
                model: model.to_string(),
                usage: Usage::default(),
            });
            if ts > 0 && (acc.ts == 0 || ts < acc.ts) {
                acc.ts = ts;
            }
            if acc.model.is_empty() {
                acc.model = model.to_string();
            }
            acc.usage.max_with(&cur);
        }
        if let Some(blocks) = msg.get("content").and_then(Value::as_array) {
            for b in blocks {
                if b.get("type").and_then(Value::as_str) == Some("tool_use") {
                    let tid = b.get("id").and_then(Value::as_str).unwrap_or("");
                    if seen_tools.insert(tid.to_string()) {
                        let name = b.get("name").and_then(Value::as_str).unwrap_or("?");
                        *s.tools.entry(name.to_string()).or_default() += 1;
                    }
                }
            }
        }
    }
    s.messages = per_msg.len() as u32;
    s.model = models
        .into_iter()
        .max_by_key(|(_, n)| *n)
        .map(|(m, _)| m)
        .unwrap_or_default();
    // cada mensaje se cobra con su propio modelo (o el dominante si el log no lo trae)
    for m in per_msg.into_values() {
        let model = if m.model.is_empty() {
            &s.model
        } else {
            &m.model
        };
        let cost = prices.price(model).cost(&m.usage);
        s.usage.add(&m.usage);
        s.cost += cost;
        s.timeline.push(Event {
            ts: m.ts,
            usage: m.usage,
            cost,
        });
    }
    s.timeline.sort_by_key(|e| e.ts);
    s
}

/// Recorre `root/*/*.jsonl` y devuelve las sesiones, la más reciente primero.
pub fn scan(root: &Path) -> std::io::Result<Vec<Session>> {
    scan_with(root, &PriceTable::builtin())
}

/// Igual que [`scan`] pero con tu tabla de precios (p. ej. `PriceTable::load(false)`).
pub fn scan_with(root: &Path, prices: &PriceTable) -> std::io::Result<Vec<Session>> {
    let mut out = Vec::new();
    for proj in std::fs::read_dir(root)? {
        let proj = proj?.path();
        if !proj.is_dir() {
            continue;
        }
        let pname = proj
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("?")
            .to_string();
        for f in std::fs::read_dir(&proj)? {
            let f = f?.path();
            if f.extension().and_then(|e| e.to_str()) != Some("jsonl") {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&f) else {
                continue;
            };
            let id = f.file_stem().and_then(|n| n.to_str()).unwrap_or("?");
            let mut s = parse_session_with(id, &pname, &text, prices);
            if s.messages == 0 {
                continue;
            }
            s.path = f;
            out.push(s);
        }
    }
    out.sort_by(|a, b| b.ended.cmp(&a.ended));
    Ok(out)
}

/// Totales de un grupo de sesiones (por proyecto o por modelo).
#[derive(Debug, Clone, Default)]
pub struct Group {
    pub name: String,
    pub sessions: u32,
    pub usage: Usage,
    pub cost: f64,
}

/// Resumen global de un conjunto de sesiones.
#[derive(Debug, Clone, Default)]
pub struct Summary {
    pub sessions: usize,
    pub messages: u32,
    pub usage: Usage,
    pub cost: f64,
    /// Ordenado por costo, de mayor a menor.
    pub by_project: Vec<Group>,
    pub by_model: Vec<Group>,
    /// Herramientas más usadas, de mayor a menor.
    pub tools: Vec<(String, u32)>,
}

fn group_by<'a>(sessions: &'a [Session], key: impl Fn(&'a Session) -> &'a str) -> Vec<Group> {
    let mut m: BTreeMap<&str, Group> = BTreeMap::new();
    for s in sessions {
        let g = m.entry(key(s)).or_insert_with(|| Group {
            name: key(s).to_string(),
            ..Default::default()
        });
        g.sessions += 1;
        g.usage.add(&s.usage);
        g.cost += s.cost;
    }
    let mut v: Vec<Group> = m.into_values().collect();
    v.sort_by(|a, b| b.cost.total_cmp(&a.cost));
    v
}

pub fn summarize(sessions: &[Session]) -> Summary {
    let mut sum = Summary {
        sessions: sessions.len(),
        ..Default::default()
    };
    let mut tools: BTreeMap<&str, u32> = BTreeMap::new();
    for s in sessions {
        sum.messages += s.messages;
        sum.usage.add(&s.usage);
        sum.cost += s.cost;
        for (t, n) in &s.tools {
            *tools.entry(t).or_default() += n;
        }
    }
    sum.by_project = group_by(sessions, |s| s.project.as_str());
    sum.by_model = group_by(sessions, |s| {
        if s.model.is_empty() {
            "?"
        } else {
            s.model.as_str()
        }
    });
    let mut t: Vec<(String, u32)> = tools.into_iter().map(|(k, v)| (k.to_string(), v)).collect();
    t.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    sum.tools = t;
    sum
}

/// Costo y tokens por día (por la fecha de fin), ordenado de más viejo a más nuevo.
pub fn daily(sessions: &[Session]) -> Vec<Group> {
    let mut m: BTreeMap<&str, Group> = BTreeMap::new();
    for s in sessions {
        let day = s.ended.get(..10).unwrap_or("?");
        let g = m.entry(day).or_insert_with(|| Group {
            name: day.to_string(),
            ..Default::default()
        });
        g.sessions += 1;
        g.usage.add(&s.usage);
        g.cost += s.cost;
    }
    m.into_values().collect()
}

fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

fn days_from_civil(y: i64, m: i64, d: i64) -> i64 {
    let y = if m <= 2 { y - 1 } else { y };
    let era = y.div_euclid(400);
    let yoe = y - era * 400;
    let doy = (153 * ((m + 9) % 12) + 2) / 5 + d - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    era * 146_097 + doe - 719_468
}

/// Suma `delta` días (puede ser negativo) a una fecha `YYYY-MM-DD`.
pub fn shift_date(date: &str, delta: i64) -> Option<String> {
    let b = date.as_bytes();
    if date.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return None;
    }
    let (y, m, d) = (
        date[..4].parse().ok()?,
        date[5..7].parse().ok()?,
        date[8..].parse().ok()?,
    );
    let (y, m, d) = civil_from_days(days_from_civil(y, m, d) + delta);
    Some(format!("{y:04}-{m:02}-{d:02}"))
}

/// Fecha UTC `YYYY-MM-DD` de hace `n` días.
pub fn days_ago(n: u32) -> String {
    let secs = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let (y, m, d) = civil_from_days(secs / 86_400 - i64::from(n));
    format!("{y:04}-{m:02}-{d:02}")
}

/// Acepta `7d` (hace 7 días) o una fecha `YYYY-MM-DD`.
pub fn parse_since(s: &str) -> Option<String> {
    if let Some(n) = s.strip_suffix('d').and_then(|n| n.parse::<u32>().ok()) {
        return Some(days_ago(n));
    }
    let b = s.as_bytes();
    (s.len() == 10 && b[4] == b'-' && b[7] == b'-').then(|| s.to_string())
}

/// Filtra por fecha de fin (`since`, inclusive) y por texto en el nombre del proyecto.
pub fn filter(sessions: Vec<Session>, since: Option<&str>, project: Option<&str>) -> Vec<Session> {
    let project = project.map(str::to_lowercase);
    sessions
        .into_iter()
        .filter(|s| since.is_none_or(|d| s.ended.get(..10).unwrap_or("") >= d))
        .filter(|s| {
            project
                .as_ref()
                .is_none_or(|p| s.project.to_lowercase().contains(p))
        })
        .collect()
}

/// Ruta por defecto: `~/.claude/projects`.
pub fn default_root() -> Option<PathBuf> {
    let home = std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(PathBuf::from(home).join(".claude").join("projects"))
}

/// Formatea tokens: 1234 -> "1.2k", 2_500_000 -> "2.5M".
pub fn human(n: u64) -> String {
    match n {
        0..=999 => n.to_string(),
        1_000..=999_999 => format!("{:.1}k", n as f64 / 1e3),
        _ => format!("{:.1}M", n as f64 / 1e6),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"{"type":"user","timestamp":"2026-01-01T10:00:00Z","cwd":"/home/x/proyecto"}
{"type":"assistant","timestamp":"2026-01-01T10:00:05Z","message":{"id":"m1","model":"claude-sonnet-5-5","usage":{"input_tokens":10,"output_tokens":5,"cache_read_input_tokens":100,"cache_creation_input_tokens":50},"content":[{"type":"tool_use","id":"t1","name":"Bash"}]}}
{"type":"assistant","timestamp":"2026-01-01T10:00:06Z","message":{"id":"m1","model":"claude-sonnet-5-5","usage":{"input_tokens":10,"output_tokens":20,"cache_read_input_tokens":100,"cache_creation_input_tokens":50},"content":[{"type":"tool_use","id":"t1","name":"Bash"},{"type":"tool_use","id":"t2","name":"Read"}]}}
basura que no es json
"#;

    #[test]
    fn dedupes_messages_and_counts_tools() {
        let s = parse_session("abc", "fallback", LOG);
        assert_eq!(s.project, "proyecto");
        assert_eq!(s.messages, 1);
        assert_eq!(
            s.usage,
            Usage {
                input: 10,
                output: 20,
                cache_read: 100,
                cache_write: 50
            }
        );
        assert_eq!(s.tools["Bash"], 1);
        assert_eq!(s.tools["Read"], 1);
        assert_eq!(s.started, "2026-01-01T10:00:00Z");
        assert_eq!(s.ended, "2026-01-01T10:00:06Z");
        assert!(s.cost > 0.0);
    }

    #[test]
    fn scan_reads_tree() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("-home-x-proy");
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("s1.jsonl"), LOG).unwrap();
        std::fs::write(p.join("vacia.jsonl"), "").unwrap();
        let v = scan(d.path()).unwrap();
        assert_eq!(v.len(), 1);
        assert_eq!(v[0].id, "s1");
    }

    #[test]
    fn summarize_groups_and_sorts() {
        let a = parse_session("a", "pa", LOG);
        let mut b = parse_session("b", "pb", LOG);
        b.project = "otro".into();
        b.cost = a.cost * 10.0;
        let sum = summarize(&[a.clone(), b]);
        assert_eq!(sum.sessions, 2);
        assert_eq!(sum.usage.output, 40);
        assert_eq!(sum.by_project[0].name, "otro");
        assert_eq!(sum.by_model.len(), 1);
        assert_eq!(sum.tools.iter().find(|(t, _)| t == "Bash").unwrap().1, 2);
    }

    #[test]
    fn dates_daily_and_filter() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(19_000), (2022, 1, 8));
        assert_eq!(shift_date("2026-12-10", -6).as_deref(), Some("2026-12-04"));
        assert_eq!(shift_date("2026-03-01", -1).as_deref(), Some("2026-02-28"));
        assert_eq!(shift_date("2024-03-01", -1).as_deref(), Some("2024-02-29"));
        assert_eq!(shift_date("2026-12-31", 1).as_deref(), Some("2027-01-01"));
        assert_eq!(shift_date("basura", 1), None);
        assert_eq!(parse_since("2026-12-01").as_deref(), Some("2026-12-01"));
        assert!(parse_since("7d").is_some() && parse_since("hola").is_none());
        let a = parse_session("a", "alfa", LOG);
        let mut b = parse_session("b", "Beta", LOG);
        b.ended = "2025-01-01T00:00:00Z".into();
        b.project = "Beta".into();
        let d = daily(&[a.clone(), b.clone()]);
        assert_eq!(d.len(), 2);
        assert!(d[0].name < d[1].name);
        let all = vec![a, b];
        assert_eq!(filter(all.clone(), Some("2026-01-01"), None).len(), 1);
        assert_eq!(filter(all.clone(), None, Some("BET")).len(), 1);
        assert_eq!(filter(all, None, None).len(), 2);
    }

    #[test]
    fn human_format() {
        assert_eq!(human(999), "999");
        assert_eq!(human(1500), "1.5k");
        assert_eq!(human(2_500_000), "2.5M");
    }
}
