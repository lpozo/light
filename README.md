# light

Harness mínimo de asistente personal para la terminal, escrito en Rust.

- Una herramienta integrada para el modelo: `bash`. Opcionalmente, herramientas de servidores MCP.
- El modelo gestiona su propio contexto con el comando `ctx`: lista, descarta y resume grupos de mensajes.
- Presupuesto visible en cada turno: tiempo transcurrido, coste en USD y uso de la ventana de contexto.
- Cualquier API compatible con OpenAI: OpenRouter, o Ollama en local.

## Uso

```sh
cargo run                       # arranca la interfaz de terminal (TUI)
cargo run -- --yes              # igual, sin pedir confirmación para bash ni MCP (también -y)
cargo run -- --plain            # REPL sencillo, sin pantalla completa
cargo run -- --skills           # arranca con todos los skills activados para el modelo
cargo run -- --skills=local     # arranca solo con los skills locales (también: global)
```

### Proveedores

`light` no asume ningún proveedor. Los añades desde la TUI con `/provider`; si no hay ninguno, el formulario se abre solo al arrancar. Cada uno se guarda en `~/.config/light/providers.json`:

```json
{
  "providers": {
    "ollama": { "base_url": "http://localhost:11434/v1", "model": "qwen3.5:latest" },
    "openrouter": {
      "base_url": "https://openrouter.ai/api/v1",
      "api_key_env": "OPENROUTER_API_KEY",
      "model": "~anthropic/claude-haiku-latest"
    }
  }
}
```

El formulario tiene cuatro campos:

- `Nombre`: identificador sin espacios. Si ya existe, se sustituye.
- `URL base`: URL compatible con OpenAI.
- `Modelo`: modelo que se usa al elegir el proveedor.
- `Variable de la clave` (opcional): nombre de la variable de entorno que contiene la clave, por ejemplo `OPENROUTER_API_KEY`.

La clave nunca se escribe en `light`. El formulario solo pide el nombre de la variable y te avisa si no está definida. Expórtala en tu shell (`export OPENROUTER_API_KEY=...`) y reinicia `light`. Un proveedor sin su variable aparece en `/model` con el motivo.

Al arrancar usa el último proveedor y modelo que elegiste, guardados en `~/.config/light/state.json`. Si no hay ninguno, usa el primer proveedor del archivo, por orden alfabético. Con `--plain` no hay formulario: `/provider` indica dónde está el archivo.

### Variables de entorno

| Variable | Por defecto | Descripción |
| --- | --- | --- |
| `LIGHT_PROVIDERS_CONFIG` | `~/.config/light/providers.json` | Ruta del archivo de proveedores. |
| `LIGHT_CTX_LIMIT` | `200000` | Tamaño de la ventana de contexto en tokens, para el porcentaje del presupuesto. |
| `LIGHT_MCP_CONFIG` | `~/.config/light/mcp.json` | Ruta del archivo de configuración de servidores MCP. |
| `LIGHT_SKILLS_DIRS` | `~/.agents/skills` | Directorios globales de skills, separados por `:`. Los locales (`./.agents/skills`) no cambian. |
| `LIGHT_TUI` | `fullscreen` | Modo de la TUI: `fullscreen` (pantalla alternativa, con scroll propio) o `inline` (se dibuja al pie y la conversación queda en el historial del terminal). |

### Interfaz

La TUI tiene la transcripción (arriba), el compositor de mensajes y una barra de estado (modelo, tiempo, coste, uso de contexto, servidores MCP y un indicador de trabajo). Debajo de la barra, una línea solo aparece cuando hay algo que mostrar: tu posición al desplazarte o la búsqueda en curso. Los atajos se listan con `/help`.

Al arrancar, la transcripción empieza con una cabecera: la marca de light, la versión, el modelo, la carpeta de trabajo y la ayuda. Ctrl+L y `/clear` la borran junto con el resto de la pantalla.

Con `LIGHT_TUI=inline` la TUI no ocupa la pantalla: se dibuja al pie, los mensajes terminados se escriben en el historial del terminal (con su scroll y su búsqueda nativos) y no hay scroll interno, búsqueda ni captura del ratón. Ctrl+L, `/clear` y `/new` limpian solo lo visible.

