# AGENTS.md

Guía para agentes de código que trabajen en este repositorio.

## Qué es light

`light` es un harness mínimo de asistente personal en terminal, escrito en Rust.

- Una sola herramienta para el modelo: `bash`.
- Prompt de sistema corto (~200 palabras).
- El modelo gestiona su propio contexto mediante el comando `ctx`.
- Presupuesto visible en cada turno: tiempo transcurrido, coste en USD y uso de la ventana de contexto.
- Compatible con cualquier API OpenAI-compatible. Los proveedores se declaran en `providers.json`; no se asume ninguno.

## Estructura

```
src/
  main.rs      punto de entrada: REPL (--plain) o TUI, o subcomando `ctx` si se invoca como `light ctx`
  dispatch.rs  enruta cada línea (skill, comando o turno) y ejecuta la acción; devuelve una `ui::Reply`. Lo usan el REPL y la TUI
  agent.rs     bucle del agente (genérico sobre `ChatModel`): turnos, herramientas, confirmaciones, compactación y presupuesto
  client.rs    trait `ChatModel` y cliente HTTP para /chat/completions; registro de proveedores y su guardado explícito
  stream.rs    parser del stream SSE de /chat/completions; separa el razonamiento (`Delta`) de la respuesta
  providers.rs configuración de proveedores (providers.json) y último modelo elegido (state.json)
  provider_form.rs campos y validación del formulario /provider (sin dibujar)
  models.rs    catálogo de modelos por proveedor, listado y selección (/model)
  budget.rs    presupuesto (tiempo, coste, tokens) y su formato
  markdown.rs  render de Markdown (pulldown-cmark) a líneas de ratatui
  banner.rs    cabecera de bienvenida (marca y datos de sesión), para la TUI y --plain
  skills.rs    descubrimiento de skills (SKILL.md), índice del prompt y /skill
  commands.rs  parseo de comandos de barra, catálogo y texto de ayuda
  tui/         interfaz ratatui (pantalla completa o inline, según LIGHT_TUI): mod.rs guarda el estado y el bucle;
               actions.rs (envío y comandos), keys.rs, composer.rs (compositor y sugerencias), form.rs (/provider),
               picker.rs (selector de modelos), search.rs, selection.rs (selección con ratón), clipboard.rs (copia al portapapeles),
               transcript.rs (scroll y volcado), render.rs, text.rs (maquetado puro)
  ui.rs        trait `Ui` (el agente informa y pide aprobación) y `Reply`, la respuesta que muestran REPL y TUI
  error.rs     `Cancelled`: turno cancelado por el usuario
  journal.rs   `Op` y `Event`: operaciones sobre el contexto y su registro en disco
  context.rs   grupos de contexto y operaciones drop/summarize
  ctx.rs       subcomando `ctx` que el modelo invoca desde bash
  mcp.rs       cliente MCP por stdio (JSON-RPC por líneas) y configuración de servidores
  session.rs   directorio de sesión, state.json (tipado: `State`), ops.jsonl y bin/ctx
  conversation.rs `Store`: conversaciones guardadas (JSONL en ~/.local/share/light/conversations), su transcripción y reanudación
  memory.rs    `Memory`: recuerdos del usuario (memory.md en ~/.config/light), sugerencias y su bloque del prompt
  paths.rs     rutas bajo $HOME
  text.rs      vista previa de texto compartida
  testing.rs   directorios temporales para los tests (solo en `cargo test`)
  tools.rs     definición y ejecución de la herramienta bash
tests/
  ctx_cli.rs   tests de integración del subcomando ctx
  fixtures/    servidor MCP simulado en Python para los tests de mcp.rs
```

El modelo usa `ctx` a través del script `bin/ctx` de la sesión, que ejecuta el propio binario con el subcomando `ctx`. Los dos procesos se comunican por archivos dentro del directorio de sesión.

Añade módulos cuando hagan falta; no crees módulos por adelantado.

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

- Proveedores: `~/.config/light/providers.json` (o `LIGHT_PROVIDERS_CONFIG`), escrito desde el formulario `/provider`. La clave se lee de la variable indicada en `api_key_env` y nunca se guarda en light; no se asume ningún proveedor.
- Último proveedor y modelo elegidos: `~/.config/light/state.json`, usado al arrancar.
- `LIGHT_CTX_LIMIT`: tamaño de la ventana de contexto en tokens (por defecto 200000).
- `LIGHT_TUI`: modo de la TUI, `fullscreen` (por defecto, pantalla alternativa) o `inline` (la conversación queda en el historial del terminal; sin scroll, búsqueda ni ratón propios).
- `LIGHT_MCP_CONFIG`: ruta del JSON de servidores MCP (por defecto `~/.config/light/mcp.json`).
- `LIGHT_SKILLS_DIRS`: directorios globales de skills separados por `:` (por defecto `~/.agents/skills`).

Los tests de `mcp.rs` necesitan `python3` en el PATH (usan `tests/fixtures/fake_mcp.py`).

## Convenciones

- Rust edición 2024. Código y nombres en inglés; las cadenas que ve el usuario pueden estar en español.
- Errores: `Result<T, Box<dyn std::error::Error>>`. No introducir `anyhow` ni `thiserror` sin motivo.
- Dependencias mínimas. Cualquier crate nuevo debe justificarse en el mensaje de commit.
- No añadir comentarios salvo que expliquen algo no evidente en el código.
- Antes de cada commit: `cargo fmt`, `cargo clippy --all-targets -- -D warnings` y `cargo test` deben pasar.
- Antes de escribir código que use un crate externo, consulta su documentación actual (Context7).

## Git

- `main` solo recibe merges de trabajo completo, con tests, clippy y fmt en verde.
- Cada cambio vive en una rama con prefijo por tipo (`feat/`, `fix/`, `docs/`, `refactor/`), con uno o varios commits atómicos.
- Se integra en `main` con `git merge --no-ff`, para que cada cambio quede visible en el historial. Después se borra la rama.
- Mensajes de commit en formato conventional commits (`feat:`, `fix:`, `test:`, `docs:`, `refactor:`), en inglés.
- No reescribir historia publicada ni hacer force push sin confirmación.

## Seguridad

- Nunca registrar ni commitear claves de API.
- La herramienta `bash` ejecuta comandos reales en la máquina del usuario. Mantén la confirmación por defecto; solo `ctx` se aprueba automáticamente.
