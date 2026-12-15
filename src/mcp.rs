//! Servidor MCP (Model Context Protocol) por stdio, de solo lectura.
//!
//! Mensajes JSON-RPC 2.0 delimitados por saltos de línea. Expone el uso de
//! Claude Code como herramientas para que un cliente MCP lo consulte.
//! Nunca escribe nada a stdout fuera del protocolo.

use crate::budget::{self, Period};
use crate::export::{self, Format};
use crate::windows;
use crate::{PriceTable, Session, days_ago, filter, parse_since, scan_with};
use serde_json::{Value, json};
use std::io::{self, BufRead, Write};
use std::path::PathBuf;

const SUPPORTED: [&str; 3] = ["2025-06-18", "2025-03-26", "2024-11-05"];
/// Tope de texto por respuesta, para no inundar el contexto del modelo.
const MAX_TEXT: usize = 100_000;

pub struct Ctx {
    pub config: crate::config::Config,
    pub root: PathBuf,
    pub prices: PriceTable,
}

type RpcErr = (i64, String);

fn ok(id: Value, result: Value) -> String {
    json!({"jsonrpc": "2.0", "id": id, "result": result}).to_string()
}

fn err(id: Value, code: i64, msg: &str) -> String {
    json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": msg}}).to_string()
}

fn tools() -> Value {
    let filters = json!({
        "since": {"type": "string", "description": "Only sessions ending on/after this: '7d' (last 7 days) or a YYYY-MM-DD date."},
        "project": {"type": "string", "description": "Only projects whose name contains this text (case-insensitive)."}
    });
    let with_filters = |extra: Value, required: Vec<&str>| {
        let mut props = filters.as_object().cloned().unwrap_or_default();
        props.extend(extra.as_object().cloned().unwrap_or_default());
        json!({"type": "object", "properties": props, "required": required})
    };
    let ro = json!({"readOnlyHint": true, "openWorldHint": false});
    json!([
        {
            "name": "usage_summary",
            "description": "Summary of Claude Code usage from local logs: totals (tokens, estimated USD cost) and breakdowns by project, model and tool.",
            "inputSchema": with_filters(json!({}), vec![]),
            "annotations": ro
        },
        {
            "name": "list_sessions",
            "description": "List Claude Code sessions with tokens, tool calls and estimated cost.",
            "inputSchema": with_filters(json!({
                "limit": {"type": "integer", "minimum": 1, "maximum": 200, "description": "Max sessions to return (default 20)."},
                "sort": {"type": "string", "enum": ["date", "cost", "tokens"], "description": "Order (default: date, newest first)."}
            }), vec![]),
            "annotations": ro
        },
        {
            "name": "budget_status",
            "description": "Spend against a USD budget for a period (day, week = last 7 days, month = calendar month). Includes level (ok/warn/over) and an end-of-month projection. Always counts all sessions.",
            "inputSchema": {"type": "object", "properties": {
                "budget": {"type": "number", "exclusiveMinimum": 0, "description": "Budget in USD. Defaults to the MCP_PEEK_BUDGET environment variable."},
                "period": {"type": "string", "enum": ["day", "week", "month"], "description": "Default: month."}
            }, "required": []},
            "annotations": ro
        },
        {
            "name": "usage_windows",
            "description": "Recent usage by time window (last 5 h, 24 h, 7 d, 30 d) at API-equivalent prices, plus your own busiest 5-hour stretch in the last 30 days and cost per 5-hour bucket for the last 7 days. A reference for pacing only: real plan limits are NOT in the local logs (use /usage in Claude Code).",
            "inputSchema": with_filters(json!({}), vec![]),
            "annotations": ro
        },
        {
            "name": "prices",
            "description": "Per-model prices (USD per million tokens) used to estimate cost, and where they come from.",
            "inputSchema": {"type": "object", "properties": {}, "required": []},
            "annotations": ro
        },
        {
            "name": "export",
            "description": "Export sessions as csv, json or md text (output is truncated if very large).",
            "inputSchema": with_filters(json!({
                "format": {"type": "string", "enum": ["csv", "json", "md"], "description": "Output format."}
            }), vec!["format"]),
            "annotations": ro
        }
    ])
}