Atajos (en modo `fullscreen`; en `inline` solo funcionan Enter, Alt+Enter, ↑↓, Esc, Ctrl+O, Ctrl+T, Ctrl+L y Ctrl+C):

| Tecla | Acción |
| --- | --- |
| `Enter` | Enviar el mensaje |
| `Alt+Enter` o `Ctrl+J` | Nueva línea en el mensaje |
| `↑` / `↓` | Historial de mensajes (si el mensaje tiene una sola línea) |
| `PgUp` / `PgDn` | Desplazar la transcripción media pantalla |
| `Ctrl+Home` / `Ctrl+End` | Ir al principio / volver al final (al volver al final se reanuda el seguimiento de la salida) |
| Rueda del ratón | Desplazar la transcripción |
| `Ctrl+F` | Buscar en la transcripción: escribes, `Enter` o `↑` va a la coincidencia anterior, `↓` a la siguiente, `Esc` cierra |
| `Esc` | Cancelar el turno en curso (si no hay turno, no hace nada) |
| `Ctrl+O` | Expandir o contraer las salidas de herramientas |
| `Ctrl+T` | Mostrar u ocultar el pensamiento del modelo |
| `Ctrl+L` | Limpiar la pantalla (no borra el contexto del modelo) |
| `Ctrl+C` | Salir |

Las respuestas se muestran mientras llegan del modelo, con un cursor `▌` al final, y se renderizan como Markdown: encabezados, negritas, cursivas, listas, citas, tablas, enlaces y bloques de código.

Cuando el asistente quiere ejecutar un comando, aparece un diálogo de aprobación: `y` para aceptar, `n` o `Esc` para rechazar. El rechazo se le comunica al modelo, que puede proponer otra cosa.

Las salidas de herramientas se muestran resumidas (cinco líneas) hasta que pulses `Ctrl+O`.

Si el modelo envía su razonamiento (en el campo `reasoning` / `reasoning_content` del stream, o entre etiquetas `<think>` dentro del texto), aparece como una línea plegada «pensamiento · N líneas»; `Ctrl+T` lo despliega. El razonamiento no se guarda en la conversación ni aparece en `--plain`. Con `LIGHT_TUI=inline` se escribe en el historial cuando termina, así que `Ctrl+T` solo afecta a lo que aún no se ha escrito.

Puedes copiar texto de la transcripción arrastrando el ratón sobre él: al soltar el botón se copia al portapapeles (`pbcopy` en macOS, `wl-copy` o `xclip` en Linux). Las líneas que el ancho de la pantalla ha partido se copian unidas, así que una instrucción sale tal cual. Como light captura el ratón en pantalla completa, la selección nativa del terminal no funciona ahí; con `LIGHT_TUI=inline` sí.

Comandos:

Al escribir `/` se despliega la lista de comandos y se filtra mientras escribes. `Tab` completa el comando resaltado, `↑`/`↓` cambian el resaltado, `Enter` completa si el texto aún no es el comando completo (y lo ejecuta si lo es), y `Esc` cierra la lista.

