//! Presupuesto de gasto con alertas.
//!
//! El gasto de un período es la suma del costo de las sesiones cuya fecha de
//! fin (UTC) cae dentro del período. Una sesión larga cuenta entera el día en
//! que terminó.

use crate::{Session, shift_date};

/// Se avisa al llegar a este porcentaje del límite.
pub const WARN_AT: f64 = 0.8;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Period {
    /// Solo hoy.
    Day,
    /// Los últimos 7 días, hoy incluido.
    Week,
    /// Del día 1 del mes calendario hasta hoy.
    Month,
}

impl Period {
    pub fn from_name(s: &str) -> Option<Period> {
        match s.to_ascii_lowercase().as_str() {
            "day" | "dia" | "día" | "d" => Some(Period::Day),
            "week" | "semana" | "w" => Some(Period::Week),
            "month" | "mes" | "m" => Some(Period::Month),
            _ => None,
        }
    }

    pub fn label(&self) -> &'static str {
        match self {
            Period::Day => "hoy",
            Period::Week => "7 días",
            Period::Month => "mes",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Ok,
    Warn,
    Over,
}

#[derive(Debug, Clone)]
pub struct Status {
    pub period: Period,
    pub limit: f64,
    pub spent: f64,
    pub level: Level,
    /// Primer día contado (`YYYY-MM-DD`).
    pub start: String,
    /// Proyección a fin de mes (solo para `Period::Month`).
    pub projected: Option<f64>,
}

impl Status {
    /// Fracción gastada del límite (puede pasar de 1.0).
    pub fn ratio(&self) -> f64 {
        if self.limit > 0.0 {
            self.spent / self.limit
        } else {
            0.0
        }
    }

    /// Código de salida para `--check-budget`: 0 ok, 1 cerca, 2 excedido.
    pub fn exit_code(&self) -> i32 {
        match self.level {
            Level::Ok => 0,
            Level::Warn => 1,
            Level::Over => 2,
        }
    }

    pub fn describe(&self) -> String {
        let estado = match self.level {
            Level::Ok => "",
            Level::Warn => " ⚠ cerca del límite",
            Level::Over => " ✘ EXCEDIDO",
        };
        let proy = self
            .projected
            .map(|p| format!(" · proyección fin de mes ${p:.2}"))
            .unwrap_or_default();
        format!(
            "presupuesto {}: ${:.2} / ${:.2} ({:.0}%){estado}{proy}",
            self.period.label(),
            self.spent,
            self.limit,
            self.ratio() * 100.0
        )
    }
}

fn days_in_month(y: i64, m: i64) -> i64 {
    match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}

/// Calcula el estado del presupuesto. `today` es `YYYY-MM-DD` (UTC).
pub fn status(sessions: &[Session], limit: f64, period: Period, today: &str) -> Status {
    let start = match period {
        Period::Day => today.to_string(),
        Period::Week => shift_date(today, -6).unwrap_or_else(|| today.to_string()),
        Period::Month => format!("{}-01", today.get(..7).unwrap_or(today)),
    };
    let spent: f64 = sessions
        .iter()
        .filter(|s| {
            let d = s.ended.get(..10).unwrap_or("");
            d >= start.as_str() && d <= today
        })
        .map(|s| s.cost)
        .sum();
    let level = if spent >= limit {
        Level::Over
    } else if spent >= limit * WARN_AT {
        Level::Warn
    } else {
        Level::Ok
    };
    let projected = (period == Period::Month).then(|| {
        let (y, m, d) = (
            today[..4].parse::<i64>().unwrap_or(1970),
            today[5..7].parse::<i64>().unwrap_or(1),
            today[8..10].parse::<i64>().unwrap_or(1).max(1),
        );
        spent / d as f64 * days_in_month(y, m) as f64
    });
    Status {
        period,
        limit,
        spent,
        level,
        start,
        projected,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn s(ended: &str, cost: f64) -> Session {
        Session {
            ended: format!("{ended}T12:00:00Z"),
            cost,
            ..Default::default()
        }
    }

    #[test]
    fn month_window_levels_and_projection() {
        let v = vec![
            s("2026-12-01", 10.0),
            s("2026-12-10", 30.0),
            s("2026-11-30", 99.0),
        ];
        let st = status(&v, 100.0, Period::Month, "2026-12-10");
        assert_eq!(st.start, "2026-12-01");
        assert!((st.spent - 40.0).abs() < 1e-9);
        assert_eq!(st.level, Level::Ok);
        // 40 en 10 días, diciembre tiene 31 → 124
        assert!((st.projected.unwrap() - 124.0).abs() < 1e-9);
        assert_eq!(
            status(&v, 50.0, Period::Month, "2026-12-10").level,
            Level::Warn
        );
        let over = status(&v, 40.0, Period::Month, "2026-12-10");
        assert_eq!((over.level, over.exit_code()), (Level::Over, 2));
        assert!(over.describe().contains("EXCEDIDO"));
    }

    #[test]
    fn day_and_week_windows() {
        let v = vec![
            s("2026-12-10", 5.0),
            s("2026-12-09", 7.0),
            s("2026-12-03", 100.0),
            s("2026-12-04", 1.0),
        ];
        assert!((status(&v, 10.0, Period::Day, "2026-12-10").spent - 5.0).abs() < 1e-9);
        let w = status(&v, 10.0, Period::Week, "2026-12-10");
        assert_eq!(w.start, "2026-12-04");
        assert!((w.spent - 13.0).abs() < 1e-9);
        assert!(w.projected.is_none());
        assert_eq!(w.level, Level::Over);
    }

    #[test]
    fn leap_years_and_names() {
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(days_in_month(2026, 4), 30);
        assert_eq!(Period::from_name("Mes"), Some(Period::Month));
        assert_eq!(Period::from_name("año"), None);
    }
}