fn text(t: String) -> Value {
    let t = if t.len() > MAX_TEXT {
        let mut cut = MAX_TEXT;
        while !t.is_char_boundary(cut) {
            cut -= 1;
        }
        format!("{}\n… [truncado: {} de {} bytes]", &t[..cut], cut, t.len())
    } else {
        t
    };
    json!({"content": [{"type": "text", "text": t}]})
}

fn tool_error(msg: impl std::fmt::Display) -> Value {
    json!({"content": [{"type": "text", "text": msg.to_string()}], "isError": true})
}

fn load(ctx: &Ctx, a: &Value) -> Result<Vec<Session>, String> {
    let since = match a.get("since").and_then(Value::as_str) {
        Some(s) => Some(parse_since(s).ok_or("`since` expects 7d or YYYY-MM-DD")?),
        None => None,
    };
    let all = scan_with(&ctx.root, &ctx.prices)
        .map_err(|e| format!("cannot read {}: {e}", ctx.root.display()))?;
    Ok(filter(
        all,
        since.as_deref(),
        a.get("project").and_then(Value::as_str),
    ))
}

fn call(ctx: &Ctx, name: &str, a: &Value) -> Result<Value, RpcErr> {
    let run = || -> Result<String, String> {
        match name {
            "usage_summary" => {
                let s = load(ctx, a)?;
                Ok(serde_json::to_string_pretty(&export::summary_value(&s)).unwrap_or_default())
            }
            "list_sessions" => {
                let mut s = load(ctx, a)?;
                match a.get("sort").and_then(Value::as_str).unwrap_or("date") {
                    "date" => {}
                    "cost" => s.sort_by(|x, y| y.cost.total_cmp(&x.cost)),
                    "tokens" => s.sort_by_key(|x| std::cmp::Reverse(x.usage.total())),
                    other => return Err(format!("unknown sort '{other}'")),
                }
                let limit = a
                    .get("limit")
                    .and_then(Value::as_u64)
                    .unwrap_or(20)
                    .clamp(1, 200) as usize;
                let list: Vec<Value> = s.iter().take(limit).map(export::session_value).collect();
                Ok(serde_json::to_string_pretty(
                    &json!({"total": s.len(), "returned": list.len(), "sessions": list}),
                )
                .unwrap_or_default())
            }
            "budget_status" => {
                let limit = a
                    .get("budget")
                    .and_then(Value::as_f64)
                    .or_else(|| {
                        std::env::var("MCP_PEEK_BUDGET")
                            .ok()
                            .and_then(|v| v.parse().ok())
                    })
                    .or(ctx.config.cap.budget)
                    .ok_or("pass `budget` (USD), set MCP_PEEK_BUDGET or `mcp-peek config set cap.budget`")?;
                if limit <= 0.0 {
                    return Err("`budget` must be greater than 0".into());
                }
                let period = match a.get("period").and_then(Value::as_str) {
                    Some(p) => Period::from_name(p).ok_or("`period` expects day, week or month")?,
                    None => Period::from_name(&ctx.config.cap.period).unwrap_or(Period::Month),
                };
                let all = scan_with(&ctx.root, &ctx.prices).map_err(|e| e.to_string())?;
                let st = budget::status_with(
                    &all,
                    limit,
                    period,
                    &days_ago(0),
                    f64::from(ctx.config.cap.warn_at.clamp(1, 100)) / 100.0,
                );
                Ok(serde_json::to_string_pretty(&json!({
                    "period": period.label(), "since": st.start, "limit_usd": st.limit, "spent_usd": st.spent,
                    "percent": (st.ratio() * 100.0).round(),
                    "level": match st.level { budget::Level::Ok => "ok", budget::Level::Warn => "warn", budget::Level::Over => "over" },
                    "projected_month_end_usd": st.projected,
                    "summary": st.describe(),
                })).unwrap_or_default())
            }
            "usage_windows" => {
                let s = load(ctx, a)?;
                let now = windows::now_secs();
                let w = |label: &str, secs: u64| {
                    let x = windows::window(&s, now, secs);
                    json!({
                        "window": label, "seconds": secs, "messages": x.messages,
                        "tokens": x.usage.total(), "input": x.usage.input, "output": x.usage.output,
                        "cache_read": x.usage.cache_read, "cache_write": x.usage.cache_write,
                        "cost_usd": x.cost,
                    })
                };
                let peak = windows::peak(&s, now, windows::MONTH, windows::FIVE_HOURS).map(|p| {
                    json!({
                        "cost_usd": p.window.cost, "tokens": p.window.usage.total(),
                        "messages": p.window.messages, "started": windows::ago(now, p.start),
                    })
                });
                Ok(serde_json::to_string_pretty(&json!({
                    "note": "API-equivalent cost. Plan limits are not in local logs; check /usage in Claude Code.",
                    "windows": [
                        w("last_5h", windows::FIVE_HOURS), w("last_24h", windows::DAY),
                        w("last_7d", windows::WEEK), w("last_30d", windows::MONTH),
                    ],
                    "peak_5h_last_30d": peak,
                    "cost_per_5h_bucket_last_7d": windows::buckets(&s, now, windows::FIVE_HOURS, 34),
                })).unwrap_or_default())
            }
            "prices" => {
                let models: Vec<Value> = ctx
                    .prices
                    .models()
                    .into_iter()
                    .map(|(n, p)| json!({"model": n, "input": p.input, "output": p.output, "cache_read": p.cache_read, "cache_write": p.cache_write}))
                    .collect();
                let source = match ctx.prices.age_secs() {
                    Some(a) => format!("LiteLLM cache, {} days old", a / 86400),
                    None => "built-in per-family table".to_string(),
                };
                Ok(serde_json::to_string_pretty(
                    &json!({"unit": "USD per million tokens", "source": source, "models": models}),
                )
                .unwrap_or_default())
            }
            "export" => {
                let f = a
                    .get("format")
                    .and_then(Value::as_str)
                    .ok_or("`format` is required (csv, json or md)")?;
                let f = Format::from_name(f).ok_or("`format` expects csv, json or md")?;
                Ok(f.render(&load(ctx, a)?))
            }
            _ => unreachable!(),
        }
    };
    if ![
        "usage_summary",
        "list_sessions",
        "budget_status",
        "usage_windows",
        "prices",
        "export",
    ]
    .contains(&name)
    {
        return Err((-32602, format!("unknown tool: {name}")));
    }
    Ok(match run() {
        Ok(t) => text(t),
        Err(e) => tool_error(e),
    })
}

