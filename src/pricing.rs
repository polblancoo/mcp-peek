//! Precios por millón de tokens (USD).
//!
//! La fuente es el JSON público de LiteLLM
//! (`model_prices_and_context_window.json`). Se cachea en disco y se refresca
//! solo cuando tiene más de [`MAX_AGE_SECS`]. Si no hay red ni caché, se usa
//! una tabla built-in por familia (opus / sonnet / haiku).

use serde_json::{Map, Value, json};
use std::collections::HashMap;
use std::path::PathBuf;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const SOURCE_URL: &str =
    "https://raw.githubusercontent.com/BerriAI/litellm/main/model_prices_and_context_window.json";
/// Una semana.
pub const MAX_AGE_SECS: u64 = 7 * 24 * 3600;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    /// Precio built-in según la familia del modelo (opus / sonnet / haiku).
    pub fn for_model(model: &str) -> Price {
        let m = model.to_ascii_lowercase();
        if m.contains("opus") {
            Price {
                input: 4.0,
                output: 20.0,
                cache_read: 0.2,
                cache_write: 5.0,
            }
        } else if m.contains("haiku") {
            Price {
                input: 1.0,
                output: 5.0,
                cache_read: 0.1,
                cache_write: 1.25,
            }
        } else {
            Price {
                input: 2.0,
                output: 10.0,
                cache_read: 0.1,
                cache_write: 2.5,
            }
        }
    }

    pub fn cost(&self, u: &crate::Usage) -> f64 {
        (u.input as f64 * self.input
            + u.output as f64 * self.output
            + u.cache_read as f64 * self.cache_read
            + u.cache_write as f64 * self.cache_write)
            / 1_000_000.0
    }
}

/// De dónde salieron los precios de una [`PriceTable`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    Builtin,
    /// Caché en disco; segundos desde epoch en que se descargó.
    Cached(u64),
}

#[derive(Debug, Clone)]
pub struct PriceTable {
    models: HashMap<String, Price>,
    pub source: Source,
}

impl PriceTable {
    /// Solo la tabla built-in por familia.
    pub fn builtin() -> Self {
        PriceTable {
            models: HashMap::new(),
            source: Source::Builtin,
        }
    }

    pub fn len(&self) -> usize {
        self.models.len()
    }

    pub fn is_empty(&self) -> bool {
        self.models.is_empty()
    }

    /// Modelos conocidos, ordenados por nombre.
    pub fn models(&self) -> Vec<(&str, Price)> {
        let mut v: Vec<_> = self.models.iter().map(|(k, p)| (k.as_str(), *p)).collect();
        v.sort_by(|a, b| a.0.cmp(b.0));
        v
    }

    /// Exacto, luego el prefijo más largo (ignora sufijos de fecha), luego la familia.
    pub fn price(&self, model: &str) -> Price {
        if let Some(p) = self.models.get(model) {
            return *p;
        }
        self.models
            .iter()
            .filter(|(k, _)| model.starts_with(k.as_str()) || k.starts_with(model))
            .max_by_key(|(k, _)| k.len().min(model.len()))
            .map(|(_, p)| *p)
            .unwrap_or_else(|| Price::for_model(model))
    }

    fn from_cache_json(v: &Value) -> Option<Self> {
        let at = v.get("fetched_at")?.as_u64()?;
        let mut models = HashMap::new();
        for (k, a) in v.get("models")?.as_object()? {
            let a = a.as_array()?;
            let f = |i: usize| a.get(i).and_then(Value::as_f64);
            models.insert(
                k.clone(),
                Price {
                    input: f(0)?,
                    output: f(1)?,
                    cache_read: f(2)?,
                    cache_write: f(3)?,
                },
            );
        }
        Some(PriceTable {
            models,
            source: Source::Cached(at),
        })
    }

    /// Lee la caché en disco, si existe y es válida.
    pub fn from_cache() -> Option<Self> {
        let text = std::fs::read_to_string(cache_path()?).ok()?;
        Self::from_cache_json(&serde_json::from_str(&text).ok()?)
    }

    pub fn age_secs(&self) -> Option<u64> {
        match self.source {
            Source::Builtin => None,
            Source::Cached(at) => Some(now().saturating_sub(at)),
        }
    }

    /// Caché si está fresca; si no, intenta refrescar (si `offline` es falso)
    /// y ante cualquier falla cae a la caché vieja o a la tabla built-in.
    pub fn load(offline: bool) -> Self {
        Self::load_with(offline, MAX_AGE_SECS)
    }

    /// Igual que [`PriceTable::load`] con un máximo de antigüedad propio (en segundos).
    pub fn load_with(offline: bool, max_age_secs: u64) -> Self {
        let cached = Self::from_cache();
        let fresh = cached
            .as_ref()
            .and_then(|t| t.age_secs())
            .is_some_and(|a| a < max_age_secs);
        if fresh || offline {
            return cached.unwrap_or_else(Self::builtin);
        }
        Self::refresh()
            .ok()
            .or(cached)
            .unwrap_or_else(Self::builtin)
    }

