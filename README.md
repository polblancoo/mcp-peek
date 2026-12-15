# mcp-peek

TUI y librería en Rust para ver **cuánto gastan tus sesiones de Claude Code**:
tokens (entrada, salida, caché), herramientas usadas y costo estimado, leyendo
los logs locales. No manda nada a ningún lado.

Una UI con colores (Tokyo Night), tarjetas con totales y % de caché, barras de
costo por fila, un sparkline del costo diario y cuatro vistas: **Sesiones**,
**Proyectos**, **Modelos** y **Herramientas**.

## Instalación

```sh
cargo install mcp-peek
```

Funciona en Linux, macOS y Windows (lee `~/.claude/projects`).

## Uso

```sh
mcp-peek                       # TUI
mcp-peek --summary             # resumen en texto: totales, por proyecto, por modelo, tools
mcp-peek --since 7d            # solo los últimos 7 días (o --since 2026-12-01)
mcp-peek --project youtube     # solo proyectos cuyo nombre contenga el texto
mcp-peek --prices              # precios en uso (USD por millón de tokens)
mcp-peek --update-prices       # baja los precios ahora
mcp-peek --offline             # no usa la red
mcp-peek --dir RUTA            # otra carpeta de logs
```

Los filtros se combinan con todo lo demás (TUI, `--summary` y `--export`).

### Exportar

```sh
mcp-peek --export csv  -o sesiones.csv     # una fila por sesión
mcp-peek --export json -o todo.json        # resumen + sesiones
mcp-peek --export md   > reporte.md        # reporte listo para pegar
mcp-peek --since 30d --export csv | less   # sin -o va a stdout
```

Dentro del TUI: `e` exporta CSV, `E` JSON y `M` Markdown a
`mcp-peek-FECHA.ext` en la carpeta actual (respeta el filtro activo).

### Teclas del TUI

| Tecla | Acción |
|---|---|
| `Tab` / `1`-`4` | cambiar de vista |
| `j` `k` / flechas, `PgUp` `PgDn`, `g` `G` | moverse |
| `s` | ordenar sesiones: fecha → costo → tokens |
| `/` | filtrar por proyecto (`Enter` fija, `Esc` limpia) |
| `e` `E` `M` | exportar CSV / JSON / Markdown |
| `q` | salir |

## Como librería

```rust
let sesiones = mcp_peek::scan(&mcp_peek::default_root().unwrap())?;
for s in sesiones {
    println!("{} {} tokens ~${:.2}", s.project, s.usage.total(), s.cost);
}
```

`scan` usa precios built-in y no toca la red; para los precios actualizados
usá `scan_with(&root, &PriceTable::load(false))`. `summarize(&sesiones)` arma
los totales por proyecto, modelo y herramienta, `daily` el costo por día,
`filter` aplica `--since`/`--project`, y `export::Format` renderiza CSV, JSON o
Markdown.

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
