use anyhow::{Context, Result, bail};
use clap::Parser;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use mcp_peek::budget::{Banner as Budget, Level};
use mcp_peek::config::{self, Config, Mode};
use mcp_peek::export::Format;
use mcp_peek::windows::{self as win, Peak, Window};
use mcp_peek::{
    Group, PriceTable, Session, Summary, daily, days_ago, default_root, filter, human, parse_since,
    pricing::Source, scan_with, summarize,
};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout, Rect},
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Paragraph, Row, Sparkline, Table, TableState, Tabs},
};
use std::path::PathBuf;

#[derive(clap::Subcommand)]
enum Cmd {
    /// Servidor MCP por stdio (solo lectura) para Claude Code, Claude Desktop y otros clientes MCP
    Serve {
        /// Permitir bajar los precios de la red si la caché está vencida (por defecto, offline)
        #[arg(long)]
        online: bool,
    },
    /// Ver o cambiar la configuración (modo info / cap / plan, tope, colores...)
    Config {
        #[command(subcommand)]
        action: Option<ConfigCmd>,
    },
}

#[derive(clap::Subcommand, Clone)]
enum ConfigCmd {
    /// Mostrar la configuración actual (por defecto)
    Show,
    /// Mostrar la ruta del archivo de configuración
    Path,
    /// Crear el archivo con los valores por defecto, si no existe
    Init,
    /// Cambiar un valor: mcp-peek config set mode cap
    Set {
        /// Clave, por ejemplo mode, cap.budget, plan.monthly_price, display.color
        key: String,
        /// Valor nuevo
        #[arg(allow_hyphen_values = true)]
        value: String,
    },
}

/// Mirá cuánto gastan tus sesiones de Claude Code.
#[derive(Parser)]
#[command(version, about)]
struct Args {
    #[command(subcommand)]
    cmd: Option<Cmd>,
    /// Carpeta con los logs (por defecto ~/.claude/projects)
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Imprimir un resumen en texto y salir (sin TUI)
    #[arg(long)]
    summary: bool,
    /// Exportar sin TUI: csv, json o md (a stdout, o a un archivo con -o)
    #[arg(long, value_name = "FORMATO")]
    export: Option<String>,
    /// Archivo de salida para --export
    #[arg(short, long, requires = "export")]
    output: Option<PathBuf>,
    /// Solo sesiones desde hace N días (7d) o desde una fecha (2026-12-01)
    #[arg(long)]
    since: Option<String>,
    /// Solo proyectos cuyo nombre contenga este texto
    #[arg(long)]
    project: Option<String>,
    /// Mostrar en la terminal los precios en uso (USD por millón de tokens) y salir
    #[arg(long)]
    prices: bool,
    /// Descargar los precios ahora y salir
    #[arg(long)]
    update_prices: bool,
    /// No usar la red (usa la caché de precios o los built-in)
    #[arg(long)]
    offline: bool,
    /// Presupuesto en USD (o variable MCP_PEEK_BUDGET): muestra una barra y alerta al 80% y al 100%
    #[arg(long, env = "MCP_PEEK_BUDGET")]
    budget: Option<f64>,
    /// Período del presupuesto: day, week (7 días) o month (por defecto)
    #[arg(long, env = "MCP_PEEK_BUDGET_PERIOD")]
    budget_period: Option<String>,
    /// Sin TUI: imprime el estado del presupuesto y sale con 0 (ok), 1 (cerca) o 2 (excedido)
    #[arg(long)]
    check_budget: bool,
    /// Con --check-budget: además manda una notificación de escritorio si hay alerta
    #[arg(long, requires = "check_budget")]
    notify: bool,
    /// Colores en la salida de texto: auto (por defecto), always o never. Los exports nunca llevan color
    #[arg(long)]
    color: Option<String>,
    /// Filas por sección en --summary
    #[arg(long)]
    top: Option<usize>,
}

// Paleta Tokyo Night
const BLUE: Color = Color::Rgb(122, 162, 247);
const CYAN: Color = Color::Rgb(125, 207, 255);
const PURPLE: Color = Color::Rgb(187, 154, 247);
const GREEN: Color = Color::Rgb(158, 206, 106);
const YELLOW: Color = Color::Rgb(224, 175, 104);
const RED: Color = Color::Rgb(247, 118, 142);
const DIM: Color = Color::Rgb(86, 95, 137);
const FG: Color = Color::Rgb(192, 202, 245);
const SEL: Color = Color::Rgb(41, 46, 66);

#[derive(Clone, Copy, PartialEq)]
enum SortBy {
    Date,
    Cost,
    Tokens,
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Sessions,
    Projects,
    Models,
    Tools,
    Windows,
}

const TABS: [(&str, Tab); 5] = [
    ("Sesiones", Tab::Sessions),
    ("Proyectos", Tab::Projects),
    ("Modelos", Tab::Models),
    ("Herramientas", Tab::Tools),
    ("Ventanas", Tab::Windows),
];

struct App {
    note: String,
    budget: Option<Budget>,
    mode: Mode,
    cap_b: Option<Budget>,
    plan_b: Option<Budget>,
    cfg: Config,
    all: Vec<Session>,
    view: Vec<Session>,
    sum: Summary,
    daily: Vec<Group>,
    windows: Vec<(&'static str, Window)>,
    peak: Option<Peak>,
    state: TableState,
    sort: SortBy,
    tab: Tab,
    filter: String,
    typing: bool,
    msg: String,
    quit: bool,
}

impl App {
    fn new(all: Vec<Session>, note: String, budget: Option<Budget>) -> App {
        let mut a = App {
            note,
            budget,
            mode: Mode::Info,
            cap_b: None,
            plan_b: None,
            cfg: Config::default(),
            all,
            view: vec![],
            sum: Summary::default(),
            daily: vec![],
            windows: vec![],
            peak: None,
            state: TableState::default(),
            sort: SortBy::Date,
            tab: Tab::Sessions,
            filter: String::new(),
            typing: false,
            msg: String::new(),
            quit: false,
        };
        a.apply();
        a
    }