- `/model`: en la TUI abre un selector con los modelos de los proveedores de `providers.json`. Te mueves con `↑`/`↓`, `PgUp`/`PgDn` o `Home`/`End`, escribes para filtrar, eliges con `Enter` y cierras con `Esc`. El activo lleva un `*`. Los modelos de embeddings no se listan. En `--plain` solo imprime la lista.
- `/model <texto>`: si el texto es un id de modelo, cambia a ese modelo; si no, lista los modelos que lo contienen (por ejemplo `/model haiku`).
- `/model <proveedor> <modelo>`: cambia de proveedor y de modelo a la vez.
- La última elección se guarda en `~/.config/light/state.json` y se usa al arrancar.
- `/new`: empieza una conversación nueva: sesión nueva, transcripción y contexto vacíos, y presupuesto a cero. El directorio de la sesión anterior se borra.
- `/resume [número|id]`: sin argumento, lista las conversaciones guardadas (la más reciente primero). Con un número o un id, retoma esa conversación: la transcripción vuelve a la pantalla y el modelo recibe el mismo contexto que tenía. Ver [Conversaciones](#conversaciones).
- `/memory [list|add <texto>|del <número>]`: lista, añade o borra recuerdos sobre ti. Se envían al modelo en cada turno. Ver [Memoria](#memoria).
- `/compact`: el modelo resume la conversación y el resumen sustituye al historial para liberar contexto. El resumen conserva los datos que has dado y las decisiones tomadas.
- `/clear`: borra la pantalla y el contexto del modelo, sin cambiar de sesión ni reiniciar el presupuesto.
- `/skills`: lista los skills; `*` marca los que el modelo puede usar.
- `/skills on [global|local|all|nombre...]`: activa skills para el modelo durante la sesión. Sin argumento activa todos; con nombres activa solo esos; con un ámbito activa los de ese grupo.
- `/skills off [global|local|all|nombre...]`: desactiva skills. Sin argumento los desactiva todos.
- `/skill <nombre> [tarea]`: aplica un skill a la tarea indicada, esté o no activado para el modelo.
- `/mcp`: lista los servidores MCP y su estado: `activo` (el modelo ve sus herramientas) o `inactivo` (configurado pero no ofrecido al modelo; no se lanza hasta `/mcp on`).
- `/mcp on [nombre...]`: lanza y activa servidores para el modelo durante la sesión. Sin nombres activa todos.
- `/mcp off [nombre...]`: deja de ofrecer sus herramientas al modelo. Sin nombres apaga todos. El proceso sigue vivo hasta cerrar `light`.
- `/mcp <url> [--token-env VAR]`: añade un servidor MCP remoto (Streamable HTTP) y lo conecta. El nombre sale del host. Si el servidor pide autenticación, indica la variable de entorno con el token; el token no se guarda, solo el nombre de la variable.
- `/mcp add <nombre> <comando> [args...]`: guarda un servidor en `mcp.json` como inactivo (no admite comillas ni variables de entorno). Actívalo después con `/mcp on <nombre>`.
- `/provider`: abre el formulario para añadir o sustituir un proveedor.
- `/help`: muestra los atajos y los comandos.
- `/exit` (o `/quit`): sale del programa.

Con `--plain` se usa un REPL de línea, con las mismas confirmaciones y los mismos comandos. Sirve para pipes o terminales sin soporte de pantalla completa.

## Cómo funciona

1. Cada mensaje del usuario se envía al modelo junto con la herramienta `bash`.
2. Si el modelo pide ejecutar un comando, `light` lo muestra y pide confirmación (diálogo en la TUI, `[s/N]` con `--plain`). Los comandos `ctx ...` se aprueban automáticamente.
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

Al arrancar no se lanza ningún servidor: todos empiezan inactivos, igual que los skills empiezan desactivados. Con `/mcp on <nombre>` `light` lanza ese servidor, negocia el protocolo (revisión `2025-11-25`) y lista sus herramientas; con `/mcp off <nombre>` dejan de ofrecerse al modelo. Cada herramienta se expone como `mcp__<servidor>__<herramienta>`. Los servidores remotos usan el transporte Streamable HTTP: se configuran con `"url"` (y `"token_env"` si necesitan token) en lugar de `command`, y `/mcp <url>` lo escribe por ti. Las llamadas siguen la misma confirmación que `bash` (`[s/N]`, o nada con `--yes`).

- Si un servidor no arranca o no responde, se muestra un aviso y el resto sigue funcionando.
- Solo se usan los resultados de texto. Las imágenes y recursos no se pasan al modelo.
- Los servidores se cierran al salir.

### Skills

Un skill es un directorio con un `SKILL.md` que tiene frontmatter `name` y `description`. `light` los lee de dos sitios:

- **Locales:** `./.agents/skills` del directorio desde el que arrancas `light`. Son los del proyecto.
- **Globales:** `~/.agents/skills`, o los directorios de `LIGHT_SKILLS_DIRS`.

Si un skill local y otro global tienen el mismo nombre, gana el local.

- Por defecto los skills están **desactivados**: el prompt no incluye su lista, así que el modelo no gasta contexto en ellos.
- Actívalos con `/skills on <nombre>`, con `/skills on` (todos), `/skills on local` o `/skills on global`, o con `--skills`, `--skills=local` o `--skills=global` al arrancar. El prompt de sistema incluye entonces la lista del ámbito elegido (nombre, descripción recortada y ruta), y cuando una tarea encaja el modelo lee el `SKILL.md` con `bash` (`cat` o `sed -n`) y lo sigue. `/skills off` lo desactiva de nuevo.
- `/skills` muestra cuántos skills están activos y marca con `*` los que el modelo puede usar. Cada grupo (`Locales`, `Globales`) se lista aparte.
- Los skills con `disable-model-invocation: true` no se ofrecen al modelo nunca; solo se usan con `/skill`.
- `/skill <nombre> [tarea]` carga un skill concreto en el mensaje, sin activar la lista para el resto de la sesión.

No hay una herramienta nueva: los skills usan el mismo `bash`, así que la confirmación de comandos sigue aplicando.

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

Cada ejecución crea un directorio en el directorio temporal del sistema (`light-<pid>-<tiempo>-<contador>`), con `state.json`, `ops.jsonl` y `bin/ctx`. La ruta aparece en el arranque de `--plain` y, en la TUI, al usar `/new`. El directorio se borra al salir y al empezar una conversación nueva con `/new`. La sesión es solo el estado de trabajo de la ejecución; lo que dura entre ejecuciones son las conversaciones.

### Conversaciones

Cada conversación se guarda en `~/.local/share/light/conversations/<id>.jsonl`, un evento por línea y solo se añade al final: los mensajes del usuario, las respuestas del asistente, las salidas de las herramientas, los cambios de `ctx` (drop y summarize), la compactación, `/clear` y el presupuesto (gasto y tiempo) al terminar cada turno. Como se guarda todo, un `ctx drop` no borra nada del archivo: solo cambia lo que ve el modelo.

- El directorio tiene permisos `0700` y los archivos `0600`, porque contienen lo que has escrito y las salidas de los comandos (pueden incluir datos sensibles).
- Una conversación nace con su primer mensaje; no se crea archivo para una sesión vacía.
- `/resume` reconstruye el contexto reproduciendo el archivo, así que el modelo recuerda lo que se habló, también tras cerrar light. El tiempo y el gasto acumulados se restauran.
- Los cambios se escriben al terminar cada turno, al compactar y al hacer `/clear`. Si light se cierra a mitad de un turno, ese turno se pierde.
- Con `--plain`, `/resume` imprime la transcripción en lugar de dibujarla.

### Memoria

Los recuerdos son datos que quieres que el modelo tenga siempre presentes: quién eres, en qué trabajas, cómo prefieres las respuestas. Se guardan en `~/.config/light/memory.md`, un recuerdo por línea:

```
- Me llamo Pepe y trabajo en light
- Prefiero respuestas cortas
```

- `/memory` (o `/memory list`) los numera.
- `/memory add <texto>` añade uno. Debe ocupar una sola línea.
- `/memory suggest` pide al modelo que proponga recuerdos a partir de la conversación actual. Muestra una lista numerada y no guarda nada.
- `/memory accept <números>` guarda las sugerencias que elijas (`/memory accept 1 3`). Después la lista se descarta, así que hay que pedir `suggest` de nuevo para otra tanda. Cada `suggest` es una llamada al modelo y suma al presupuesto.
- `/memory del <número>` borra el que indiques por su número. Light reescribe el archivo al añadir o borrar, así que se pierde el formato que hubieras puesto a mano.
- Los recuerdos van en el prompt de sistema de cada turno. Si editas el archivo a mano, el cambio se aplica en el turno siguiente.

Los recuerdos no se extraen automáticamente: el modelo solo propone, y solo se guarda lo que aceptas. Las sugerencias se piden de la conversación actual, así que si quieres sacar recuerdos de una conversación guardada, primero retómala con `/resume`.

## Desarrollo

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt
```

Los tests de `mcp.rs` necesitan `python3` en el PATH.

## Limitaciones

- No hay sandbox: los comandos se ejecutan con los permisos del usuario. Usa la confirmación.
- Las conversaciones guardadas no se pueden borrar desde light: hay que eliminar los archivos de `~/.local/share/light/conversations/` a mano.
- El cálculo de tokens es una aproximación.
- Cancelar (`Esc`) corta el stream, mata el comando de `bash` en marcha y evita los siguientes pasos. No puede interrumpir una llamada MCP ya enviada: esa termina y luego se detiene el turno. El mensaje y los pasos completados se conservan, y el modelo recibe una nota de que el turno se canceló.
- Mientras el modelo piensa antes de su primer token, la cancelación se aplica en cuanto llega el siguiente fragmento.
