# Light

A minimal personal assistant harness for the terminal, written in Rust.

- **A lazy agent.** At startup it loads only the system prompt, your memory, and one tool: `bash`. Skills and MCP servers stay off until you turn them on.
- The model manages its own context with the `ctx` command: list, drop, and summarize message groups.
- Visible budget on every turn: elapsed time, cost in USD, and context window usage.
- Any OpenAI-compatible API: OpenRouter, or Ollama locally.

## Lazy by default

Light starts small. What the model sees on the first turn is fixed and short:

| Part | At startup | Turned on with |
| --- | --- | --- |
| System prompt | Loaded | Always on |
| Memory (`memory.md`) | Read at the start of every turn and added to the prompt | Always on (edit the file or use `/memory`) |
| `bash` tool | Available | Always on |
| Skills | **Off**: their list is not in the prompt | `/skills on`, or `--skills` at startup |
| MCP servers | **Off**: configured, not launched, no tools offered | `/mcp on`, or `/mcp <url>` |
| Web tools | **Off**: `websearch` and `webfetch` are not offered | `/web on`, or `--web` at startup |

Optional features cost nothing until you ask for them. A skill that is off adds no tokens to the prompt. An MCP server that has never been turned on is not launched, and none of its tools are sent to the model. `/skills off` and `/mcp off` remove skills and tools from the model's view without restarting Light; an MCP process that was already started stays alive until Light exits.

## Install

