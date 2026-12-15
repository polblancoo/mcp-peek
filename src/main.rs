use anyhow::{Context, Result};
use clap::Parser;
use crossterm::event::{self, Event, KeyCode, KeyEventKind};
use mcp_peek::{Session, default_root, human, scan};
use ratatui::{
    DefaultTerminal, Frame,
    layout::{Constraint, Layout},
    style::{Color, Modifier, Style},
    widgets::{Block, Borders, Cell, List, ListItem, Paragraph, Row, Table, TableState},
};
use std::path::PathBuf;

/// Mirá cuánto gastan tus sesiones de Claude Code.
#[derive(Parser)]
#[command(version, about)]
struct Args {
    /// Carpeta con los logs (por defecto ~/.claude/projects)
    #[arg(long)]
    dir: Option<PathBuf>,
    /// Imprimir un resumen en texto y salir (sin TUI)
    #[arg(long)]
    summary: bool,
    /// Cantidad de sesiones en el resumen
    #[arg(long, default_value_t = 10)]
    top: usize,
}

#[derive(Clone, Copy)]
enum SortBy {
    Date,
    Cost,
    Tokens,
}

struct App {
    sessions: Vec<Session>,
    state: TableState,
    sort: SortBy,
    quit: bool,
}

impl App {
    fn resort(&mut self) {
        match self.sort {
            SortBy::Date => self.sessions.sort_by(|a, b| b.ended.cmp(&a.ended)),
            SortBy::Cost => self.sessions.sort_by(|a, b| b.cost.total_cmp(&a.cost)),
            SortBy::Tokens => self
                .sessions
                .sort_by_key(|s| std::cmp::Reverse(s.usage.total())),
        }
    }
    fn mv(&mut self, d: isize) {
        if self.sessions.is_empty() {
            return;
        }
        let i = self.state.selected().unwrap_or(0) as isize + d;
        self.state
            .select(Some(i.clamp(0, self.sessions.len() as isize - 1) as usize));
    }
}

fn short_date(s: &str) -> String {
    s.get(..16).unwrap_or(s).replace('T', " ")
}

fn draw(f: &mut Frame, app: &mut App) {
    let [top, bottom, help] = Layout::vertical([
        Constraint::Percentage(60),
        Constraint::Min(5),
        Constraint::Length(1),
    ])
    .areas(f.area());
    let total: f64 = app.sessions.iter().map(|s| s.cost).sum();
    let rows = app.sessions.iter().map(|s| {
        Row::new(vec![
            Cell::from(short_date(&s.ended)),
            Cell::from(s.project.clone()),
            Cell::from(s.messages.to_string()),
            Cell::from(human(s.usage.total())),
            Cell::from(s.tool_calls().to_string()),
            Cell::from(format!("${:.2}", s.cost)),
        ])
    });
    let table = Table::new(
        rows,
        [
            Constraint::Length(17),
            Constraint::Min(14),
            Constraint::Length(6),
            Constraint::Length(9),
            Constraint::Length(7),
            Constraint::Length(9),
        ],
    )
    .header(
        Row::new(["Fin", "Proyecto", "Msgs", "Tokens", "Tools", "Costo~"])
            .style(Style::new().add_modifier(Modifier::BOLD).fg(Color::Cyan)),
    )
    .block(Block::new().borders(Borders::ALL).title(format!(
        " mcp-peek · {} sesiones · total ~${:.2} ",
        app.sessions.len(),
        total
    )))
    .row_highlight_style(Style::new().bg(Color::DarkGray))
    .highlight_symbol("▶ ");
    f.render_stateful_widget(table, top, &mut app.state);

    let detail: Vec<ListItem> = match app.state.selected().and_then(|i| app.sessions.get(i)) {
        Some(s) => {
            let mut tools: Vec<_> = s.tools.iter().collect();
            tools.sort_by_key(|(_, n)| std::cmp::Reverse(**n));
            let mut v = vec![
                ListItem::new(format!("sesión {}  ·  modelo {}", s.id, s.model)),
                ListItem::new(format!(
                    "in {}  out {}  cache-read {}  cache-write {}",
                    human(s.usage.input),
                    human(s.usage.output),
                    human(s.usage.cache_read),
                    human(s.usage.cache_write)
                )),
            ];
            v.extend(
                tools
                    .into_iter()
                    .take(8)
                    .map(|(n, c)| ListItem::new(format!("  {n:<20} {c}"))),
            );
            v
        }
        None => vec![ListItem::new("sin sesiones")],
    };
    f.render_widget(
        List::new(detail).block(Block::new().borders(Borders::ALL).title(" detalle ")),
        bottom,
    );
    f.render_widget(
        Paragraph::new(
            "j/k mover · s ordenar (fecha/costo/tokens) · q salir · el costo es una estimación",
        )
        .style(Style::new().fg(Color::DarkGray)),
        help,
    );
}

fn run(term: &mut DefaultTerminal, mut app: App) -> Result<()> {
    while !app.quit {
        term.draw(|f| draw(f, &mut app))?;
        if let Event::Key(k) = event::read()? {
            if k.kind != KeyEventKind::Press {
                continue;
            }
            match k.code {
                KeyCode::Char('q') | KeyCode::Esc => app.quit = true,
                KeyCode::Char('j') | KeyCode::Down => app.mv(1),
                KeyCode::Char('k') | KeyCode::Up => app.mv(-1),
                KeyCode::Char('g') | KeyCode::Home => app.state.select(Some(0)),
                KeyCode::Char('s') => {
                    app.sort = match app.sort {
                        SortBy::Date => SortBy::Cost,
                        SortBy::Cost => SortBy::Tokens,
                        SortBy::Tokens => SortBy::Date,
                    };
                    app.resort();
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn main() -> Result<()> {
    let args = Args::parse();
    let root = args
        .dir
        .or_else(default_root)
        .context("no pude determinar ~/.claude/projects")?;
    let sessions = scan(&root).with_context(|| format!("leyendo {}", root.display()))?;

    if args.summary {
        let total: f64 = sessions.iter().map(|s| s.cost).sum();
        println!(
            "{} sesiones, costo estimado total ${:.2}",
            sessions.len(),
            total
        );
        for s in sessions.iter().take(args.top) {
            println!(
                "{}  {:<24} {:>5} msgs {:>8} tok {:>4} tools  ${:.2}",
                short_date(&s.ended),
                s.project,
                s.messages,
                human(s.usage.total()),
                s.tool_calls(),
                s.cost
            );
        }
        return Ok(());
    }

    let mut state = TableState::default();
    if !sessions.is_empty() {
        state.select(Some(0));
    }
    let mut term = ratatui::init();
    let res = run(
        &mut term,
        App {
            sessions,
            state,
            sort: SortBy::Date,
            quit: false,
        },
    );
    ratatui::restore();
    res
}