fn dispatch(method: &str, params: &Value, ctx: &Ctx) -> Result<Value, RpcErr> {
    match method {
        "initialize" => {
            let asked = params
                .get("protocolVersion")
                .and_then(Value::as_str)
                .unwrap_or("");
            let version = if SUPPORTED.contains(&asked) {
                asked
            } else {
                SUPPORTED[0]
            };
            Ok(json!({
                "protocolVersion": version,
                "capabilities": {"tools": {"listChanged": false}},
                "serverInfo": {"name": "mcp-peek", "version": env!("CARGO_PKG_VERSION")},
                "instructions": "Read-only access to local Claude Code usage logs: tokens, tool calls and estimated USD cost per session, project and model."
            }))
        }
        "ping" => Ok(json!({})),
        "tools/list" => Ok(json!({"tools": tools()})),
        "tools/call" => {
            let name = params
                .get("name")
                .and_then(Value::as_str)
                .ok_or((-32602, "missing tool name".to_string()))?;
            call(ctx, name, params.get("arguments").unwrap_or(&Value::Null))
        }
        _ => Err((-32601, format!("method not found: {method}"))),
    }
}

/// Procesa una línea JSON-RPC. `None` si no hay que responder (notificaciones).
pub fn handle(line: &str, ctx: &Ctx) -> Option<String> {
    let v: Value = match serde_json::from_str(line) {
        Ok(v) => v,
        Err(_) => return Some(err(Value::Null, -32700, "parse error")),
    };
    if !v.is_object() {
        return Some(err(Value::Null, -32600, "invalid request"));
    }
    let Some(method) = v.get("method").and_then(Value::as_str) else {
        // respuestas del cliente: no hacemos pedidos, se ignoran
        return if v.get("result").is_some() || v.get("error").is_some() {
            None
        } else {
            Some(err(
                v.get("id").cloned().unwrap_or(Value::Null),
                -32600,
                "invalid request",
            ))
        };
    };
    let id = v.get("id").cloned()?; // sin id = notificación
    let params = v.get("params").cloned().unwrap_or(Value::Null);
    Some(match dispatch(method, &params, ctx) {
        Ok(r) => ok(id, r),
        Err((code, msg)) => err(id, code, &msg),
    })
}

