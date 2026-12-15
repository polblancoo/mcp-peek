//! Precios estimados por millón de tokens (USD). Son valores por defecto
//! aproximados: sobreescribilos con `Price` propio si cambian.

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Price {
    pub input: f64,
    pub output: f64,
    pub cache_read: f64,
    pub cache_write: f64,
}

impl Price {
    /// Precio por defecto según la familia del modelo (opus / sonnet / haiku).
    pub fn for_model(model: &str) -> Price {
        let m = model.to_ascii_lowercase();
        if m.contains("opus") {
            Price {
                input: 15.0,
                output: 75.0,
                cache_read: 1.5,
                cache_write: 18.75,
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
                input: 3.0,
                output: 15.0,
                cache_read: 0.3,
                cache_write: 3.75,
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