    /// Recalcula la vista (filtro + orden) y los agregados.
    fn apply(&mut self) {
        let f = self.filter.to_lowercase();
        self.view = self
            .all
            .iter()
            .filter(|s| f.is_empty() || s.project.to_lowercase().contains(&f))
            .cloned()
            .collect();
        match self.sort {
            SortBy::Date => self.view.sort_by(|a, b| b.ended.cmp(&a.ended)),
            SortBy::Cost => self.view.sort_by(|a, b| b.cost.total_cmp(&a.cost)),
            SortBy::Tokens => self
                .view
                .sort_by_key(|s| std::cmp::Reverse(s.usage.total())),
        }
        self.sum = summarize(&self.view);
        self.daily = daily(&self.view);
        let now = win::now_secs();
        self.windows = vec![
            ("Últimas 5 h", win::window(&self.view, now, win::FIVE_HOURS)),
            ("Últimas 24 h", win::window(&self.view, now, win::DAY)),
            ("Últimos 7 días", win::window(&self.view, now, win::WEEK)),
            ("Últimos 30 días", win::window(&self.view, now, win::MONTH)),
        ];
        self.peak = win::peak(&self.view, now, win::MONTH, win::FIVE_HOURS);
        let n = self.rows_len();
        let i = self.state.selected().unwrap_or(0).min(n.saturating_sub(1));
        self.state.select((n > 0).then_some(i));
    }

    fn rows_len(&self) -> usize {
        match self.tab {
            Tab::Sessions => self.view.len(),
            Tab::Projects => self.sum.by_project.len(),
            Tab::Models => self.sum.by_model.len(),
            Tab::Tools => self.sum.tools.len(),
            Tab::Windows => self.windows.len(),
        }
    }

    fn mv(&mut self, d: isize) {
        let n = self.rows_len();
        if n > 0 {
            let i = self.state.selected().unwrap_or(0) as isize + d;
            self.state.select(Some(i.clamp(0, n as isize - 1) as usize));
        }
    }

    /// Guarda la config y los banners de cada modo para poder cambiar de modo con `m`.
    fn setup(&mut self, cfg: Config, cap: Option<Budget>, plan: Option<Budget>) {
        self.mode = cfg.mode;
        self.cfg = cfg;
        self.cap_b = cap;
        self.plan_b = plan;
    }

    /// Pasa al modo siguiente (info → cap → plan) y actualiza la barra. No guarda en disco.
    fn next_mode(&mut self) {
        self.mode = self.mode.next();
        self.cfg.mode = self.mode;
        self.budget = match self.mode {
            Mode::Info => None,
            Mode::Cap => self.cap_b.clone(),
            Mode::Plan => self.plan_b.clone(),
        };
    }

    fn set_tab(&mut self, t: Tab) {
        self.tab = t;
        self.state.select((self.rows_len() > 0).then_some(0));
    }

    fn export(&mut self, f: Format) {
        let name = format!("mcp-peek-{}.{}", days_ago(0), f.ext());
        self.msg = match std::fs::write(&name, f.render(&self.view)) {
            Ok(()) => format!("✔ exportado {} ({} sesiones)", name, self.view.len()),
            Err(e) => format!("✘ no pude escribir {name}: {e}"),
        };
    }
}

fn short_date(s: &str) -> String {
    s.get(..16).unwrap_or(s).replace('T', " ")
}

fn cost_color(c: f64) -> Color {
    if c < 1.0 {
        GREEN
    } else if c < 10.0 {
        YELLOW
    } else {
        RED
    }
}

fn bar(v: f64, max: f64, width: usize) -> String {
    let n = if max > 0.0 {
        ((v / max) * width as f64).round() as usize
    } else {
        0
    };
    let n = n.min(width);
    format!("{}{}", "█".repeat(n), "░".repeat(width - n))
}

fn card(title: &str, value: String, color: Color) -> Paragraph<'static> {
    Paragraph::new(Line::from(Span::styled(
        value,
        Style::new().fg(color).add_modifier(Modifier::BOLD),
    )))
    .centered()
    .block(
        Block::bordered()
            .border_type(BorderType::Rounded)
            .border_style(Style::new().fg(DIM))
            .title(Span::styled(format!(" {title} "), Style::new().fg(BLUE))),
    )
}

fn header_style() -> Style {
    Style::new().fg(CYAN).add_modifier(Modifier::BOLD)
}

