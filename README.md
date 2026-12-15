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
mcp-peek --summary       # tabla en texto, sin TUI
mcp-peek --dir RUTA      # otra carpeta de logs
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

`parse_session` te deja parsear un `.jsonl` suelto, y `Price` te deja usar tus
propios precios.

## Sobre el costo

Es una **estimación**: usa precios por millón de tokens por familia de modelo
(opus / sonnet / haiku) que están en `src/pricing.rs` y pueden quedar
desactualizados. Los tokens sí salen tal cual de los logs (se deduplican los
mensajes que Claude Code escribe en varias líneas).

## Desarrollo

```sh
cargo test
cargo clippy --all-targets
```

## Licencia

MIT
