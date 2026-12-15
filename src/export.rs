//! Exporta sesiones a CSV, JSON o Markdown.

use crate::{Group, Session, Summary, Usage, human, summarize};
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Csv,
    Json,
    Markdown,
}

impl Format {
    pub fn from_name(s: &str) -> Option<Format> {
        match s.to_ascii_lowercase().as_str() {
            "csv" => Some(Format::Csv),
            "json" => Some(Format::Json),
            "md" | "markdown" => Some(Format::Markdown),
            _ => None,
        }
    }

    pub fn ext(&self) -> &'static str {
        match self {
            Format::Csv => "csv",
            Format::Json => "json",
            Format::Markdown => "md",
        }
    }

    pub fn render(&self, sessions: &[Session]) -> String {
        match self {
            Format::Csv => csv(sessions),
            Format::Json => json(sessions),
            Format::Markdown => markdown(sessions, 20),
        }
    }
}

fn esc(s: &str) -> String {
    if s.contains([',', '"', '\n']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

pub fn csv(sessions: &[Session]) -> String {
    let mut out = String::from(
        "id,project,model,started,ended,messages,input,output,cache_read,cache_write,tool_calls,cost_usd\n",
    );
    for s in sessions {
        out.push_str(&format!(
            "{},{},{},{},{},{},{},{},{},{},{},{:.4}\n",
            esc(&s.id),
            esc(&s.project),
            esc(&s.model),
            s.started,
            s.ended,
            s.messages,
            s.usage.input,
            s.usage.output,
            s.usage.cache_read,
            s.usage.cache_write,
            s.tool_calls(),
            s.cost
        ));
    }
    out
}

fn usage_json(u: &Usage) -> Value {
    json!({"input": u.input, "output": u.output, "cache_read": u.cache_read, "cache_write": u.cache_write, "total": u.total()})
}

fn group_json(g: &Group) -> Value {
    json!({"name": g.name, "sessions": g.sessions, "tokens": usage_json(&g.usage), "cost_usd": g.cost})
}

/// Objeto `summary` del JSON exportado (totales, por proyecto, por modelo, herramientas).
pub fn summary_value(sessions: &[Session]) -> Value {
    let sum: Summary = summarize(sessions);
    json!({
        "sessions": sum.sessions,
        "messages": sum.messages,
        "tokens": usage_json(&sum.usage),
        "cost_usd": sum.cost,
        "by_project": sum.by_project.iter().map(group_json).collect::<Vec<_>>(),
        "by_model": sum.by_model.iter().map(group_json).collect::<Vec<_>>(),
        "tools": sum.tools.iter().map(|(n, c)| json!({"name": n, "calls": c})).collect::<Vec<_>>(),
    })
}

/// Una sesión como objeto JSON.
pub fn session_value(s: &Session) -> Value {
    json!({
        "id": s.id, "project": s.project, "model": s.model,
        "started": s.started, "ended": s.ended, "messages": s.messages,
        "tokens": usage_json(&s.usage), "tools": s.tools, "cost_usd": s.cost,
    })
}

pub fn json(sessions: &[Session]) -> String {
    let v = json!({
        "generated_by": concat!("mcp-peek ", env!("CARGO_PKG_VERSION")),
        "summary": summary_value(sessions),
        "sessions": sessions.iter().map(session_value).collect::<Vec<_>>(),
    });
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

pub fn markdown(sessions: &[Session], top: usize) -> String {
    let sum = summarize(sessions);
    let mut o = String::from("# mcp-peek\n\n");
    o.push_str(&format!(
        "**{} sesiones** · {} mensajes · {} tokens · costo estimado **${:.2}**\n\n",
        sum.sessions,
        sum.messages,
        human(sum.usage.total()),
        sum.cost
    ));
    let table = |title: &str, v: &[Group], o: &mut String| {
        o.push_str(&format!(
            "## {title}\n\n| Nombre | Sesiones | Tokens | Costo |\n|---|---:|---:|---:|\n"
        ));
        for g in v.iter().take(top) {
            o.push_str(&format!(
                "| {} | {} | {} | ${:.2} |\n",
                g.name,
                g.sessions,
                human(g.usage.total()),
                g.cost
            ));
        }
        o.push('\n');
    };
    table("Por proyecto", &sum.by_project, &mut o);
    table("Por modelo", &sum.by_model, &mut o);
    o.push_str("## Herramientas\n\n| Herramienta | Llamadas |\n|---|---:|\n");
    for (n, c) in sum.tools.iter().take(top) {
        o.push_str(&format!("| {n} | {c} |\n"));
    }
    o.push_str("\n## Últimas sesiones\n\n| Fin | Proyecto | Msgs | Tokens | Costo |\n|---|---|---:|---:|---:|\n");
    for s in sessions.iter().take(top) {
        o.push_str(&format!(
            "| {} | {} | {} | {} | ${:.2} |\n",
            s.ended.get(..16).unwrap_or(&s.ended).replace('T', " "),
            s.project,
            s.messages,
            human(s.usage.total()),
            s.cost
        ));
    }
    o.push_str("\n_Costo estimado: ver `mcp-peek --prices`._\n");
    o
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_session;

    fn sample() -> Vec<Session> {
        let log = r#"{"type":"assistant","timestamp":"2026-01-02T10:00:00Z","cwd":"/x/mi,proy","message":{"id":"m1","model":"claude-sonnet-5-5","usage":{"input_tokens":10,"output_tokens":5},"content":[{"type":"tool_use","id":"t","name":"Bash"}]}}"#;
        vec![parse_session("s1", "p", log)]
    }

    #[test]
    fn csv_escapes_commas() {
        let c = csv(&sample());
        assert!(c.starts_with("id,project,"));
        assert!(c.contains("\"mi,proy\""));
        assert_eq!(c.lines().count(), 2);
    }

    #[test]
    fn json_is_valid_and_has_totals() {
        let v: Value = serde_json::from_str(&json(&sample())).unwrap();
        assert_eq!(v["summary"]["sessions"], 1);
        assert_eq!(v["sessions"][0]["tools"]["Bash"], 1);
    }

    #[test]
    fn markdown_has_sections_and_format_names() {
        let m = markdown(&sample(), 5);
        assert!(m.contains("## Por proyecto") && m.contains("## Herramientas"));
        assert_eq!(Format::from_name("MD"), Some(Format::Markdown));
        assert_eq!(Format::from_name("xml"), None);
        assert_eq!(Format::Csv.ext(), "csv");
    }
}