fn main_table(app: &App) -> (Table<'static>, String) {
    let max_cost = |it: &mut dyn Iterator<Item = f64>| it.fold(0.0_f64, f64::max);
    let cost_cell = |c: f64| {
        Cell::from(format!("{:>9}", format!("${c:.2}"))).style(Style::new().fg(cost_color(c)))
    };
    let (rows, widths, head, title): (Vec<Row>, Vec<Constraint>, Vec<&str>, String) = match app.tab
    {
        Tab::Sessions => {
            let mx = max_cost(&mut app.view.iter().map(|s| s.cost));
            let rows = app
                .view
                .iter()
                .map(|s| {
                    Row::new(vec![
                        Cell::from(short_date(&s.ended)).style(Style::new().fg(DIM)),
                        Cell::from(s.project.clone()).style(Style::new().fg(FG)),
                        Cell::from(s.messages.to_string()),
                        Cell::from(human(s.usage.total())).style(Style::new().fg(PURPLE)),
                        Cell::from(s.tool_calls().to_string()),
                        cost_cell(s.cost),
                        Cell::from(bar(s.cost, mx, 12)).style(Style::new().fg(cost_color(s.cost))),
                    ])
                })
                .collect();
            let sort = match app.sort {
                SortBy::Date => "fecha",
                SortBy::Cost => "costo",
                SortBy::Tokens => "tokens",
            };
            (
                rows,
                vec![
                    Constraint::Length(17),
                    Constraint::Min(14),
                    Constraint::Length(6),
                    Constraint::Length(9),
                    Constraint::Length(6),
                    Constraint::Length(10),
                    Constraint::Length(13),
                ],
                vec!["Fin", "Proyecto", "Msgs", "Tokens", "Tools", "Costo~", ""],
                format!(" sesiones · orden: {sort} "),
            )
        }
        Tab::Projects | Tab::Models => {
            let (v, t) = if app.tab == Tab::Projects {
                (&app.sum.by_project, " proyectos ")
            } else {
                (&app.sum.by_model, " modelos ")
            };
            let mx = max_cost(&mut v.iter().map(|g| g.cost));
            let rows = v
                .iter()
                .map(|g| {
                    Row::new(vec![
                        Cell::from(g.name.clone()).style(Style::new().fg(FG)),
                        Cell::from(g.sessions.to_string()),
                        Cell::from(human(g.usage.total())).style(Style::new().fg(PURPLE)),
                        cost_cell(g.cost),
                        Cell::from(bar(g.cost, mx, 16)).style(Style::new().fg(cost_color(g.cost))),
                    ])
                })
                .collect();
            (
                rows,
                vec![
                    Constraint::Min(16),
                    Constraint::Length(6),
                    Constraint::Length(9),
                    Constraint::Length(10),
                    Constraint::Length(17),
                ],
                vec!["Nombre", "Ses", "Tokens", "Costo~", ""],
                t.to_string(),
            )
        }
        Tab::Tools => {
            let mx = app.sum.tools.first().map_or(0, |t| t.1) as f64;
            let rows = app
                .sum
                .tools
                .iter()
                .map(|(n, c)| {
                    Row::new(vec![
                        Cell::from(n.clone()).style(Style::new().fg(FG)),
                        Cell::from(c.to_string()).style(Style::new().fg(YELLOW)),
                        Cell::from(bar(*c as f64, mx, 24)).style(Style::new().fg(BLUE)),
                    ])
                })
                .collect();
            (
                rows,
                vec![
                    Constraint::Min(18),
                    Constraint::Length(8),
                    Constraint::Length(26),
                ],
                vec!["Herramienta", "Llamadas", ""],
                " herramientas ".to_string(),
            )
        }
        Tab::Windows => {
            let mx = app
                .windows
                .iter()
                .map(|(_, w)| w.cost)
                .fold(0.0_f64, f64::max);
            let rows = app
                .windows
                .iter()
                .map(|(name, w)| {
                    Row::new(vec![
                        Cell::from(*name).style(Style::new().fg(FG)),
                        Cell::from(w.messages.to_string()),
                        Cell::from(human(w.usage.total())).style(Style::new().fg(PURPLE)),
                        cost_cell(w.cost),
                        Cell::from(bar(w.cost, mx, 16)).style(Style::new().fg(cost_color(w.cost))),
                    ])
                })
                .collect();
            let title = match &app.peak {
                Some(p) => format!(
                    " ventanas · pico de 5 h: ${:.2} ({}) ",
                    p.window.cost,
                    win::ago(win::now_secs(), p.start)
                ),
                None => " ventanas ".to_string(),
            };
            (
                rows,
                vec![
                    Constraint::Min(18),
                    Constraint::Length(7),
                    Constraint::Length(10),
                    Constraint::Length(10),
                    Constraint::Length(17),
                ],
                vec!["Período", "Msgs", "Tokens", "Costo~", ""],
                title,
            )
        }
    };
    let table = Table::new(rows, widths)
        .header(Row::new(head).style(header_style()))
        .block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(BLUE))
                .title(Span::styled(title.clone(), Style::new().fg(CYAN))),
        )
        .row_highlight_style(Style::new().bg(SEL).add_modifier(Modifier::BOLD))
        .highlight_symbol("▶ ");
    (table, title)
}

/// Panel de detalle de la pestaña Ventanas: uso reciente frente a tu propio pico.
fn windows_detail(app: &App) -> Vec<Line<'static>> {
    let now5 = app.windows.first().map_or(0.0, |(_, w)| w.cost);
    let mut l = vec![Line::from(Span::styled(
        "uso reciente vs tu propio pico",
        Style::new().fg(CYAN),
    ))];
    match &app.peak {
        Some(p) if p.window.cost > 0.0 => {
            l.push(Line::from(Span::styled(
                format!(
                    "últimas 5 h: ${now5:.2}  ·  pico de 5 h: ${:.2}",
                    p.window.cost
                ),
                Style::new().fg(FG),
            )));
            l.push(Line::from(vec![
                Span::styled(bar(now5, p.window.cost, 24), Style::new().fg(BLUE)),
                Span::styled(
                    format!(" {:.0}% de tu pico", now5 / p.window.cost * 100.0),
                    Style::new().fg(DIM),
                ),
            ]));
        }
        _ => l.push(Line::from(Span::styled(
            "sin actividad en los últimos 30 días",
            Style::new().fg(DIM),
        ))),
    }
    l.push(Line::from(Span::styled(
        "referencia: tu límite real no está en los logs.",
        Style::new().fg(DIM),
    )));
    l.push(Line::from(Span::styled(
        "Mirá /usage dentro de Claude Code.",
        Style::new().fg(DIM),
    )));
    l
}

fn detail_lines(app: &App) -> Vec<Line<'static>> {
    if app.tab == Tab::Windows {
        return windows_detail(app);
    }
    let u = match (app.tab, app.state.selected().and_then(|i| app.view.get(i))) {
        (Tab::Sessions, Some(s)) => &s.usage,
        _ => &app.sum.usage,
    };
    let total = u.total().max(1) as f64;
    let comp = |name: &str, v: u64, c: Color| {
        Line::from(vec![
            Span::styled(format!("{name:<12}"), Style::new().fg(DIM)),
            Span::styled(format!("{:>8} ", human(v)), Style::new().fg(FG)),
            Span::styled(bar(v as f64, total, 16), Style::new().fg(c)),
            Span::styled(
                format!(" {:>4.1}%", v as f64 / total * 100.0),
                Style::new().fg(DIM),
            ),
        ])
    };
    let mut lines = vec![];
    if let (Tab::Sessions, Some(s)) = (app.tab, app.state.selected().and_then(|i| app.view.get(i)))
    {
        lines.push(Line::from(vec![
            Span::styled(
                s.project.clone(),
                Style::new().fg(CYAN).add_modifier(Modifier::BOLD),
            ),
            Span::styled(format!("  {}", s.model), Style::new().fg(PURPLE)),
        ]));
        lines.push(Line::from(Span::styled(
            format!("{}  →  {}", short_date(&s.started), short_date(&s.ended)),
            Style::new().fg(DIM),
        )));
    } else {
        lines.push(Line::from(Span::styled(
            "composición total de tokens",
            Style::new().fg(CYAN),
        )));
    }
    lines.push(comp("input", u.input, BLUE));
    lines.push(comp("output", u.output, GREEN));
    lines.push(comp("cache-read", u.cache_read, PURPLE));
    lines.push(comp("cache-write", u.cache_write, YELLOW));
    if let (Tab::Sessions, Some(s)) = (app.tab, app.state.selected().and_then(|i| app.view.get(i)))
    {
        let mut t: Vec<_> = s.tools.iter().collect();
        t.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
        let tools = t
            .iter()
            .take(5)
            .map(|(n, c)| format!("{n} {c}"))
            .collect::<Vec<_>>()
            .join(" · ");
        lines.push(Line::from(Span::styled(
            format!("tools: {tools}"),
            Style::new().fg(YELLOW),
        )));
    }
    lines
}