On macOS and Linux:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/lpozo/light/releases/latest/download/light-installer.sh | sh
```

On Windows, in PowerShell:

```powershell
powershell -ExecutionPolicy Bypass -c "irm https://github.com/lpozo/light/releases/latest/download/light-installer.ps1 | iex"
```

Prebuilt binaries are published for macOS (Apple Silicon and Intel), Linux (x86_64 and arm64), and Windows (x86_64). Until the first release is published, build from source with `cargo run`.

On Windows, the `bash` tool needs [Git for Windows](https://gitforwindows.org) (Git Bash). Light looks for it in the default install folders, not for the `bash.exe` that starts WSL, and reports a message if it is missing.

## Usage

With the installed binary, run `light` instead of `cargo run`; the options are the same.

```sh
cargo run                       # start the terminal interface (TUI)
cargo run -- --yes              # same, without asking for confirmation for bash or MCP (also -y)
cargo run -- --plain            # simple REPL, no fullscreen
cargo run -- --skills           # start with all skills enabled for the model
cargo run -- --skills=local     # start with only local skills enabled (also: global)
cargo run -- --web              # start with websearch and webfetch enabled
```

### Providers

Light assumes no provider. You add them from the TUI with `/provider`; if none exists, the form opens automatically on startup. Each one is saved in `~/.config/light/providers.json`:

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

The form has four fields:

- `Name`: identifier without spaces. If it already exists, it is replaced.
- `Base URL`: OpenAI-compatible URL.
- `Model`: model used when selecting this provider.
- `Key variable` (optional): name of the environment variable holding the key, for example `OPENROUTER_API_KEY`.

The key is never written by Light. The form only asks for the variable name and warns if it is not defined. Export it in your shell (`export OPENROUTER_API_KEY=...`) and restart `light`. A provider whose variable is missing appears in `/model` with the reason.

On startup it uses the last provider and model you selected, saved in `~/.config/light/state.json`. If none is set, it uses the first provider in the file, in alphabetical order. With `--plain` there is no form: `/provider` shows where the file is.

### Environment variables

| Variable | Default | Description |
| --- | --- | --- |
| `LIGHT_PROVIDERS_CONFIG` | `~/.config/light/providers.json` | Path to the providers file. |
| `LIGHT_CTX_LIMIT` | `200000` | Context window size in tokens, for the budget percentage. |
| `LIGHT_MCP_CONFIG` | `~/.config/light/mcp.json` | Path to the MCP servers config file. |
| `LIGHT_SKILLS_DIRS` | `~/.agents/skills` | Global skill directories, separated like `PATH` (`:` on Unix, `;` on Windows). Local ones (`./.agents/skills`) are unchanged. |
| `LIGHT_TUI` | `fullscreen` | TUI mode: `fullscreen` (alternate screen, with its own scroll) or `inline` (drawn at the bottom, conversation stays in the terminal scrollback). |
| `LIGHT_WEB_CONFIG` | `~/.config/light/web.json` | Path to the web tools config file. |

On Windows, configuration and conversations live in `%APPDATA%\light` instead of `~/.config/light` and `~/.local/share/light`.

### Interface

The TUI has the transcript (top), the message composer, and a status bar (model, elapsed time, cost, context usage, MCP servers, and a working indicator). Below the bar, a line appears only when there is something to show: your scroll position or the active search. Shortcuts are listed with `/help`.

On startup, the transcript begins with a header: the Light mark, version, model, working directory, and help. Ctrl+L and `/clear` clear it along with the rest of the screen.

With `LIGHT_TUI=inline` the TUI does not take over the screen: it is drawn at the bottom, finished messages are written to the terminal scrollback (with its native scroll and search), and there is no own scroll, search, or mouse capture. Ctrl+L, `/clear`, and `/new` clear only what is visible.

Shortcuts (in `fullscreen` mode; in `inline` only Enter, Alt+Enter, ↑↓, Esc, Ctrl+O, Ctrl+T, Ctrl+L, and Ctrl+C work):

| Key | Action |
| --- | --- |
| `Enter` | Send the message |
| `Alt+Enter` or `Ctrl+J` | New line in the message |
| `↑` / `↓` | Message history (when the message has a single line) |
| `PgUp` / `PgDn` | Scroll the transcript by half a screen |
| `Ctrl+Home` / `Ctrl+End` | Go to the start / return to the end (returning to the end resumes following output) |
| Mouse wheel | Scroll the transcript |
| `Ctrl+F` | Search the transcript: type, `Enter` or `↑` goes to the previous match, `↓` to the next, `Esc` closes |
| `Esc` | Cancel the current turn (does nothing if no turn is running) |
| `Ctrl+O` | Expand or collapse tool output |
| `Ctrl+T` | Show or hide the model's reasoning |
| `Ctrl+L` | Clear the screen (does not clear the model's context) |
| `Ctrl+C` | Exit |

Responses are shown as they arrive from the model, with a `▌` cursor at the end, and rendered as Markdown: headings, bold, italics, lists, quotes, tables, links, and code blocks.

When the assistant wants to run a command, an approval dialog appears: `y` to accept, `n` or `Esc` to reject. The rejection is reported back to the model, which can propose something else.

Tool output is shown collapsed (five lines) until you press `Ctrl+O`.

If the model sends its reasoning (in the `reasoning` / `reasoning_content` stream field, or inside `<think>` tags in the content), it appears as a collapsed line "reasoning · N lines"; `Ctrl+T` expands it. Reasoning is not saved in the conversation and does not appear in `--plain`. With `LIGHT_TUI=inline` it is written to the scrollback when finished, so `Ctrl+T` only affects what has not been written yet.

You can copy text from the transcript by dragging the mouse over it: releasing the button copies it to the clipboard (`pbcopy` on macOS, `wl-copy` or `xclip` on Linux, PowerShell's `Set-Clipboard` on Windows). Lines wrapped by the terminal width are joined when copied, so a command comes out intact. Because Light captures the mouse in fullscreen, native terminal selection does not work there; it does work with `LIGHT_TUI=inline`.

Commands:

Typing `/` opens the command list and filters it as you type. `Tab` completes the highlighted command, `↑`/`↓` change the highlight, `Enter` completes if the text is not yet the full command (and runs it if it is), and `Esc` closes the list.

- `/model`: in the TUI opens a picker with the models of the providers in `providers.json`. Move with `↑`/`↓`, `PgUp`/`PgDn`, or `Home`/`End`, type to filter, select with `Enter`, and close with `Esc`. The active one has a `*`. Embedding models are not listed. In `--plain` it just prints the list.
- `/model <text>`: if the text is a model id, switches to that model; otherwise lists the models containing it (for example `/model haiku`).
- `/model <provider> <model>`: switches provider and model at the same time.
- The last selection is saved in `~/.config/light/state.json` and used on startup.
- `/new`: starts a new conversation: new session, empty transcript and context, and budget reset to zero. The previous session directory is deleted.
- `/resume [number|id]`: with no argument, lists saved conversations (most recent first). With a number or id, resumes that conversation: the transcript returns to the screen and the model gets the same context it had. See [Conversations](#conversations).
- `/memory [list|add <text>|del <number>]`: lists, adds, or deletes memories about you. They are sent to the model on every turn. See [Memory](#memory).
- `/compact`: the model summarizes the conversation and the summary replaces the history to free context. The summary keeps the facts you gave and decisions made.
- `/clear`: clears the screen and the model's context, without changing sessions or resetting the budget.
- `/skills`: lists skills; `*` marks those the model can use.
- `/skills on [global|local|all|name...]`: enables skills for the model during the session. With no argument enables all; with names enables only those; with a scope enables that group.
- `/skills off [global|local|all|name...]`: disables skills. With no argument disables all.
- `/skill <name> [task]`: applies a specific skill to the given task, whether or not it is enabled for the model.
- `/mcp`: lists MCP servers and their status: `active` (the model sees its tools) or `inactive` (configured but not offered to the model; not launched until `/mcp on`).
- `/mcp on [name...]`: launches and enables servers for the model during the session. With no names enables all.
- `/mcp off [name...]`: stops offering their tools to the model. With no names disables all. The process stays alive until Light exits.
- `/mcp <url> [--token-env VAR]`: adds a remote MCP server (Streamable HTTP) and connects to it. The name comes from the host. If the server requires authentication, pass the environment variable holding the token; the token itself is not saved, only the variable name.
- `/mcp add <name> <command> [args...]`: saves a server in `mcp.json` as inactive (does not support quotes or environment variables). Enable it afterwards with `/mcp on <name>`.
- `/web`: shows whether the web tools are active.
- `/web on` / `/web off`: enables or disables `websearch` and `webfetch` for the model during the session.
- `/provider`: opens the form to add or replace a provider.
- `/help`: shows the shortcuts and commands.
- `/exit` (or `/quit`): exits the program.

With `--plain` a line-based REPL is used, with the same confirmations and commands. It is useful for pipes or terminals without fullscreen support.

## How it works

1. Each user message is sent to the model along with the `bash` tool, plus `websearch` and `webfetch` when web tools are enabled.
2. If the model asks to run a command, Light shows it and asks for confirmation (dialog in the TUI, `[y/N]` with `--plain`). `ctx ...` commands are approved automatically.
3. The result (stdout, stderr, and exit code) goes back to the model, which continues until it answers without a tool or reaches 30 steps.

### MCP servers

Light can connect to [MCP](https://modelcontextprotocol.io) servers over stdio. Create `~/.config/light/mcp.json` with the same format other clients use:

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

On startup no server is launched: all start inactive, just as skills start disabled. With `/mcp on <name>` Light launches that server, negotiates the protocol (revision `2025-11-25`), and lists its tools; with `/mcp off <name>` they stop being offered to the model. Each tool is exposed as `mcp__<server>__<tool>`. Remote servers use the Streamable HTTP transport: they are configured with `"url"` (and `"token_env"` if they need a token) instead of `command`, and `/mcp <url>` writes the entry for you. Calls follow the same confirmation as `bash` (`[y/N]`, or none with `--yes`).

- If a server fails to start or does not respond, a warning is shown and the rest keeps working.
- Only text results are used. Images and resources are not passed to the model.
- Servers are closed on exit.

### Skills

A skill is a directory with a `SKILL.md` that has `name` and `description` frontmatter. Light reads them from two places:

- **Local:** `./.agents/skills` in the directory from which you launch `light`. These are project skills.
- **Global:** `~/.agents/skills`, or the directories in `LIGHT_SKILLS_DIRS`.

If a local skill and a global skill have the same name, the local one wins.

- By default skills are **disabled**: the prompt does not include their list, so the model does not spend context on them.
- Enable them with `/skills on <name>`, `/skills on` (all), `/skills on local`, or `/skills on global`, or with `--skills`, `--skills=local`, or `--skills=global` at startup. The system prompt then includes the list for the chosen scope (name, trimmed description, and path), and when a task fits, the model reads the `SKILL.md` with `bash` (`cat` or `sed -n`) and follows it. `/skills off` disables them again.
- `/skills` shows how many skills are active and marks with `*` those the model can use. Each group (`Local`, `Global`) is listed separately.
- Skills with `disable-model-invocation: true` are never offered to the model; they are only used with `/skill`.
- `/skill <name> [task]` loads a specific skill into the message without enabling the list for the rest of the session.

There is no new tool: skills use the same `bash`, so command confirmation still applies.

### Web tools

Web tools are **off by default**, like skills and MCP servers. Enable them with `/web on` or `--web` at startup; `/web off` removes them from the model's view without restarting Light. When active, they add two tools next to `bash`:

- `websearch`: searches the web with the Brave Search API and returns titles, URLs and snippets (up to 8 results).
- `webfetch`: fetches an `http` or `https` URL and returns the page as plain text. HTML is converted to readable text; long pages, non-HTML responses and response bytes are capped, and local or metadata addresses are rejected.

`websearch` reads the subscription token from the environment variable named in `~/.config/light/web.json` (or `LIGHT_WEB_CONFIG`), following the same rule as `providers.json`: the key itself is never stored.

```json
{
  "search": { "api_key_env": "BRAVE_SEARCH_API_KEY" }
}
```

`BRAVE_SEARCH_API_KEY` is the default when no file exists. Export the key in your shell (`export BRAVE_SEARCH_API_KEY=...`) and turn the tools on with `/web on` or `--web`; the command reports if the variable is missing. `webfetch` works without a key.

Both tools take 20 seconds, follow the same confirmation as `bash` (`[y/N]`, skipped with `--yes`), and return `Error: ...` to the model on failure. Because each call sends a query or URL to an external service, keep confirmation on unless you trust the task.

### Context management

The history is organized into groups: each user message and each assistant reply with its tool results form a group with an `id`. The model can use `ctx` from bash:

- `ctx list`: shows the groups with their id, approximate size, and a snippet.
- `ctx drop <id> ...`: removes groups.
- `ctx summarize <id> ... -- <summary>`: replaces groups with a summary written by the model.
- `ctx budget`: shows the current budget.

Operations are queued and applied before the next call to the model.

### Budget

At the end of each response, Light shows a line like:

```
[elapsed 42s · spend $0.0031 · context 3200/200000 tokens (1.6%)]
```

The cost comes from the `usage.cost` field returned by OpenRouter; with Ollama the cost is 0. Context usage is an estimate (≈ 4 characters per token). The budget is informational only: it does not stop the agent.

### Sessions

Each run creates a directory in the system temp directory (`light-<pid>-<time>-<counter>`), with `state.json`, `ops.jsonl`, and `bin/ctx`. `bin/ctx` is a link to Light itself (a copy, `ctx.exe`, on Windows), so the model runs `ctx` without any script. The path is shown at the start of `--plain` and, in the TUI, when using `/new`. The directory is deleted on exit and when starting a new conversation with `/new`. The session is only the working state of a run; what persists between runs is conversations.

### Conversations

Each conversation is saved in `~/.local/share/light/conversations/<id>.jsonl`, one event per line and append-only: user messages, assistant replies, tool outputs, `ctx` changes (drop and summarize), compaction, `/clear`, and the budget (spend and elapsed time) at the end of each turn. Since everything is saved, a `ctx drop` deletes nothing from the file: it only changes what the model sees.

- On Unix the directory has permissions `0700` and files `0600`, because they contain what you typed and command outputs (which may include sensitive data). On Windows they get the default permissions of `%APPDATA%`.
- A conversation is created with its first message; no file is created for an empty session.
- `/resume` rebuilds the context by replaying the file, so the model remembers the conversation, even after Light is closed. Accumulated elapsed time and spend are restored.
- Changes are written at the end of each turn, on compaction, and on `/clear`. If Light is closed mid-turn, that turn is lost.
- With `--plain`, `/resume` prints the transcript instead of drawing it.

### Memory

Memories are facts you want the model to keep in mind at all times: who you are, what you work on, how you prefer replies. They are saved in `~/.config/light/memory.md`, one memory per line:

```
- My name is Pepe and I work on Light
- I prefer short replies
```

- `/memory` (or `/memory list`) numbers them.
- `/memory add <text>` adds one. It must fit on a single line.
- `/memory suggest` asks the model to propose memories based on the current conversation. It shows a numbered list and saves nothing.
- `/memory accept <numbers>` saves the suggestions you choose (`/memory accept 1 3`). Afterwards the list is discarded, so you must ask for `suggest` again for another batch. Each `suggest` is a model call and adds to the budget.
- `/memory del <number>` deletes the one with that number. Light rewrites the file when adding or deleting, so any formatting you wrote by hand is lost.
- Memories go into the system prompt of every turn. If you edit the file by hand, the change applies on the next turn.

Memories are not extracted automatically: the model only proposes, and only what you accept is saved. Suggestions are requested from the current conversation, so if you want memories from a saved conversation, resume it first with `/resume`.

## Development

```sh
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt
```

The `mcp.rs` tests need `python3` in the PATH (`python` on Windows).

The pre-commit hook in `.githooks/pre-commit` runs `cargo fmt --check`, `cargo clippy` (with `unsafe_code` forbidden), and `cargo deny check` (advisories, licenses, bans, sources). It needs `cargo-deny`, and it runs only once per clone:

```sh
cargo install cargo-deny --locked
git config core.hooksPath .githooks
```

The hook does not run the tests; run `cargo test` before committing.

Line coverage (about 90% at the moment) needs `cargo-llvm-cov` and the `llvm-tools-preview` component. The check fails below 90%:

```sh
cargo install cargo-llvm-cov --locked
rustup component add llvm-tools-preview
cargo llvm-cov --summary-only --fail-under-lines 90
```

The integration tests in `tests/` run the binary in `--plain` mode against a local stand-in for the API. They use a temporary `HOME` and `APPDATA`, so they never read or write your configuration.

Continuous integration (`.github/workflows/ci.yml`) runs `cargo fmt --check`, clippy, and the tests on Ubuntu, macOS, and Windows. It also runs `cargo deny` and the coverage gate on Ubuntu.

Releases are built by cargo-dist from `dist-workspace.toml`, and `.github/workflows/release.yml` is generated from it; do not edit that file by hand, run `dist generate` instead. Pushing a tag that matches the version in `Cargo.toml`, such as `v0.1.0`, builds the binaries and publishes them with the installers. `dist plan` shows what a release would contain without building it.

## Limitations

- No sandbox: commands run with the user's permissions. Keep confirmation on.
- On Windows, commands run through Git Bash, so they use its shell syntax and Unix tools, not PowerShell or cmd.
- Saved conversations cannot be deleted from within Light: remove the files in `~/.local/share/light/conversations/` by hand.
- Token counting is an approximation.
- Cancelling (`Esc`) cuts the stream, kills the running `bash` command, and prevents further steps. It cannot interrupt an MCP or web tool call already sent: that call finishes (web calls time out after 20s) and then the turn stops. The message and completed steps are kept, and the model is told the turn was cancelled.
- While the model is thinking before its first token, cancellation takes effect as soon as the next chunk arrives.

## License

MIT. See [LICENSE](LICENSE).
