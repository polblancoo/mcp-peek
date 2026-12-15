# mcp-peek

TUI, librería y servidor MCP en Rust para ver **cuánto gastan tus sesiones de Claude Code**:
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

### Colores

`--summary`, `--prices` y `--check-budget` salen con colores (la misma paleta del
TUI) cuando van a una terminal. Se apagan solos si la salida va a un pipe o a un
archivo, si existe la variable `NO_COLOR` o con `--color never`; `--color always`
los fuerza (por ejemplo para `less -R`). Los exports (`--export`) nunca llevan color.

### Presupuesto y alertas

```sh
mcp-peek --budget 60                      # barra de presupuesto en el TUI y en --summary
mcp-peek --budget 60 --budget-period week # day, week (últimos 7 días) o month (por defecto)
mcp-peek --budget 60 --check-budget       # sin TUI: imprime el estado y sale con 0 / 1 / 2
mcp-peek --budget 60 --check-budget --notify   # además, notificación de escritorio
export MCP_PEEK_BUDGET=60                 # para no repetir --budget
```

La barra se pone amarilla al 80% y roja al 100%. En el período `month` también
muestra una **proyección a fin de mes** según el ritmo actual. Códigos de
salida de `--check-budget`: `0` bien, `1` cerca del límite, `2` excedido; sirve
para scripts y cron:

```sh
# cada hora, avisa si pasaste el 80% del presupuesto mensual
0 * * * * MCP_PEEK_BUDGET=60 mcp-peek --offline --check-budget --notify
```

El gasto cuenta las sesiones por su **fecha de fin (UTC)**, sin los filtros
`--since`/`--project`. `--notify` usa `notify-send` en Linux y `osascript` en macOS.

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

## Servidor MCP

`mcp-peek serve` es un servidor [MCP](https://modelcontextprotocol.io) por stdio,
**de solo lectura**, para que Claude (u otro cliente MCP) consulte tu gasto:
"¿cuánto llevo este mes?", "¿qué proyecto consume más?".

```sh
cargo install mcp-peek
claude mcp add mcp-peek -- mcp-peek serve        # Claude Code
```

Para Claude Desktop, en `claude_desktop_config.json`:

```json
{ "mcpServers": { "mcp-peek": { "command": "mcp-peek", "args": ["serve"] } } }
```

| Herramienta | Qué hace |
|---|---|
| `usage_summary` | totales y desglose por proyecto, modelo y herramienta (`since`, `project`) |
| `list_sessions` | sesiones con tokens, tools y costo (`limit`, `sort`, `since`, `project`) |
| `budget_status` | gasto vs un presupuesto en USD (`budget`, `period`) con proyección |
| `prices` | precios por modelo y de dónde salen |
| `export` | CSV, JSON o Markdown como texto |

- Lee tus logs locales cada vez que se la consulta; **no modifica nada** ni escribe archivos.
- Por defecto no usa la red: usa la caché de precios (`mcp-peek --update-prices` la renueva) o `serve --online` para permitir refrescarla.
- Ojo con la privacidad: le entrega al modelo los nombres de tus proyectos, fechas y costos.
- Si no definís `budget`, `budget_status` usa la variable de entorno `MCP_PEEK_BUDGET`.

- MCP Registry name: `mcp-name: io.github.polblancoo/mcp-peek`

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
`filter` aplica `--since`/`--project`, `budget::status` calcula el presupuesto, y `export::Format` renderiza CSV, JSON o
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