fn draw(f: &mut Frame, app: &mut App) {
    let [tabs_a, cards_a, budget_a, mid, bottom, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(3),
        Constraint::Length(u16::from(app.budget.is_some())),
        Constraint::Min(6),
        Constraint::Length(9),
        Constraint::Length(1),
    ])
    .areas(f.area());

    // pestañas + filtro
    let idx = TABS.iter().position(|(_, t)| *t == app.tab).unwrap_or(0);
    let [tabs_l, filt_a] =
        Layout::horizontal([Constraint::Min(30), Constraint::Length(28)]).areas(tabs_a);
    f.render_widget(
        Tabs::new(TABS.iter().map(|(n, _)| *n))
            .select(idx)
            .style(Style::new().fg(DIM))
            .highlight_style(
                Style::new()
                    .fg(CYAN)
                    .add_modifier(Modifier::BOLD | Modifier::UNDERLINED),
            )
            .divider(" │ "),
        tabs_l,
    );
    let filt = if app.typing {
        Line::from(vec![
            Span::styled("/ ", Style::new().fg(YELLOW)),
            Span::raw(format!("{}▌", app.filter)),
        ])
    } else if app.filter.is_empty() {
        Line::from(Span::styled("/ para filtrar", Style::new().fg(DIM)))
    } else {
        Line::from(Span::styled(
            format!("filtro: {}", app.filter),
            Style::new().fg(YELLOW),
        ))
    };
    f.render_widget(Paragraph::new(filt).right_aligned(), filt_a);

    // tarjetas
    let cards = Layout::horizontal([Constraint::Ratio(1, 4); 4]).split(cards_a);
    let u = &app.sum.usage;
    let ctx = (u.input + u.cache_read + u.cache_write).max(1) as f64;
    f.render_widget(
        card("Sesiones", app.sum.sessions.to_string(), CYAN),
        cards[0],
    );
    f.render_widget(card("Tokens", human(u.total()), PURPLE), cards[1]);
    f.render_widget(
        card(
            "Costo estimado",
            format!("${:.2}", app.sum.cost),
            cost_color(app.sum.cost / 10.0),
        ),
        cards[2],
    );
    f.render_widget(
        card(
            "Cache hit",
            format!("{:.0}%", u.cache_read as f64 / ctx * 100.0),
            GREEN,
        ),
        cards[3],
    );

    // presupuesto
    if let Some(b) = &app.budget {
        let color = match b.level {
            Level::Ok => GREEN,
            Level::Warn => YELLOW,
            Level::Over => RED,
        };
        let ratio = b.ratio();
        let width = 30;
        let filled = ((ratio.min(1.0)) * width as f64).round() as usize;
        f.render_widget(
            Paragraph::new(Line::from(vec![
                Span::styled(" ", Style::new()),
                Span::styled("█".repeat(filled), Style::new().fg(color)),
                Span::styled("░".repeat(width - filled), Style::new().fg(DIM)),
                Span::styled(
                    format!("  {}", b.describe()),
                    Style::new().fg(color).add_modifier(Modifier::BOLD),
                ),
            ])),
            budget_a,
        );
    }

    // tabla principal
    let (table, _) = main_table(app);
    f.render_stateful_widget(table, mid, &mut app.state);

    // detalle + sparkline
    let [det_a, spark_a]: [Rect; 2] =
        Layout::horizontal([Constraint::Percentage(55), Constraint::Percentage(45)]).areas(bottom);
    f.render_widget(
        Paragraph::new(detail_lines(app)).block(
            Block::bordered()
                .border_type(BorderType::Rounded)
                .border_style(Style::new().fg(DIM))
                .title(Span::styled(" detalle ", Style::new().fg(CYAN))),
        ),
        det_a,
    );
    let last: Vec<_> = app.daily.iter().rev().take(40).rev().collect();
    let data: Vec<u64> = last.iter().map(|g| (g.cost * 100.0) as u64).collect();
    let peak = last.iter().map(|g| g.cost).fold(0.0_f64, f64::max);
    f.render_widget(
        Sparkline::default()
            .data(data)
            .style(Style::new().fg(BLUE))
            .block(
                Block::bordered()
                    .border_type(BorderType::Rounded)
                    .border_style(Style::new().fg(DIM))
                    .title(Span::styled(
                        format!(" costo diario · {} días · pico ${peak:.2} ", last.len()),
                        Style::new().fg(CYAN),
                    )),
            ),
        spark_a,
    );

    let help_line = if !app.msg.is_empty() {
        Line::from(Span::styled(app.msg.clone(), Style::new().fg(GREEN)))
    } else {
        Line::from(Span::styled(
            format!(
                "tab/1-5 vista · j/k mover · s orden · / filtrar · m modo:{} · e csv · E json · M md · q salir · {}",
                app.mode.name(),
                app.note
            ),
            Style::new().fg(DIM),
        ))
    };
    f.render_widget(Paragraph::new(help_line), help);
}

