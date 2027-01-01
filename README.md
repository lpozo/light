# Light

A minimal personal assistant harness for the terminal, written in Rust.

- **Lazy.** Starts with a short system prompt, your memory, and one tool: `bash`. Skills, MCP servers, and web tools stay off until you enable them.
- **Self-managed context.** The model trims its own history with the `ctx` command.
- **Visible budget.** Every turn shows elapsed time, cost in USD, and context usage.
- **Any OpenAI-compatible API.** OpenRouter, Ollama, and others.

## Install

On macOS and Linux:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/lpozo/light/releases/latest/download/light-installer.sh | sh
```

On Windows, in PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/lpozo/light/releases/latest/download/light-installer.ps1 | iex"
```

Prebuilt binaries cover macOS (Apple Silicon and Intel), Linux (x86_64 and arm64), and Windows (x86_64). Until the first release, build with `cargo run`.

On Windows, the `bash` tool needs [Git for Windows](https://gitforwindows.org).

## Quick start

```sh
light              # terminal interface (TUI)
light --plain      # line-based REPL
light --yes        # skip confirmations for bash and MCP (-y)
```

Add a provider with `/provider`, then pick a model with `/model`. Options to enable optional features at startup:

- `--skills`, `--skills=local`, `--skills=global`
- `--web`

## Providers

Light assumes no provider. `/provider` saves them to `~/.config/light/providers.json`:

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

The form asks for a name, base URL, model, and optionally the name of the environment variable holding the key. Light never stores the key: export it in your shell (`export OPENROUTER_API_KEY=...`) and restart. A provider whose variable is missing still appears in `/model`, with the reason.

Light restarts with the last provider and model you selected, saved in `~/.config/light/state.json`.

## Optional features

These are off at startup, so the model's context stays small.

| Feature | Enable | Disable |
| --- | --- | --- |
| Skills | `/skills on`, or `--skills` | `/skills off` |
| MCP servers | `/mcp on [name...]` | `/mcp off [name...]` |
| Web tools | `/web on`, or `--web` | `/web off` |

Disabling takes effect without restarting. An MCP process that is already running stays alive until Light exits.

## Slash Commands

| Command | Description |
| --- | --- |
| `/model [text]` | Open the model picker (TUI). `/model haiku` lists matches; `/model <provider> <model>` switches both. |
| `/provider` | Add or replace a provider. |
| `/new` | Start a new conversation with an empty context and budget. |
| `/resume [number\|id]` | List saved conversations, or resume one. |
| `/memory [list\|add <text>\|suggest\|accept <n...>\|del <n>]` | Manage what the model remembers about you. |
| `/compact` | Summarize the history to free context. |
| `/clear` | Clear the screen and the model's context. Keeps the session and budget. |
| `/skills [on\|off] [global\|local\|all\|name...]` | List skills, or enable and disable them. |
| `/skill <name> [task]` | Apply a skill to a task, even if it is disabled for the model. |
| `/mcp`, `/mcp <url> [--token-env VAR]`, `/mcp add <name> <command> [args...]` | List servers, add a remote one, or save a local one. |
| `/web [on\|off]` | Show or toggle `websearch` and `webfetch`. |
| `/help` | Show shortcuts and commands. |
| `/exit` | Exit. |

## Terminal interface

Type `/` to filter the command list. `Tab` completes the highlighted command.

| Key | Action |
| --- | --- |
| `Enter` | Send the message |
| `Alt+Enter` or `Ctrl+J` | New line |
| `↑` / `↓` | Message history (single-line message) |
| `PgUp` / `PgDn`, mouse wheel | Scroll the transcript |
| `Ctrl+Home` / `Ctrl+End` | Go to the start / return to the end |
| `Ctrl+F` | Search the transcript (`↑`/`↓` move between matches) |
| `Esc` | Cancel the current turn |
| `Ctrl+O` | Expand or collapse tool output |
| `Ctrl+T` | Show or hide the model's reasoning |
| `Ctrl+L` | Clear the screen (not the model's context) |
| `Ctrl+C` | Exit |

When the model wants to run a command, a dialog asks for approval: `y` accepts, `n` or `Esc` rejects. A rejection is reported back to the model.

Dragging the mouse over the transcript copies the text to the clipboard. In fullscreen mode Light captures the mouse, so the terminal's own selection does not work; use `LIGHT_TUI=inline` for that.

With `LIGHT_TUI=inline`, Light draws at the bottom of the terminal and writes finished messages to the scrollback. You get the terminal's scroll and search, but not Light's own scroll, search, or mouse support.

## Environment variables

| Variable | Default | Description |
| --- | --- | --- |
| `LIGHT_PROVIDERS_CONFIG` | `~/.config/light/providers.json` | Providers file. |
| `LIGHT_CTX_LIMIT` | `200000` | Context window size in tokens, for the budget percentage. |
| `LIGHT_MCP_CONFIG` | `~/.config/light/mcp.json` | MCP servers file. |
| `LIGHT_SKILLS_DIRS` | `~/.agents/skills` | Global skill directories, separated like `PATH`. |
| `LIGHT_WEB_CONFIG` | `~/.config/light/web.json` | Web tools file. |
| `LIGHT_TUI` | `fullscreen` | `fullscreen` or `inline`. |

On Windows, configuration and conversations live in `%APPDATA%\light`.

## How it works

Each message goes to the model with the `bash` tool, plus the web tools when enabled. Commands need your approval, except `ctx` commands, which are approved automatically. Results go back to the model, which continues until it answers without calling a tool or reaches 30 steps.

## Skills

A skill is a directory containing a `SKILL.md` with `name` and `description` in its frontmatter. Light reads them from:

- **Local:** `./.agents/skills`, relative to where you start Light. Project skills.
- **Global:** `~/.agents/skills`, or the directories in `LIGHT_SKILLS_DIRS`.

A local skill wins over a global one with the same name. When enabled, the prompt lists the skills, and the model reads a `SKILL.md` with `bash` when it fits the task. Skills with `disable-model-invocation: true` are used only through `/skill`.

## MCP servers

Light connects to [MCP](https://modelcontextprotocol.io) servers. Define them in `~/.config/light/mcp.json`:

```json
{
  "mcpServers": {
    "fs": {
      "command": "npx",
      "args": ["-y", "@modelcontextprotocol/server-filesystem", "/allowed/path"],
      "env": {}
    }
  }
}
```

Remote servers use a `url` instead of `command`, with `token_env` if they need a token. `/mcp <url>` writes that entry for you, and only the variable name is saved, never the token.

Each tool is exposed as `mcp__<server>__<tool>`. Only text results reach the model. A server that fails to start shows a warning, and the rest keep working.

## Web tools

- **`websearch`** searches with the Brave Search API and returns up to 8 results. It reads the key from `BRAVE_SEARCH_API_KEY`, or from the variable named in `~/.config/light/web.json`:

  ```json
  { "search": { "api_key_env": "BRAVE_SEARCH_API_KEY" } }
  ```

- **`webfetch`** fetches an `http` or `https` URL as plain text. It needs no key, and it rejects local and metadata addresses.

Both time out after 20 seconds and ask for confirmation like `bash`.

## Budget

Each response ends with a line like:

```
[elapsed 42s · spend $0.0031 · context 3200/200000 tokens (1.6%)]
```

The cost comes from OpenRouter's `usage.cost` (it is 0 with Ollama). Context usage is an estimate of about 4 characters per token. The budget is informational; it never stops the agent.

## Context management

The history is split into groups, each with an `id`. The model can run:

- `ctx list`: show the groups with their size and a snippet.
- `ctx drop <id> ...`: remove groups.
- `ctx summarize <id> ... -- <summary>`: replace groups with a summary.
- `ctx budget`: show the current budget.

Changes apply before the next model call.

## Sessions and conversations

- **Sessions** are temporary working directories, removed on exit and on `/new`.
- **Conversations** are saved in `~/.local/share/light/conversations/<id>.jsonl`. Each file is append-only, and `/resume` replays it so the model gets the same context back. A conversation is created with its first message. Changes are saved at the end of each turn; if Light closes mid-turn, that turn is lost.
- On Unix, the directory is `0700` and the files are `0600`, because they hold your messages and command output.

## Memory

Memories are facts the model should always keep in mind. They are stored one per line in `~/.config/light/memory.md` and added to the system prompt on every turn:

```
- My name is Pepe and I work on Light
- I prefer short replies
```

Light never saves memories on its own. `/memory suggest` asks the model to propose some from the current conversation, and `/memory accept` saves the ones you choose. Light rewrites the file when adding or deleting, so hand-written formatting is lost.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The `mcp.rs` tests need `python3` in the PATH (`python` on Windows).

The pre-commit hook runs fmt, clippy, and `cargo deny check`. It does not run the tests:

```sh
cargo install cargo-deny --locked
git config core.hooksPath .githooks
```

The coverage gate requires 90% lines:

```sh
cargo install cargo-llvm-cov --locked
rustup component add llvm-tools-preview
cargo llvm-cov --summary-only --fail-under-lines 90
```

CI runs fmt, clippy, and the tests on Ubuntu, macOS, and Windows, plus `cargo deny` and the coverage gate on Ubuntu. Releases are generated by cargo-dist from `dist-workspace.toml`: edit that file, then run `dist generate`. Pushing a tag that matches `Cargo.toml` (for example `v0.1.0`) publishes the binaries and installers.

## Limitations

- No sandbox: commands run with your permissions. Keep confirmation on.
- On Windows, commands run in Git Bash, so they use its shell syntax, not PowerShell or cmd.
- Conversations cannot be deleted from within Light; remove the files in `~/.local/share/light/conversations/` by hand.
- Token counts are estimates.
- `Esc` cannot interrupt an MCP or web call that is already running. The call finishes (web calls time out after 20 s), then the turn stops.

## License

MIT. See [LICENSE](LICENSE).