/// Bucle principal: una línea de entrada, una de salida.
pub fn serve<R: BufRead, W: Write>(input: R, mut output: W, ctx: &Ctx) -> io::Result<()> {
    for line in input.lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        if let Some(resp) = handle(&line, ctx) {
            writeln!(output, "{resp}")?;
            output.flush()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    const LOG: &str = r#"{"type":"assistant","timestamp":"2026-01-02T10:00:00Z","cwd":"/x/proy","message":{"id":"m1","model":"claude-sonnet-5-5","usage":{"input_tokens":10,"output_tokens":5},"content":[{"type":"tool_use","id":"t","name":"Bash"}]}}"#;

    fn ctx() -> (tempfile::TempDir, Ctx) {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("-x-proy");
        std::fs::create_dir(&p).unwrap();
        std::fs::write(p.join("s1.jsonl"), LOG).unwrap();
        let c = Ctx {
            config: crate::config::Config::default(),
            root: d.path().to_path_buf(),
            prices: PriceTable::builtin(),
        };
        (d, c)
    }

    fn rpc(c: &Ctx, req: Value) -> Value {
        serde_json::from_str(&handle(&req.to_string(), c).expect("respuesta")).unwrap()
    }

    fn call_text(c: &Ctx, name: &str, args: Value) -> (String, bool) {
        let r = rpc(
            c,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":name,"arguments":args}}),
        );
        let res = &r["result"];
        (
            res["content"][0]["text"].as_str().unwrap().to_string(),
            res["isError"] == true,
        )
    }

    #[test]
    fn initialize_negotiates_version_and_lists_tools() {
        let (_d, c) = ctx();
        let r = rpc(
            &c,
            json!({"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2024-11-05"}}),
        );
        assert_eq!(r["result"]["protocolVersion"], "2024-11-05");
        assert_eq!(r["result"]["serverInfo"]["name"], "mcp-peek");
        let r = rpc(
            &c,
            json!({"jsonrpc":"2.0","id":2,"method":"initialize","params":{"protocolVersion":"1999-01-01"}}),
        );
        assert_eq!(r["result"]["protocolVersion"], SUPPORTED[0]);
        let r = rpc(&c, json!({"jsonrpc":"2.0","id":3,"method":"tools/list"}));
        let names: Vec<_> = r["result"]["tools"]
            .as_array()
            .unwrap()
            .iter()
            .map(|t| t["name"].as_str().unwrap())
            .collect();
        assert_eq!(
            names,
            [
                "usage_summary",
                "list_sessions",
                "budget_status",
                "usage_windows",
                "prices",
                "export"
            ]
        );
        assert!(r["result"]["tools"][0]["inputSchema"]["properties"]["since"].is_object());
    }

    #[test]
    fn notifications_and_errors() {
        let (_d, c) = ctx();
        assert!(
            handle(
                r#"{"jsonrpc":"2.0","method":"notifications/initialized"}"#,
                &c
            )
            .is_none()
        );
        assert!(handle(r#"{"jsonrpc":"2.0","id":9,"result":{}}"#, &c).is_none());
        assert_eq!(
            rpc(&c, json!({"jsonrpc":"2.0","id":1,"method":"nope"}))["error"]["code"],
            -32601
        );
        let bad: Value = serde_json::from_str(&handle("{no json", &c).unwrap()).unwrap();
        assert_eq!(
            (bad["error"]["code"].clone(), bad["id"].clone()),
            (json!(-32700), Value::Null)
        );
        let r = rpc(
            &c,
            json!({"jsonrpc":"2.0","id":1,"method":"tools/call","params":{"name":"borrar_todo"}}),
        );
        assert_eq!(r["error"]["code"], -32602);
        assert_eq!(
            rpc(&c, json!({"jsonrpc":"2.0","id":5,"method":"ping"}))["result"],
            json!({})
        );
    }

    #[test]
    fn tools_return_data() {
        let (_d, c) = ctx();
        let (t, e) = call_text(&c, "usage_summary", json!({}));
        assert!(!e);
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["sessions"], 1);
        assert_eq!(v["tools"][0]["name"], "Bash");
        let (t, _) = call_text(&c, "list_sessions", json!({"limit": 5, "sort": "cost"}));
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(
            (v["total"].clone(), v["sessions"][0]["project"].clone()),
            (json!(1), json!("proy"))
        );
        let (t, _) = call_text(&c, "export", json!({"format": "csv"}));
        assert!(t.starts_with("id,project"));
        let (t, _) = call_text(&c, "prices", json!({}));
        assert!(t.contains("built-in"));
        let (t, e) = call_text(&c, "usage_summary", json!({"project": "otro"}));
        assert!(!e && serde_json::from_str::<Value>(&t).unwrap()["sessions"] == 0);
    }

    #[test]
    fn usage_windows_tool_reports_windows_and_disclaimer() {
        let (_d, c) = ctx();
        let (t, e) = call_text(&c, "usage_windows", json!({}));
        assert!(!e);
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(v["windows"].as_array().unwrap().len(), 4);
        assert_eq!(v["windows"][0]["window"], "last_5h");
        assert_eq!(
            v["cost_per_5h_bucket_last_7d"].as_array().unwrap().len(),
            34
        );
        assert!(v["note"].as_str().unwrap().contains("/usage"));
        assert!(v["peak_5h_last_30d"].is_null(), "el log de prueba es viejo");
    }

    #[test]
    fn tool_errors_are_reported_not_fatal() {
        let (_d, c) = ctx();
        assert!(call_text(&c, "usage_summary", json!({"since": "ayer"})).1);
        assert!(call_text(&c, "export", json!({})).1);
        assert!(call_text(&c, "list_sessions", json!({"sort": "mood"})).1);
        assert!(call_text(&c, "budget_status", json!({"budget": 0})).1);
        let (t, e) = call_text(&c, "budget_status", json!({"budget": 5, "period": "week"}));
        assert!(!e);
        let v: Value = serde_json::from_str(&t).unwrap();
        assert_eq!(
            (v["level"].clone(), v["period"].clone()),
            (json!("ok"), json!("7 días"))
        );
        let bad = Ctx {
            config: crate::config::Config::default(),
            root: "/no/existe".into(),
            prices: PriceTable::builtin(),
        };
        assert!(call_text(&bad, "usage_summary", json!({})).1);
    }

    #[test]
    fn serve_loop_answers_requests_only() {
        let (_d, c) = ctx();
        let input = concat!(
            "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"ping\"}\n",
            "\n",
            "{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"}\n",
            "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\"}\n"
        );
        let mut out = Vec::new();
        serve(Cursor::new(input), &mut out, &c).unwrap();
        let lines: Vec<_> = String::from_utf8(out)
            .unwrap()
            .lines()
            .map(String::from)
            .collect();
        assert_eq!(lines.len(), 2);
        assert!(lines[1].contains("usage_summary"));
    }

    #[test]
    fn truncates_huge_text() {
        let big = "é".repeat(MAX_TEXT);
        let t = text(big)["content"][0]["text"]
            .as_str()
            .unwrap()
            .to_string();
        assert!(t.contains("truncado") && t.len() < MAX_TEXT + 100);
    }
}