fn run(term: &mut DefaultTerminal, mut app: App) -> Result<()> {
    while !app.quit {
        term.draw(|f| draw(f, &mut app))?;
        let Event::Key(k) = event::read()? else {
            continue;
        };
        if k.kind != KeyEventKind::Press {
            continue;
        }
        app.msg.clear();
        if app.typing {
            match k.code {
                KeyCode::Enter => app.typing = false,
                KeyCode::Esc => {
                    app.typing = false;
                    app.filter.clear();
                    app.apply();
                }
                KeyCode::Backspace => {
                    app.filter.pop();
                    app.apply();
                }
                KeyCode::Char(c) => {
                    app.filter.push(c);
                    app.apply();
                }
                _ => {}
            }
            continue;
        }
        match k.code {
            KeyCode::Char('q') | KeyCode::Esc => app.quit = true,
            KeyCode::Char('j') | KeyCode::Down => app.mv(1),
            KeyCode::Char('k') | KeyCode::Up => app.mv(-1),
            KeyCode::PageDown => app.mv(10),
            KeyCode::PageUp => app.mv(-10),
            KeyCode::Char('g') | KeyCode::Home => app.state.select(Some(0)),
            KeyCode::Char('G') | KeyCode::End => app.state.select(app.rows_len().checked_sub(1)),
            KeyCode::Char('/') => app.typing = true,
            KeyCode::Char('1') => app.set_tab(Tab::Sessions),
            KeyCode::Char('2') => app.set_tab(Tab::Projects),
            KeyCode::Char('3') => app.set_tab(Tab::Models),
            KeyCode::Char('4') => app.set_tab(Tab::Tools),
            KeyCode::Char('5') => app.set_tab(Tab::Windows),
            KeyCode::Tab | KeyCode::Right | KeyCode::Char('l') => {
                let i = TABS.iter().position(|(_, t)| *t == app.tab).unwrap_or(0);
                app.set_tab(TABS[(i + 1) % TABS.len()].1);
            }
            KeyCode::BackTab | KeyCode::Left | KeyCode::Char('h') => {
                let i = TABS.iter().position(|(_, t)| *t == app.tab).unwrap_or(0);
                app.set_tab(TABS[(i + TABS.len() - 1) % TABS.len()].1);
            }
            KeyCode::Char('s') => {
                app.sort = match app.sort {
                    SortBy::Date => SortBy::Cost,
                    SortBy::Cost => SortBy::Tokens,
                    SortBy::Tokens => SortBy::Date,
                };
                app.apply();
            }
            KeyCode::Char('m') => {
                app.next_mode();
                app.msg = match (app.cfg.save(), app.cfg.missing_hint()) {
                    (_, Some(h)) => format!("modo {}: {h}", app.mode.name()),
                    (Ok(_), None) => format!("modo {} (guardado)", app.mode.name()),
                    (Err(e), None) => format!("modo {} (no pude guardar: {e})", app.mode.name()),
                };
            }
            KeyCode::Char('e') => app.export(Format::Csv),
            KeyCode::Char('E') => app.export(Format::Json),
            KeyCode::Char('M') => app.export(Format::Markdown),
            _ => {}
        }
    }
    Ok(())
}

type Rgb = (u8, u8, u8);
const A_BLUE: Rgb = (122, 162, 247);
const A_CYAN: Rgb = (125, 207, 255);
const A_PURPLE: Rgb = (187, 154, 247);
const A_GREEN: Rgb = (158, 206, 106);
const A_YELLOW: Rgb = (224, 175, 104);
const A_RED: Rgb = (247, 118, 142);
const A_DIM: Rgb = (86, 95, 137);

/// Colorea texto con ANSI truecolor; apagado, devuelve el texto tal cual.
#[derive(Clone, Copy)]
struct Paint(bool);

impl Paint {
    fn c(self, rgb: Rgb, s: impl std::fmt::Display) -> String {
        if self.0 {
            format!("\x1b[38;2;{};{};{}m{s}\x1b[0m", rgb.0, rgb.1, rgb.2)
        } else {
            s.to_string()
        }
    }
    fn b(self, rgb: Rgb, s: impl std::fmt::Display) -> String {
        if self.0 {
            format!("\x1b[1;38;2;{};{};{}m{s}\x1b[0m", rgb.0, rgb.1, rgb.2)
        } else {
            s.to_string()
        }
    }
}

fn cost_rgb(c: f64) -> Rgb {
    if c < 1.0 {
        A_GREEN
    } else if c < 10.0 {
        A_YELLOW
    } else {
        A_RED
    }
}

fn level_rgb(l: Level) -> Rgb {
    match l {
        Level::Ok => A_GREEN,
        Level::Warn => A_YELLOW,
        Level::Over => A_RED,
    }
}

/// `auto` colorea solo si stdout es una terminal, no hay NO_COLOR y TERM no es dumb.
fn paint_for(mode: &str) -> Result<Paint> {
    use std::io::IsTerminal;
    Ok(Paint(match mode {
        "always" => true,
        "never" => false,
        "auto" => {
            std::io::stdout().is_terminal()
                && std::env::var_os("NO_COLOR").is_none()
                && std::env::var("TERM").map_or(true, |t| t != "dumb")
        }
        _ => bail!("--color espera auto, always o never"),
    }))
}

/// Escribe a stdout sin entrar en pánico si cortan el pipe (`| head`).
fn out(s: &str) {
    use std::io::Write;
    let _ = std::io::stdout().write_all(s.as_bytes());
}

