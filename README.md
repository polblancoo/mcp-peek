# mcp-peek

TUI, librería y servidor MCP en Rust para ver **cuánto gastan tus sesiones de Claude Code**:
tokens (entrada, salida, caché), herramientas usadas y costo estimado, leyendo
los logs locales. No manda nada a ningún lado.

Una UI con colores (Tokyo Night), tarjetas con totales y % de caché, barras de
costo por fila, un sparkline del costo diario y cinco vistas: **Sesiones**,
**Proyectos**, **Modelos**, **Herramientas** y **Ventanas**.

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

### Uso por ventanas de tiempo

Los planes con abono limitan el uso por **ventanas** (de unas horas y semanales), no en
dólares. `mcp-peek` no puede conocer tu límite (no está en los logs locales: eso se ve
con `/usage` en Claude Code), pero sí te muestra **cuánto usaste hace poco y cómo se
compara con tu propio pico**:

```
VENTANAS (a precio API)
  últimas 5 h         32.4M tok $    6.49  57% de tu pico de 5 h
  últimas 24 h        54.6M tok $   10.24
  últimos 7 días     252.2M tok $   50.10
  pico de 5 h (30 días): $11.45, hace 4 d
```

Está en `--summary`, en la pestaña **Ventanas** del TUI (tecla `5`) y en la
herramienta MCP `usage_windows`. Es una referencia para dosificar el uso: el pico es
lo más que gastaste en un tramo de 5 horas, no un límite.

### Configuración y modos

`mcp-peek` guarda sus preferencias en un archivo (`mcp-peek config path` te dice dónde;
por defecto `~/.config/mcp-peek/config.toml`) y se maneja desde la propia herramienta:

```sh
mcp-peek config                      # muestra todo lo configurado
mcp-peek config set mode cap         # cambia un valor
mcp-peek config set cap.budget 60
```

Tres **modos** (`mode`), también ciclables dentro del TUI con la tecla `m` (se guarda solo):

| Modo | Qué muestra |
|---|---|
| `info` | solo datos, sin barras ni alertas (por defecto) |
| `cap` | **tope de gasto**: barra y alertas al llegar a `cap.warn_at` % (80 por defecto) y al 100 % |
| `plan` | para quien paga un abono fijo: cuánto vale lo que usaste (a precio API) frente a `plan.monthly_price`, **sin alertas rojas** |

| Clave | Valores |
|---|---|
| `mode` | `info`, `cap`, `plan` |
| `cap.budget` | tope en USD (`none` lo quita) |
| `cap.period` | `day`, `week`, `month` |
| `cap.warn_at` | 1-100 |
| `plan.monthly_price` | lo que pagás por mes en USD |
| `display.color` | `auto`, `always`, `never` |
| `display.top` | filas por sección en `--summary` |
| `display.default_tab` | `sessions`, `projects`, `models`, `tools` |
| `prices.offline` | `true`/`false` |
| `prices.refresh_days` | cada cuántos días se renuevan los precios |

Precedencia: **opciones de línea de comandos > variables de entorno > archivo**. Un
`--budget 60` puntual fuerza el modo `cap` sin tocar tu archivo. El archivo es TOML
común: podés editarlo a mano, y si tiene una clave mal escrita te avisa en vez de ignorarla.

### ¿Pagás un abono (Pro/Max)? Usá el modo `plan`

El costo que muestra `mcp-peek` es lo que el mismo uso **habría costado a precio de API**.
Con un abono fijo eso no es un crédito en dólares: tu plan te da un cupo de uso con
límites que se reinician por ventanas de horas y por semana. Por eso un tope en
dólares (`cap`) te marcaría "excedido" sin que hayas pagado de más. Lo que corresponde es:

```sh
mcp-peek config set mode plan
mcp-peek config set plan.monthly_price 20     # lo que pagás por mes
```

Te muestra cuántas veces recuperás el precio del plan ("aprovechás 2.8× lo que pagás"),
con una proyección a fin de mes y sin alertas rojas. Ojo: `mcp-peek` **no sabe cuánto
cupo te queda**; eso no está en los logs locales. Tus límites reales los ves con
`/usage` dentro de Claude Code.

### Presupuesto y alertas

(Pensado para quien **paga por API**: ahí el costo estimado sí es tu gasto real.)

```sh
mcp-peek --budget 60                      # barra de presupuesto en el TUI y en --summary
mcp-peek --budget 60 --budget-period week # day, week (últimos 7 días) o month (por defecto)
mcp-peek --budget 60 --check-budget       # sin TUI: imprime el estado y sale con 0 / 1 / 2
mcp-peek --check-budget                   # usa cap.budget del archivo de configuración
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
| `Tab` / `1`-`5` | cambiar de vista |
| `j` `k` / flechas, `PgUp` `PgDn`, `g` `G` | moverse |
| `s` | ordenar sesiones: fecha → costo → tokens |
| `/` | filtrar por proyecto (`Enter` fija, `Esc` limpia) |
| `e` `E` `M` | exportar CSV / JSON / Markdown |
| `m` | cambiar de modo: info → cap → plan (se guarda) |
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
| `usage_windows` | uso de las últimas 5 h / 24 h / 7 d / 30 d y tu pico de 5 h (referencia, no el límite del plan) |
| `prices` | precios por modelo y de dónde salen |
| `export` | CSV, JSON o Markdown como texto |

- Lee tus logs locales cada vez que se la consulta; **no modifica nada** ni escribe archivos.
- Por defecto no usa la red: usa la caché de precios (`mcp-peek --update-prices` la renueva) o `serve --online` para permitir refrescarla.
- Ojo con la privacidad: le entrega al modelo los nombres de tus proyectos, fechas y costos.
- Si no pasás `budget`, `budget_status` usa `MCP_PEEK_BUDGET` o `cap.budget` de tu configuración.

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