    /// Descarga los precios, los guarda en caché y devuelve la tabla.
    pub fn refresh() -> anyhow::Result<Self> {
        let body = ureq::get(SOURCE_URL)
            .header("User-Agent", "mcp-peek")
            .config()
            .timeout_global(Some(Duration::from_secs(15)))
            .build()
            .call()?
            .body_mut()
            .with_config()
            .limit(64 * 1024 * 1024)
            .read_to_string()?;
        let table = Self::parse_litellm(&serde_json::from_str(&body)?, now())?;
        table.save()?;
        Ok(table)
    }

    /// Extrae los modelos `claude-*` del JSON de LiteLLM.
    pub fn parse_litellm(v: &Value, fetched_at: u64) -> anyhow::Result<Self> {
        let obj = v
            .as_object()
            .ok_or_else(|| anyhow::anyhow!("formato inesperado"))?;
        let mut models = HashMap::new();
        for (k, m) in obj {
            if !k.starts_with("claude-") {
                continue;
            }
            let per_m = |key: &str| m.get(key).and_then(Value::as_f64).map(|x| x * 1e6);
            if let (Some(i), Some(o)) = (
                per_m("input_cost_per_token"),
                per_m("output_cost_per_token"),
            ) {
                models.insert(
                    k.clone(),
                    Price {
                        input: i,
                        output: o,
                        cache_read: per_m("cache_read_input_token_cost").unwrap_or(i * 0.1),
                        cache_write: per_m("cache_creation_input_token_cost").unwrap_or(i * 1.25),
                    },
                );
            }
        }
        if models.is_empty() {
            anyhow::bail!("no encontré modelos claude-* en la fuente");
        }
        Ok(PriceTable {
            models,
            source: Source::Cached(fetched_at),
        })
    }

    fn save(&self) -> anyhow::Result<()> {
        let path = cache_path().ok_or_else(|| anyhow::anyhow!("sin carpeta de caché"))?;
        std::fs::create_dir_all(path.parent().unwrap())?;
        let at = match self.source {
            Source::Cached(at) => at,
            Source::Builtin => now(),
        };
        let models: Map<String, Value> = self
            .models
            .iter()
            .map(|(k, p)| {
                (
                    k.clone(),
                    json!([p.input, p.output, p.cache_read, p.cache_write]),
                )
            })
            .collect();
        std::fs::write(
            &path,
            serde_json::to_string(&json!({"fetched_at": at, "models": models}))?,
        )?;
        Ok(())
    }
}

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// `$XDG_CACHE_HOME`, `~/.cache`, `~/Library/Caches` o `%LOCALAPPDATA%` + `mcp-peek/prices.json`.
pub fn cache_path() -> Option<PathBuf> {
    let env = |k: &str| std::env::var_os(k).map(PathBuf::from);
    let base = if cfg!(windows) {
        env("LOCALAPPDATA")?
    } else if cfg!(target_os = "macos") {
        env("HOME")?.join("Library/Caches")
    } else {
        env("XDG_CACHE_HOME").or_else(|| env("HOME").map(|h| h.join(".cache")))?
    };
    Some(base.join("mcp-peek").join("prices.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "gpt-4": {"input_cost_per_token": 1e-5, "output_cost_per_token": 2e-5},
            "claude-sonnet-5-5": {"input_cost_per_token": 2e-6, "output_cost_per_token": 1e-5,
                "cache_read_input_token_cost": 1e-7, "cache_creation_input_token_cost": 2.5e-6},
            "claude-opus-5": {"input_cost_per_token": 4e-6, "output_cost_per_token": 2e-5}
        })
    }

    #[test]
    fn parses_only_claude_models_per_million() {
        let t = PriceTable::parse_litellm(&sample(), 100).unwrap();
        assert_eq!(t.len(), 2);
        let p = t.price("claude-sonnet-5-5");
        assert!((p.input - 2.0).abs() < 1e-9 && (p.output - 10.0).abs() < 1e-9);
        assert!((p.cache_read - 0.1).abs() < 1e-9);
        // sin campos de caché: se derivan del input
        assert!((t.price("claude-opus-5").cache_read - 0.4).abs() < 1e-9);
    }

    #[test]
    fn lookup_handles_date_suffix_and_unknown() {
        let t = PriceTable::parse_litellm(&sample(), 100).unwrap();
        assert_eq!(
            t.price("claude-sonnet-5-5-20260101"),
            t.price("claude-sonnet-5-5")
        );
        assert_eq!(t.price("claude-haiku-9"), Price::for_model("haiku"));
        assert!(PriceTable::parse_litellm(&json!({"gpt-4": {}}), 1).is_err());
    }

    #[test]
    fn cache_roundtrip_json() {
        let t = PriceTable::parse_litellm(&sample(), 123).unwrap();
        let models: Map<String, Value> = t
            .models
            .iter()
            .map(|(k, p)| {
                (
                    k.clone(),
                    json!([p.input, p.output, p.cache_read, p.cache_write]),
                )
            })
            .collect();
        let back =
            PriceTable::from_cache_json(&json!({"fetched_at": 123, "models": models})).unwrap();
        assert_eq!(back.source, Source::Cached(123));
        assert_eq!(
            back.price("claude-sonnet-5-5"),
            t.price("claude-sonnet-5-5")
        );
    }
}