fn summary_text(
    sessions: &[Session],
    note: &str,
    top: usize,
    budget: Option<&Budget>,
    p: Paint,
) -> String {
    use std::fmt::Write as _;
    let sum = mcp_peek::summarize(sessions);
    let u = &sum.usage;
    let mut o = String::new();
    let _ = writeln!(
        o,
        "{}  {}",
        p.b(A_CYAN, "RESUMEN"),
        p.c(A_DIM, format!("({note})"))
    );
    if let Some(b) = budget {
        let _ = writeln!(o, "{}", p.b(level_rgb(b.level), b.describe()));
    }
    let _ = writeln!(
        o,
        "{} sesiones · {} mensajes · {} tokens · costo estimado {}",
        p.c(A_CYAN, sum.sessions),
        sum.messages,
        p.c(A_PURPLE, human(u.total())),
        p.b(A_YELLOW, format!("${:.2}", sum.cost))
    );
    let _ = writeln!(
        o,
        "tokens: in {} · out {} · cache-read {} · cache-write {}\n",
        p.c(A_BLUE, human(u.input)),
        p.c(A_GREEN, human(u.output)),
        p.c(A_PURPLE, human(u.cache_read)),
        p.c(A_YELLOW, human(u.cache_write))
    );
    let now = win::now_secs();
    let pk = win::peak(sessions, now, win::MONTH, win::FIVE_HOURS);
    let _ = writeln!(o, "{}", p.b(A_BLUE, "VENTANAS (a precio API)"));
    for (name, secs) in [
        ("últimas 5 h", win::FIVE_HOURS),
        ("últimas 24 h", win::DAY),
        ("últimos 7 días", win::WEEK),
    ] {
        let w = win::window(sessions, now, secs);
        let rel = match (&pk, secs == win::FIVE_HOURS) {
            (Some(k), true) if k.window.cost > 0.0 => {
                format!("  {:.0}% de tu pico de 5 h", w.cost / k.window.cost * 100.0)
            }
            _ => String::new(),
        };
        let _ = writeln!(
            o,
            "  {} {} {}{}",
            format_args!("{name:<16}"),
            p.c(A_PURPLE, format!("{:>8} tok", human(w.usage.total()))),
            p.c(cost_rgb(w.cost), format!("${:>8.2}", w.cost)),
            p.c(A_DIM, rel)
        );
    }
    if let Some(k) = pk {
        let _ = writeln!(
            o,
            "  {}",
            p.c(
                A_DIM,
                format!(
                    "pico de 5 h (30 días): ${:.2}, {}",
                    k.window.cost,
                    win::ago(now, k.start)
                )
            )
        );
    }
    let _ = writeln!(
        o,
        "  {}\n",
        p.c(
            A_DIM,
            "referencia: tu límite real no está en los logs; mirá /usage en Claude Code"
        )
    );
    let group = |o: &mut String, title: &str, v: &[Group]| {
        let _ = writeln!(o, "{}", p.b(A_BLUE, title));
        let mx = v.first().map_or(0.0, |g| g.cost);
        for g in v.iter().take(top) {
            let _ = writeln!(
                o,
                "  {} {} {} {} {}",
                format_args!("{:<30}", g.name),
                p.c(A_DIM, format!("{:>3} ses", g.sessions)),
                p.c(A_PURPLE, format!("{:>8} tok", human(g.usage.total()))),
                p.c(cost_rgb(g.cost), format!("${:>8.2}", g.cost)),
                p.c(cost_rgb(g.cost), bar(g.cost, mx, 12))
            );
        }
        o.push('\n');
    };
    group(&mut o, "POR PROYECTO", &sum.by_project);
    group(&mut o, "POR MODELO", &sum.by_model);
    let _ = writeln!(o, "{}", p.b(A_BLUE, "HERRAMIENTAS MÁS USADAS"));
    let mx = sum.tools.first().map_or(0, |t| t.1) as f64;
    for (t, n) in sum.tools.iter().take(top) {
        let _ = writeln!(
            o,
            "  {} {} {}",
            format_args!("{t:<30}"),
            p.c(A_YELLOW, format!("{n:>6}")),
            p.c(A_BLUE, bar(*n as f64, mx, 12))
        );
    }
    let _ = writeln!(o, "\n{}", p.b(A_BLUE, "ÚLTIMAS SESIONES"));
    for s in sessions.iter().take(top) {
        let _ = writeln!(
            o,
            "  {}  {} {} {} {} {}",
            p.c(A_DIM, short_date(&s.ended)),
            format_args!("{:<22}", s.project),
            format_args!("{:>5} msgs", s.messages),
            p.c(A_PURPLE, format!("{:>8} tok", human(s.usage.total()))),
            format_args!("{:>4} tools", s.tool_calls()),
            p.c(cost_rgb(s.cost), format!("${:.2}", s.cost))
        );
    }
    o
}

fn prices_text(t: &PriceTable, p: Paint) -> String {
    use std::fmt::Write as _;
    let mut o = String::new();
    let src = match (&t.source, t.age_secs()) {
        (Source::Cached(_), Some(a)) => format!(
            "fuente: caché de LiteLLM, hace {} d ({} modelos)",
            a / 86400,
            t.len()
        ),
        _ => "fuente: tabla built-in por familia (corré --update-prices para bajar los reales)"
            .to_string(),
    };
    let _ = writeln!(o, "{}", p.c(A_DIM, src));
    let _ = writeln!(o, "{}\n", p.c(A_DIM, "USD por millón de tokens"));
    let _ = writeln!(
        o,
        "{}",
        p.b(
            A_CYAN,
            format!(
                "{:<36} {:>8} {:>8} {:>11} {:>12}",
                "modelo", "input", "output", "cache-read", "cache-write"
            )
        )
    );
    let mut row = |name: &str, pr: mcp_peek::Price| {
        let _ = writeln!(
            o,
            "{} {} {} {} {}",
            format_args!("{name:<36}"),
            p.c(A_BLUE, format!("{:>8.2}", pr.input)),
            p.c(A_GREEN, format!("{:>8.2}", pr.output)),
            p.c(A_PURPLE, format!("{:>11.2}", pr.cache_read)),
            p.c(A_YELLOW, format!("{:>12.2}", pr.cache_write))
        );
    };
    if t.is_empty() {
        for f in ["opus", "sonnet", "haiku"] {
            row(f, mcp_peek::Price::for_model(f));
        }
    } else {
        for (name, pr) in t.models() {
            row(name, pr);
        }
    }
    o
}

/// Notificación de escritorio, si el sistema tiene con qué (notify-send / osascript).
fn notify(title: &str, body: &str) {
    #[cfg(target_os = "linux")]
    let _ = std::process::Command::new("notify-send")
        .arg(title)
        .arg(body)
        .status();
    #[cfg(target_os = "macos")]
    let _ = std::process::Command::new("osascript")
        .arg("-e")
        .arg(format!(
            "display notification {body:?} with title {title:?}"
        ))
        .status();
    #[cfg(not(any(target_os = "linux", target_os = "macos")))]
    let _ = (title, body);
}

