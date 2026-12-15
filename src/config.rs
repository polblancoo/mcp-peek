//! Configuración persistente (`config.toml`).
//!
//! Precedencia: opciones de línea de comandos > variables de entorno > archivo > valores por defecto.

use crate::Session;
use crate::budget::{self, Banner, Period};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

/// Qué muestra mcp-peek sobre el gasto.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Solo mostrar datos (por defecto).
    #[default]
    Info,
    /// Tope de gasto: barra y alertas.
    Cap,
    /// Comparar el costo a precio API con lo que pagás por mes.
    Plan,
}

impl Mode {
    pub fn name(self) -> &'static str {
        match self {
            Mode::Info => "info",
            Mode::Cap => "cap",
            Mode::Plan => "plan",
        }
    }

    pub fn from_name(s: &str) -> Option<Mode> {
        match s.to_ascii_lowercase().as_str() {
            "info" => Some(Mode::Info),
            "cap" | "tope" => Some(Mode::Cap),
            "plan" | "abono" => Some(Mode::Plan),
            _ => None,
        }
    }

    pub fn next(self) -> Mode {
        match self {
            Mode::Info => Mode::Cap,
            Mode::Cap => Mode::Plan,
            Mode::Plan => Mode::Info,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct CapCfg {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub budget: Option<f64>,
    pub period: String,
    /// Porcentaje del límite desde el que se avisa.
    pub warn_at: u32,
}

impl Default for CapCfg {
    fn default() -> Self {
        CapCfg {
            budget: None,
            period: "month".into(),
            warn_at: 80,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PlanCfg {
    /// Lo que pagás por mes (USD).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub monthly_price: Option<f64>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct DisplayCfg {
    pub color: String,
    pub top: usize,
    pub default_tab: String,
}

impl Default for DisplayCfg {
    fn default() -> Self {
        DisplayCfg {
            color: "auto".into(),
            top: 10,
            default_tab: "sessions".into(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct PricesCfg {
    pub offline: bool,
    pub refresh_days: u64,
}

impl Default for PricesCfg {
    fn default() -> Self {
        PricesCfg {
            offline: false,
            refresh_days: 7,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub mode: Mode,
    pub cap: CapCfg,
    pub plan: PlanCfg,
    pub display: DisplayCfg,
    pub prices: PricesCfg,
}

/// Claves que acepta `config set`, con su ayuda.
pub const KEYS: [(&str, &str); 10] = [
    ("mode", "info | cap | plan"),
    ("cap.budget", "tope en USD, o 'none' para quitarlo"),
    ("cap.period", "day | week | month"),
    ("cap.warn_at", "% del tope desde el que se avisa (1-100)"),
    (
        "plan.monthly_price",
        "lo que pagás por mes en USD, o 'none'",
    ),
    ("display.color", "auto | always | never"),
    ("display.top", "filas por sección en --summary (1-200)"),
    (
        "display.default_tab",
        "sessions | projects | models | tools",
    ),
    (
        "prices.offline",
        "true | false: no usar la red para precios",
    ),
    (
        "prices.refresh_days",
        "cada cuántos días se renuevan los precios (1-365)",
    ),
];

const HEADER: &str = "\
# mcp-peek — configuración
#
# mode:
#   info  solo mostrar datos (por defecto)
#   cap   tope de gasto: barra y alertas al llegar a cap.warn_at % y al 100 %
#   plan  comparar el costo a precio API con lo que pagás por mes (sin alertas rojas)
#
# Precedencia: opciones de línea de comandos > variables de entorno > este archivo.
# Para cambiarlo: mcp-peek config set <clave> <valor>   (mcp-peek config las muestra todas)

";

/// `$MCP_PEEK_CONFIG`, o `~/.config/mcp-peek/config.toml` (macOS: Application Support; Windows: %APPDATA%).
pub fn config_path() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("MCP_PEEK_CONFIG") {
        return Some(PathBuf::from(p));
    }
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("APPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Application Support")
    } else {
        env("XDG_CONFIG_HOME").or_else(|| env("HOME").map(|h| h.join(".config")))?
    };
    Some(base.join("mcp-peek").join("config.toml"))
}

fn positive(v: &str) -> Result<f64, String> {
    v.replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|x| x.is_finite() && *x > 0.0)
        .ok_or_else(|| format!("'{v}' no es un número mayor que 0"))
}

fn is_unset(v: &str) -> bool {
    matches!(
        v.to_ascii_lowercase().as_str(),
        "none" | "off" | "nada" | "-"
    )
}

fn ranged<T: std::str::FromStr + PartialOrd + std::fmt::Display>(
    v: &str,
    lo: T,
    hi: T,
) -> Result<T, String> {
    v.parse::<T>()
        .ok()
        .filter(|x| *x >= lo && *x <= hi)
        .ok_or_else(|| format!("'{v}' tiene que ser un número entre {lo} y {hi}"))
}

fn one_of(v: &str, options: &[&str], key: &str) -> Result<String, String> {
    let v = v.to_ascii_lowercase();
    if options.contains(&v.as_str()) {
        Ok(v)
    } else {
        Err(format!("{key} espera {}", options.join(", ")))
    }
}

impl Config {
    pub fn load() -> Result<Config, String> {
        match config_path() {
            Some(p) => Self::load_from(&p),
            None => Ok(Config::default()),
        }
    }

    /// Si el archivo no existe devuelve los valores por defecto; si es inválido, error.
    pub fn load_from(path: &Path) -> Result<Config, String> {
        match std::fs::read_to_string(path) {
            Ok(t) => toml::from_str(&t)
                .map_err(|e| format!("config inválida en {}: {e}", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Config::default()),
            Err(e) => Err(format!("no pude leer {}: {e}", path.display())),
        }
    }

    pub fn save(&self) -> Result<PathBuf, String> {
        let p = config_path().ok_or("no encuentro dónde guardar la configuración")?;
        self.save_to(&p)?;
        Ok(p)
    }

    pub fn save_to(&self, path: &Path) -> Result<(), String> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)
                .map_err(|e| format!("no pude crear {}: {e}", dir.display()))?;
        }
        let body = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(path, format!("{HEADER}{body}"))
            .map_err(|e| format!("no pude escribir {}: {e}", path.display()))
    }

    /// Todas las claves con su valor actual, para mostrar.
    pub fn entries(&self) -> Vec<(&'static str, String)> {
        let opt = |v: Option<f64>| v.map_or("(sin definir)".to_string(), |x| format!("{x:.2}"));
        vec![
            ("mode", self.mode.name().to_string()),
            ("cap.budget", opt(self.cap.budget)),
            ("cap.period", self.cap.period.clone()),
            ("cap.warn_at", self.cap.warn_at.to_string()),
            ("plan.monthly_price", opt(self.plan.monthly_price)),
            ("display.color", self.display.color.clone()),
            ("display.top", self.display.top.to_string()),
            ("display.default_tab", self.display.default_tab.clone()),
            ("prices.offline", self.prices.offline.to_string()),
            ("prices.refresh_days", self.prices.refresh_days.to_string()),
        ]
    }

    pub fn set(&mut self, key: &str, value: &str) -> Result<(), String> {
        match key {
            "mode" => self.mode = Mode::from_name(value).ok_or("mode espera info, cap o plan")?,
            "cap.budget" => {
                self.cap.budget = if is_unset(value) {
                    None
                } else {
                    Some(positive(value)?)
                }
            }
            "cap.period" => {
                self.cap.period = Period::from_name(value)
                    .ok_or("cap.period espera day, week o month")?
                    .name()
                    .into()
            }
            "cap.warn_at" => self.cap.warn_at = ranged(value, 1u32, 100)?,
            "plan.monthly_price" => {
                self.plan.monthly_price = if is_unset(value) {
                    None
                } else {
                    Some(positive(value)?)
                }
            }
            "display.color" => {
                self.display.color = one_of(value, &["auto", "always", "never"], key)?
            }
            "display.top" => self.display.top = ranged(value, 1usize, 200)?,
            "display.default_tab" => {
                self.display.default_tab =
                    one_of(value, &["sessions", "projects", "models", "tools"], key)?
            }
            "prices.offline" => {
                self.prices.offline = match value.to_ascii_lowercase().as_str() {
                    "true" | "on" | "si" | "sí" | "yes" | "1" => true,
                    "false" | "off" | "no" | "0" => false,
                    _ => return Err("prices.offline espera true o false".into()),
                }
            }
            "prices.refresh_days" => self.prices.refresh_days = ranged(value, 1u64, 365)?,
            _ => {
                let names: Vec<_> = KEYS.iter().map(|(k, _)| *k).collect();
                return Err(format!(
                    "clave desconocida '{key}'. Claves: {}",
                    names.join(", ")
                ));
            }
        }
        Ok(())
    }

    /// Aviso si el modo elegido no tiene el dato que necesita.
    pub fn missing_hint(&self) -> Option<&'static str> {
        match (self.mode, self.cap.budget, self.plan.monthly_price) {
            (Mode::Cap, None, _) => Some("modo cap sin tope: mcp-peek config set cap.budget 60"),
            (Mode::Plan, _, None) => {
                Some("modo plan sin precio: mcp-peek config set plan.monthly_price 100")
            }
            _ => None,
        }
    }

    pub fn cap_banner(&self, sessions: &[Session], today: &str) -> Option<Banner> {
        let limit = self.cap.budget?;
        let period = Period::from_name(&self.cap.period).unwrap_or(Period::Month);
        let warn = f64::from(self.cap.warn_at.clamp(1, 100)) / 100.0;
        Some(budget::status_with(sessions, limit, period, today, warn).banner())
    }

    pub fn plan_banner(&self, sessions: &[Session], today: &str) -> Option<Banner> {
        Some(budget::plan_status(sessions, self.plan.monthly_price?, today).banner())
    }

    /// El banner que corresponde al modo actual (`None` en modo info).
    pub fn banner(&self, sessions: &[Session], today: &str) -> Option<Banner> {
        match self.mode {
            Mode::Info => None,
            Mode::Cap => self.cap_banner(sessions, today),
            Mode::Plan => self.plan_banner(sessions, today),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::budget::Level;

    fn s(day: &str, cost: f64) -> Session {
        Session {
            ended: format!("{day}T12:00:00Z"),
            cost,
            ..Default::default()
        }
    }

    #[test]
    fn defaults_and_mode_cycle() {
        let c = Config::default();
        assert_eq!(
            (c.mode, c.cap.period.as_str(), c.cap.warn_at, c.display.top),
            (Mode::Info, "month", 80, 10)
        );
        assert_eq!(Mode::Info.next().next().next(), Mode::Info);
        assert_eq!(Mode::from_name("TOPE"), Some(Mode::Cap));
        assert!(c.missing_hint().is_none());
    }

    #[test]
    fn set_validates_every_key() {
        let mut c = Config::default();
        c.set("mode", "cap").unwrap();
        c.set("cap.budget", "60,5").unwrap();
        c.set("cap.period", "semana").unwrap();
        c.set("cap.warn_at", "90").unwrap();
        c.set("plan.monthly_price", "100").unwrap();
        c.set("display.color", "NEVER").unwrap();
        c.set("display.top", "25").unwrap();
        c.set("display.default_tab", "tools").unwrap();
        c.set("prices.offline", "si").unwrap();
        c.set("prices.refresh_days", "30").unwrap();
        assert_eq!(c.mode, Mode::Cap);
        assert_eq!(
            (c.cap.budget, c.cap.period.as_str(), c.cap.warn_at),
            (Some(60.5), "week", 90)
        );
        assert!(c.prices.offline && c.display.color == "never" && c.display.default_tab == "tools");
        c.set("cap.budget", "none").unwrap();
        assert_eq!(c.cap.budget, None);
        for (k, v) in [
            ("mode", "turbo"),
            ("cap.budget", "0"),
            ("cap.budget", "mucho"),
            ("cap.period", "año"),
            ("cap.warn_at", "0"),
            ("cap.warn_at", "101"),
            ("display.top", "0"),
            ("display.color", "rojo"),
            ("display.default_tab", "x"),
            ("prices.offline", "tal vez"),
            ("prices.refresh_days", "400"),
            ("nada.raro", "1"),
        ] {
            assert!(c.clone().set(k, v).is_err(), "{k}={v} debería fallar");
        }
        assert!(
            Config {
                mode: Mode::Cap,
                ..Default::default()
            }
            .missing_hint()
            .is_some()
        );
        assert_eq!(c.entries().len(), KEYS.len());
    }

    #[test]
    fn save_and_load_roundtrip_and_errors() {
        let d = tempfile::tempdir().unwrap();
        let p = d.path().join("sub/config.toml");
        assert_eq!(Config::load_from(&p).unwrap(), Config::default());
        let mut c = Config::default();
        c.set("mode", "plan").unwrap();
        c.set("plan.monthly_price", "100").unwrap();
        c.save_to(&p).unwrap();
        let text = std::fs::read_to_string(&p).unwrap();
        assert!(text.starts_with("# mcp-peek") && text.contains("mode = \"plan\""));
        assert_eq!(Config::load_from(&p).unwrap(), c);
        std::fs::write(&p, "mode = \"info\"\n[cap]\nbudgett = 5\n").unwrap();
        assert!(
            Config::load_from(&p)
                .unwrap_err()
                .contains("config inválida")
        );
        std::fs::write(&p, "esto no es toml ===").unwrap();
        assert!(Config::load_from(&p).is_err());
        std::fs::write(&p, "[cap]\nbudget = 20.0\n").unwrap();
        assert_eq!(Config::load_from(&p).unwrap().cap.budget, Some(20.0));
    }

    #[test]
    fn banners_follow_mode() {
        let v = vec![s("2026-12-02", 30.0), s("2026-12-09", 30.0)];
        let mut c = Config::default();
        assert!(c.banner(&v, "2026-12-10").is_none());
        c.mode = Mode::Cap;
        assert!(
            c.banner(&v, "2026-12-10").is_none(),
            "cap sin tope no muestra nada"
        );
        c.cap.budget = Some(100.0);
        assert_eq!(c.banner(&v, "2026-12-10").unwrap().level, Level::Ok);
        c.cap.warn_at = 50;
        assert_eq!(c.banner(&v, "2026-12-10").unwrap().level, Level::Warn);
        c.mode = Mode::Plan;
        c.plan.monthly_price = Some(40.0);
        let b = c.banner(&v, "2026-12-10").unwrap();
        assert_eq!((b.level, b.exit_code()), (Level::Ok, 0));
        assert!(b.describe().starts_with("plan:"));
    }
}
