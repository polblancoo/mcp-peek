//! Uso por ventanas de tiempo (últimas 5 h, 24 h, 7 días...).
//!
//! Sirve como referencia para ver cuánto estás usando *ahora* frente a tu propio
//! pico histórico. **No conoce los límites reales de tu plan**: esos no están en
//! los logs locales (en Claude Code se ven con `/usage`).

use crate::{Session, Usage};
use std::time::{SystemTime, UNIX_EPOCH};

pub const HOUR: u64 = 3600;
pub const FIVE_HOURS: u64 = 5 * HOUR;
pub const DAY: u64 = 24 * HOUR;
pub const WEEK: u64 = 7 * DAY;
pub const MONTH: u64 = 30 * DAY;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct Window {
    pub usage: Usage,
    pub cost: f64,
    pub messages: u32,
}

/// El tramo de `span` segundos con más gasto dentro del período mirado.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Peak {
    pub window: Window,
    /// Inicio del tramo (segundos desde epoch).
    pub start: u64,
}

pub fn now_secs() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn events(sessions: &[Session]) -> Vec<&crate::Event> {
    let mut v: Vec<&crate::Event> = sessions
        .iter()
        .flat_map(|s| s.timeline.iter())
        .filter(|e| e.ts > 0)
        .collect();
    v.sort_by_key(|e| e.ts);
    v
}

/// Uso de los últimos `secs` segundos hasta `now`.
pub fn window(sessions: &[Session], now: u64, secs: u64) -> Window {
    let from = now.saturating_sub(secs);
    let mut w = Window::default();
    for e in sessions.iter().flat_map(|s| s.timeline.iter()) {
        if e.ts > from && e.ts <= now {
            w.usage.input += e.usage.input;
            w.usage.output += e.usage.output;
            w.usage.cache_read += e.usage.cache_read;
            w.usage.cache_write += e.usage.cache_write;
            w.cost += e.cost;
            w.messages += 1;
        }
    }
    w
}

/// Mayor gasto en cualquier tramo de `span` segundos que empiece en los últimos `lookback` segundos.
pub fn peak(sessions: &[Session], now: u64, lookback: u64, span: u64) -> Option<Peak> {
    let from = now.saturating_sub(lookback);
    let ev: Vec<&crate::Event> = events(sessions)
        .into_iter()
        .filter(|e| e.ts > from && e.ts <= now)
        .collect();
    let mut best: Option<Peak> = None;
    let (mut left, mut cost, mut msgs) = (0usize, 0.0_f64, 0u32);
    let mut usage = Usage::default();
    for e in &ev {
        cost += e.cost;
        msgs += 1;
        usage.input += e.usage.input;
        usage.output += e.usage.output;
        usage.cache_read += e.usage.cache_read;
        usage.cache_write += e.usage.cache_write;
        while ev[left].ts + span <= e.ts {
            let o = ev[left];
            cost -= o.cost;
            msgs -= 1;
            usage.input -= o.usage.input;
            usage.output -= o.usage.output;
            usage.cache_read -= o.usage.cache_read;
            usage.cache_write -= o.usage.cache_write;
            left += 1;
        }
        if best.is_none_or(|b| cost > b.window.cost) {
            best = Some(Peak {
                window: Window {
                    usage,
                    cost,
                    messages: msgs,
                },
                start: ev[left].ts,
            });
        }
    }
    best
}

/// Costo por tramo de `bucket` segundos, de más viejo a más nuevo, terminando en `now`.
pub fn buckets(sessions: &[Session], now: u64, bucket: u64, count: usize) -> Vec<f64> {
    let mut out = vec![0.0; count];
    let span = bucket * count as u64;
    let from = now.saturating_sub(span);
    for e in sessions.iter().flat_map(|s| s.timeline.iter()) {
        if e.ts > from && e.ts <= now {
            let idx = ((e.ts - from - 1) / bucket) as usize;
            out[idx.min(count - 1)] += e.cost;
        }
    }
    out
}

/// "hace 3 h", "hace 2 d"...
pub fn ago(now: u64, ts: u64) -> String {
    let d = now.saturating_sub(ts);
    if d < HOUR {
        format!("hace {} min", d / 60)
    } else if d < DAY {
        format!("hace {} h", d / HOUR)
    } else {
        format!("hace {} d", d / DAY)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Event;

    fn ev(ts: u64, cost: f64) -> Event {
        Event {
            ts,
            usage: Usage {
                output: 10,
                ..Default::default()
            },
            cost,
        }
    }

    fn sess(events: Vec<Event>) -> Session {
        Session {
            timeline: events,
            ..Default::default()
        }
    }

    const NOW: u64 = 1_000_000;

    #[test]
    fn window_sums_only_inside_range() {
        let s = sess(vec![
            ev(NOW - 100, 1.0),
            ev(NOW - 3 * HOUR, 2.0),
            ev(NOW - 6 * HOUR, 4.0),
            ev(NOW + 50, 99.0),
        ]);
        let w5 = window(std::slice::from_ref(&s), NOW, FIVE_HOURS);
        assert_eq!((w5.messages, w5.cost, w5.usage.output), (2, 3.0, 20));
        let w24 = window(std::slice::from_ref(&s), NOW, DAY);
        assert_eq!((w24.messages, w24.cost), (3, 7.0));
        assert_eq!(window(&[], NOW, DAY), Window::default());
    }

    #[test]
    fn peak_finds_busiest_span_across_sessions() {
        // ráfaga de $9 hace ~2 días, y una más chica ahora
        let a = sess(vec![ev(NOW - 2 * DAY, 3.0), ev(NOW - 2 * DAY + HOUR, 3.0)]);
        let b = sess(vec![ev(NOW - 2 * DAY + 2 * HOUR, 3.0), ev(NOW - 10, 1.0)]);
        let p = peak(&[a, b], NOW, WEEK, FIVE_HOURS).unwrap();
        assert_eq!(p.window.cost, 9.0);
        assert_eq!(p.window.messages, 3);
        assert_eq!(p.start, NOW - 2 * DAY);
        assert!(peak(&[], NOW, WEEK, FIVE_HOURS).is_none());
    }

    #[test]
    fn peak_slides_the_window_forward() {
        // tres eventos de $1 separados por 3 h: en 5 h caben como máximo 2
        let s = sess(vec![
            ev(NOW - 9 * HOUR, 1.0),
            ev(NOW - 6 * HOUR, 1.0),
            ev(NOW - 3 * HOUR, 1.0),
        ]);
        assert_eq!(peak(&[s], NOW, DAY, FIVE_HOURS).unwrap().window.cost, 2.0);
    }

    #[test]
    fn buckets_and_ago() {
        let s = sess(vec![
            ev(NOW - 10, 1.0),
            ev(NOW - 2 * HOUR - 10, 2.0),
            ev(NOW - 100 * HOUR, 5.0),
        ]);
        let b = buckets(&[s], NOW, HOUR, 4);
        assert_eq!(b, vec![0.0, 2.0, 0.0, 1.0]);
        assert_eq!(ago(NOW, NOW - 30 * 60), "hace 30 min");
        assert_eq!(ago(NOW, NOW - 3 * HOUR), "hace 3 h");
        assert_eq!(ago(NOW, NOW - 3 * DAY), "hace 3 d");
    }
}
