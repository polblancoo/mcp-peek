# mcp-peek

TUI y librería en Rust para ver **cuánto gastan tus sesiones de Claude Code**:
tokens (entrada, salida, caché), herramientas usadas y costo estimado, leyendo
los logs locales. No manda nada a ningún lado.

```
┌ mcp-peek · 22 sesiones · total ~$120.85 ┐
│ Fin               Proyecto      Msgs  Tokens  Tools  Costo~ │
│▶2026-12-15 12:01  YouTubeTerm    982  170.3M    937  $71.58 │
│ 2026-12-13 14:38  bitacoraai     141   31.5M    156  $14.32 │
└─────────────────────────────────────────┘
```

## Instalación

```sh
cargo install mcp-peek
```

Funciona en Linux, macOS y Windows (lee `~/.claude/projects`).

## Uso

```sh
mcp-peek                 # TUI
mcp-peek --summary       # resumen en texto: totales, por proyecto, por modelo, tools, últimas sesiones
mcp-peek --prices        # muestra los precios en uso (USD por millón de tokens)
mcp-peek --update-prices # baja los precios ahora
mcp-peek --offline       # no usa la red
mcp-peek --dir RUTA      # otra carpeta de logs
mcp-peek --top N         # filas por sección en --summary
```

Teclas: `j`/`k` o flechas para moverte, `g` al inicio, `s` cambia el orden
(fecha → costo → tokens), `q` sale.

## Como librería

```rust
let sesiones = mcp_peek::scan(&mcp_peek::default_root().unwrap())?;
for s in sesiones {
    println!("{} {} tokens ~${:.2}", s.project, s.usage.total(), s.cost);
}
```

`scan` usa precios built-in y no toca la red; para los precios actualizados
usá `scan_with(&root, &PriceTable::load(false))`. `summarize(&sesiones)` arma
los totales por proyecto, modelo y herramienta.

## Precios (se actualizan solos)

El costo es una **estimación**. Los precios por modelo salen del JSON público de
[LiteLLM](https://github.com/BerriAI/litellm) y se guardan en caché
(`~/.cache/mcp-peek/prices.json`; en macOS `~/Library/Caches`, en Windows
`%LOCALAPPDATA%`). Si la caché tiene más de 7 días, la próxima ejecución la
refresca sola.

- Es **un único GET** a `raw.githubusercontent.com`, sin enviar ningún dato tuyo.
- Si falla la red, usa la caché vieja; si no hay caché, una tabla built-in por familia.
- `--offline` evita cualquier request; `--prices` te muestra qué se está usando.

Los tokens salen tal cual de los logs (se deduplican los mensajes que Claude
Code escribe en varias líneas).

## Desarrollo

```sh
cargo test
cargo clippy --all-targets
```

## Licencia

MIT
