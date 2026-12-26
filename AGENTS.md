# AGENTS.md

Guía para agentes de código que trabajen en este repositorio.

## Qué es light

`light` es un harness mínimo de asistente personal en terminal, escrito en Rust.

- Una sola herramienta para el modelo: `bash`.
- Prompt de sistema corto (~200 palabras).
- El modelo gestiona su propio contexto mediante el comando `ctx`.
- Presupuesto visible en cada turno: tiempo transcurrido, coste en USD y uso de la ventana de contexto.
- Compatible con cualquier API OpenAI-compatible: OpenRouter si hay `OPENROUTER_API_KEY`, o Ollama local en otro caso.

## Estructura

```
src/
  main.rs      punto de entrada: REPL, o subcomando `ctx` si se invoca como `light ctx`
  client.rs    cliente HTTP para /chat/completions
  providers.rs configuración de proveedores (providers.json) y último modelo elegido (state.json)
  models.rs    listado y selección de modelos (/model)
  agent.rs     bucle del agente: llamadas al modelo, herramientas y confirmaciones
  budget.rs    presupuesto (tiempo, coste, tokens) y su formato
  markdown.rs  render de Markdown (pulldown-cmark) a líneas de ratatui
  skills.rs    descubrimiento de skills (SKILL.md), índice del prompt y /skill
  commands.rs  comandos de barra (/new, /compact, /clear, /exit...) para TUI y --plain
  tui.rs       interfaz ratatui: hilo trabajador, transcripción, compositor y aprobaciones
  ui.rs        trait Ui: el agente informa y pide aprobación por ella (consola o TUI)
  context.rs   grupos de contexto y operaciones drop/summarize
  ctx.rs       subcomando `ctx` que el modelo invoca desde bash
  mcp.rs       cliente MCP por stdio (JSON-RPC por líneas) y configuración de servidores
  session.rs   directorio de sesión, state.json, ops.jsonl y bin/ctx
  tools.rs     definición y ejecución de la herramienta bash
tests/
  ctx_cli.rs   tests de integración del subcomando ctx
  fixtures/    servidor MCP simulado en Python para los tests de mcp.rs
```

El modelo usa `ctx` a través del script `bin/ctx` de la sesión, que ejecuta el propio binario con el subcomando `ctx`. Los dos procesos se comunican por archivos dentro del directorio de sesión.

Los módulos se añaden por fases (ver más abajo). Si un módulo aún no existe, no lo crees por adelantado.

## Comandos

```sh
cargo build            # compilar
cargo run              # arrancar el REPL
cargo run -- --yes     # arrancar sin confirmación para bash
cargo test            # tests unitarios
cargo clippy --all-targets -- -D warnings
cargo fmt
```

Variables de entorno:

- Proveedores: `~/.config/light/providers.json` (o `LIGHT_PROVIDERS_CONFIG`). La clave se lee de la variable indicada en `api_key_env`; nunca se asume ningún proveedor ni clave.
- Último proveedor y modelo elegidos: `~/.config/light/state.json`, usado al arrancar.
- `LIGHT_CTX_LIMIT`: tamaño de la ventana de contexto en tokens (por defecto 200000).
- `LIGHT_MCP_CONFIG`: ruta del JSON de servidores MCP (por defecto `~/.config/light/mcp.json`).

Los tests de `mcp.rs` necesitan `python3` en el PATH (usan `tests/fixtures/fake_mcp.py`).

## Convenciones

- Rust edición 2024. Código y nombres en inglés; las cadenas que ve el usuario pueden estar en español.
- Errores: `Result<T, Box<dyn std::error::Error>>`. No introducir `anyhow` ni `thiserror` sin motivo.
- Dependencias mínimas. Cualquier crate nuevo debe justificarse en el mensaje de commit.
- No añadir comentarios salvo que expliquen algo no evidente en el código.
- Antes de cada commit: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` y `cargo test` deben pasar.
- Antes de escribir código que use un crate externo, consulta su documentación actual (Context7).

## Git

- `main` solo recibe merges de fases completadas.
- Cada fase vive en una rama `phase-N-nombre`, con uno o varios commits atómicos.
- Se integra en `main` con `git merge --no-ff`, para que cada fase quede visible en el historial.
- Mensajes de commit en formato conventional commits (`feat:`, `fix:`, `test:`, `docs:`, `refactor:`), en inglés.
- No reescribir historia publicada ni hacer force push sin confirmación.

## Seguridad

- Nunca registrar ni commitear claves de API.
- La herramienta `bash` ejecuta comandos reales en la máquina del usuario. Mantén la confirmación por defecto; solo `ctx` se aprueba automáticamente.