fn parse_tab(s: &str) -> Tab {
    match s {
        "projects" => Tab::Projects,
        "models" => Tab::Models,
        "tools" => Tab::Tools,
        _ => Tab::Sessions,
    }
}

fn run_config(action: Option<ConfigCmd>, mut cfg: Config) -> Result<()> {
    let path = config::config_path();
    let shown = path
        .as_ref()
        .map_or_else(|| "?".to_string(), |p| p.display().to_string());
    match action {
        None | Some(ConfigCmd::Show) => {
            let exists = path.as_ref().is_some_and(|p| p.exists());
            let note = if exists {
                ""
            } else {
                "  (todavía no existe: valores por defecto)"
            };
            println!("config: {shown}{note}\n");
            for (k, v) in cfg.entries() {
                println!("  {k:<22} {v}");
            }
            println!(
                "\nmodos: info (solo mostrar) · cap (tope de gasto con alertas) · plan (comparar con tu abono)"
            );
            println!(
                "cambiar: mcp-peek config set <clave> <valor>   ej: mcp-peek config set mode cap"
            );
            println!(
                "\n¿pagás un abono fijo (Pro/Max)? Usá el modo plan: el costo es lo que el mismo uso habría"
            );
            println!(
                "costado a precio de API, no un crédito; no hay un tope en dólares que puedas \"pasar\"."
            );
            println!(
                "  mcp-peek config set mode plan && mcp-peek config set plan.monthly_price <lo que pagás>"
            );
            println!(
                "Tus límites reales de uso (ventanas por horas y por semana) se ven con /usage en Claude Code."
            );
            if let Some(h) = cfg.missing_hint() {
                println!("\n⚠ {h}");
            }
        }
        Some(ConfigCmd::Path) => println!("{shown}"),
        Some(ConfigCmd::Init) => {
            if path.as_ref().is_some_and(|p| p.exists()) {
                println!("ya existe: {shown}");
            } else {
                let p = cfg.save().map_err(anyhow::Error::msg)?;
                println!("creada: {}", p.display());
            }
        }
        Some(ConfigCmd::Set { key, value }) => {
            cfg.set(&key, &value).map_err(anyhow::Error::msg)?;
            let p = cfg.save().map_err(anyhow::Error::msg)?;
            println!("{key} = {value}   (guardado en {})", p.display());
            if let Some(h) = cfg.missing_hint() {
                println!("⚠ {h}");
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let mut cfg = Config::load().map_err(anyhow::Error::msg)?;
    if let Some(Cmd::Config { action }) = &args.cmd {
        return run_config(action.clone(), cfg);
    }
    // precedencia: opciones > variables de entorno > archivo de configuración
    if let Some(b) = args.budget {
        if b <= 0.0 {
            bail!("--budget tiene que ser mayor que 0");
        }
        cfg.cap.budget = Some(b);
        cfg.mode = Mode::Cap;
    }
    if let Some(p) = &args.budget_period {
        cfg.set("cap.period", p).map_err(anyhow::Error::msg)?;
    }
    let paint = paint_for(args.color.as_deref().unwrap_or(&cfg.display.color))?;
    let top = args.top.unwrap_or(cfg.display.top);
    let offline = args.offline || cfg.prices.offline;
    let root = args
        .dir
        .clone()
        .or_else(default_root)
        .context("no pude determinar ~/.claude/projects")?;
    if let Some(Cmd::Serve { online }) = &args.cmd {
        let ctx = mcp_peek::mcp::Ctx {
            config: cfg.clone(),
            root,
            prices: PriceTable::load(!*online),
        };
        return Ok(mcp_peek::mcp::serve(
            std::io::stdin().lock(),
            std::io::stdout().lock(),
            &ctx,
        )?);
    }
    if args.update_prices {
        let t = PriceTable::refresh().context("no pude descargar los precios")?;
        println!(
            "{} modelos actualizados ({})",
            t.len(),
            mcp_peek::pricing::SOURCE_URL
        );
        return Ok(());
    }
    let prices = PriceTable::load_with(offline, cfg.prices.refresh_days * 86_400);
    if args.prices {
        out(&prices_text(&prices, paint));
        return Ok(());
    }
    let since = match &args.since {
        Some(s) => Some(parse_since(s).context("--since espera 7d o una fecha YYYY-MM-DD")?),
        None => None,
    };
    let sessions =
        scan_with(&root, &prices).with_context(|| format!("leyendo {}", root.display()))?;
    // tope y plan miran todo el gasto, sin los filtros --since/--project
    let today = days_ago(0);
    let cap_b = cfg.cap_banner(&sessions, &today);
    let plan_b = cfg.plan_banner(&sessions, &today);
    let banner = match cfg.mode {
        Mode::Info => None,
        Mode::Cap => cap_b.clone(),
        Mode::Plan => plan_b.clone(),
    };
    let sessions = filter(sessions, since.as_deref(), args.project.as_deref());
    let note = match (&prices.source, prices.age_secs()) {
        (Source::Cached(_), Some(a)) => format!("precios de hace {} d", a / 86400),
        _ => "precios built-in".to_string(),
    };

    if args.check_budget {
        let b = cap_b.as_ref().context(
            "no hay tope definido: pasá --budget 60 o corré `mcp-peek config set cap.budget 60`",
        )?;
        out(&format!("{}\n", paint.b(level_rgb(b.level), b.describe())));
        if args.notify && b.level != Level::Ok {
            notify("mcp-peek", &b.describe());
        }
        std::process::exit(b.exit_code());
    }
    if let Some(name) = &args.export {
        let fmt = Format::from_name(name)
            .with_context(|| format!("formato '{name}' no soportado: usá csv, json o md"))?;
        let text = fmt.render(&sessions);
        match &args.output {
            Some(p) => {
                std::fs::write(p, text).with_context(|| format!("escribiendo {}", p.display()))?;
                eprintln!("exportadas {} sesiones a {}", sessions.len(), p.display());
            }
            None => out(&text),
        }
        return Ok(());
    }
    if args.summary {
        out(&summary_text(&sessions, &note, top, banner.as_ref(), paint));
        return Ok(());
    }
    if sessions.is_empty() {
        bail!(
            "no hay sesiones para mostrar en {} (revisá --since / --project)",
            root.display()
        );
    }
    let mut app = App::new(sessions, note, banner);
    app.setup(cfg.clone(), cap_b, plan_b);
    app.set_tab(parse_tab(&cfg.display.default_tab));
    let mut term = ratatui::init();
    let res = run(&mut term, app);
    ratatui::restore();
    res
}

#[cfg(test)]
mod ui_tests {
    use super::*;
    use mcp_peek::budget::Period;
    use mcp_peek::parse_session;
    use ratatui::{Terminal, backend::TestBackend};

    fn sample() -> Vec<Session> {
        let mk = |id: &str, proj: &str, day: &str, out: u64, model: &str, tool: &str| {
            let log = format!(
                r#"{{"type":"assistant","timestamp":"2026-12-{day}T10:00:00Z","cwd":"/x/{proj}","message":{{"id":"m{id}","model":"{model}","usage":{{"input_tokens":1000,"output_tokens":{out},"cache_read_input_tokens":900000,"cache_creation_input_tokens":20000}},"content":[{{"type":"tool_use","id":"t{id}","name":"{tool}"}}]}}}}"#
            );
            parse_session(id, proj, &log)
        };
        vec![
            mk("a", "tubetui", "10", 20_000, "claude-sonnet-5-5", "Bash"),
            mk("b", "mcp-peek", "12", 90_000, "claude-opus-5-5", "Edit"),
            mk("c", "dotsync", "13", 5_000, "claude-haiku-5-5", "Read"),
            mk("d", "tubetui", "15", 400_000, "claude-sonnet-5-5", "Bash"),
        ]
    }

    fn render(app: &mut App) -> String {
        let mut term = Terminal::new(TestBackend::new(110, 34)).unwrap();
        term.draw(|f| draw(f, app)).unwrap();
        let buf = term.backend().buffer().clone();
        let w = buf.area.width as usize;
        buf.content()
            .chunks(w)
            .map(|row| {
                row.iter()
                    .map(|c| c.symbol())
                    .collect::<String>()
                    .trim_end()
                    .to_string()
            })
            .collect::<Vec<_>>()
            .join("\n")
    }

    #[test]
    fn renders_all_tabs_and_filter() {
        let mut app = App::new(sample(), "precios de prueba".into(), None);
        let s = render(&mut app);
        println!("{s}");
        for needle in [
            "Sesiones",
            "Costo estimado",
            "Cache hit",
            "tubetui",
            "costo diario",
            "detalle",
        ] {
            assert!(
                s.contains(needle),
                "falta '{needle}' en la pestaña Sesiones"
            );
        }
        app.set_tab(Tab::Projects);
        let s = render(&mut app);
        println!("{s}");
        assert!(s.contains("proyectos") && s.contains("mcp-peek"));
        app.set_tab(Tab::Models);
        assert!(render(&mut app).contains("claude-opus-5-5"));
        app.set_tab(Tab::Tools);
        assert!(render(&mut app).contains("Herramienta"));
        app.set_tab(Tab::Windows);
        let w = render(&mut app);
        println!("{w}");
        assert!(w.contains("Últimas 5 h") && w.contains("Últimos 30 días") && w.contains("/usage"));
        app.set_tab(Tab::Sessions);
        app.filter = "tube".into();
        app.apply();
        assert_eq!(app.view.len(), 2);
        assert!(!render(&mut app).contains("mcp-peek  "));
    }

    #[test]
    fn renders_budget_bar_with_alert() {
        let b = mcp_peek::budget::status(&sample(), 5.0, Period::Month, "2026-12-15").banner();
        assert_eq!(b.level, Level::Over);
        let mut app = App::new(sample(), "x".into(), Some(b));
        let s = render(&mut app);
        println!("{s}");
        assert!(
            s.contains("presupuesto mes") && s.contains("EXCEDIDO") && s.contains("proyección")
        );
    }

    fn strip_ansi(s: &str) -> String {
        let mut out = String::new();
        let mut it = s.chars();
        while let Some(c) = it.next() {
            if c == '\x1b' {
                for n in it.by_ref() {
                    if n == 'm' {
                        break;
                    }
                }
            } else {
                out.push(c);
            }
        }
        out
    }

    #[test]
    fn colored_output_has_same_text_as_plain() {
        let sessions = sample();
        let plain = summary_text(&sessions, "n", 5, None, Paint(false));
        let color = summary_text(&sessions, "n", 5, None, Paint(true));
        assert!(!plain.contains('\x1b'));
        assert!(color.contains("\x1b[38;2;") && color.contains("\x1b[1;38;2;"));
        assert_eq!(strip_ansi(&color), plain);
        let t = PriceTable::builtin();
        assert_eq!(
            strip_ansi(&prices_text(&t, Paint(true))),
            prices_text(&t, Paint(false))
        );
        assert!(plain.contains("POR PROYECTO") && plain.contains("tubetui"));
        assert!(paint_for("never").is_ok_and(|p| !p.0));
        assert!(paint_for("always").is_ok_and(|p| p.0));
        assert!(paint_for("rojo").is_err());
    }

    #[test]
    fn mode_cycle_swaps_banner_without_touching_disk() {
        let v = sample();
        let cfg = Config {
            mode: Mode::Info,
            cap: mcp_peek::config::CapCfg {
                budget: Some(5.0),
                ..Default::default()
            },
            plan: mcp_peek::config::PlanCfg {
                monthly_price: Some(2.0),
            },
            ..Default::default()
        };
        let today = "2026-12-15";
        let (cap, plan) = (cfg.cap_banner(&v, today), cfg.plan_banner(&v, today));
        let mut app = App::new(v, "x".into(), None);
        app.setup(cfg, cap, plan);
        assert!(app.budget.is_none() && app.mode == Mode::Info);
        app.next_mode();
        assert_eq!(app.mode, Mode::Cap);
        assert!(render(&mut app).contains("presupuesto mes"));
        app.next_mode();
        assert_eq!(app.mode, Mode::Plan);
        let s = render(&mut app);
        println!("{s}");
        assert!(s.contains("plan:") && s.contains("m modo:plan"));
        app.next_mode();
        assert!(app.budget.is_none() && !render(&mut app).contains("plan:"));
    }
}
