# light

Harness mínimo de asistente personal para la terminal, escrito en Rust.

- Una herramienta integrada para el modelo: `bash`. Opcionalmente, herramientas de servidores MCP.
- El modelo gestiona su propio contexto con el comando `ctx`: lista, descarta y resume grupos de mensajes.
- Presupuesto visible en cada turno: tiempo transcurrido, coste en USD y uso de la ventana de contexto.
- Cualquier API compatible con OpenAI: OpenRouter, o Ollama en local.

## Uso

```sh
cargo run                       # arranca el REPL
cargo run -- --yes              # ejecuta comandos de bash sin pedir confirmación
```

Con OpenRouter:

```sh
export OPENROUTER_API_KEY=...
cargo run
```

Sin `OPENROUTER_API_KEY` usa Ollama en `http://localhost:11434/v1`.

### Variables de entorno

| Variable | Por defecto | Descripción |
| --- | --- | --- |
| `OPENROUTER_API_KEY` | — | Si está definida, usa OpenRouter. |
| `LIGHT_MODEL` | `~anthropic/claude-haiku-latest` (OpenRouter) o `qwen3.5:latest` (Ollama) | Modelo a usar. |
| `LIGHT_BASE_URL` | según proveedor | URL base de la API compatible con OpenAI. |
| `LIGHT_CTX_LIMIT` | `200000` | Tamaño de la ventana de contexto en tokens, para el porcentaje del presupuesto. |
| `LIGHT_MCP_CONFIG` | `~/.config/light/mcp.json` | Ruta del archivo de configuración de servidores MCP. |

### Comandos del REPL

- `/exit`: sale del programa.

## Cómo funciona

1. Cada mensaje del usuario se envía al modelo junto con la herramienta `bash`.
2. Si el modelo pide ejecutar un comando, `light` lo muestra y pide confirmación (`[s/N]`). Los comandos `ctx ...` se aprueban automáticamente.
3. El resultado (stdout, stderr y código de salida) vuelve al modelo, que continúa hasta responder sin herramientas o hasta 30 pasos.

### Servidores MCP

`light` puede conectarse a servidores [MCP](https://modelcontextprotocol.io) por stdio. Crea `~/.config/light/mcp.json` con el mismo formato que usan otros clientes:

```json
{
  "mcpServers": {
    "fs": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/ruta/permitida"],
      "env": {}
    }
  }
}
```

Al arrancar, `light` lanza cada servidor, negocia el protocolo (revisión `2025-11-25`) y lista sus herramientas. Cada herramienta se expone al modelo como `mcp__<servidor>__<herramienta>`. Las llamadas siguen la misma confirmación que `bash` (`[s/N]`, o nada con `--yes`).

- Si un servidor no arranca o no responde, se muestra un aviso y el resto sigue funcionando.
- Solo se usan los resultados de texto. Las imágenes y recursos no se pasan al modelo.
- Los servidores se cierran al salir.

### Gestión del contexto

El historial se organiza en grupos: cada mensaje del usuario y cada respuesta del asistente con sus resultados de herramientas forman un grupo con un `id`. El modelo puede usar `ctx` desde bash:

- `ctx list`: muestra los grupos con su id, tamaño aproximado y un fragmento.
- `ctx drop <id> ...`: elimina grupos.
- `ctx summarize <id> ... -- <resumen>`: sustituye grupos por un resumen escrito por el modelo.
- `ctx budget`: muestra el presupuesto actual.

Las operaciones se encolan y se aplican antes de la siguiente llamada al modelo.

### Presupuesto

Al final de cada respuesta, `light` muestra una línea como:

```
[elapsed 42s · spend $0.0031 · context 3200/200000 tokens (1.6%)]
```

El coste viene del campo `usage.cost` que devuelve OpenRouter; con Ollama el coste es 0. El uso de contexto es una estimación (≈ 4 caracteres por token). El presupuesto solo informa: no detiene al agente.

### Sesiones

Cada ejecución crea un directorio en el directorio temporal del sistema (`light-<pid>-<timestamp>`), con `state.json`, `ops.jsonl` y `bin/ctx`. La ruta aparece al arrancar. Los directorios no se borran automáticamente.

## Desarrollo

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt
```

## Limitaciones

- No hay sandbox: los comandos se ejecutan con los permisos del usuario. Usa la confirmación.
- El historial no persiste entre ejecuciones.
- El cálculo de tokens es una aproximación.
