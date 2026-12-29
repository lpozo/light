# AGENTS.md

Guide for coding agents working in this repository.

## What Light is

Light is a minimal personal assistant harness for the terminal, written in Rust.

- A lazy agent: at startup the model gets only the system prompt, the user's memory, and one tool, `bash`. Skills, MCP servers and web tools (`websearch`, `webfetch`) are off until enabled (`/skills on`, `/mcp on`, `/web on`, or the `--skills` and `--web` flags). Do not change this default without discussion; it keeps the context small.
- Short system prompt (~200 words).
- The model manages its own context through the `ctx` command.
- Visible budget on every turn: elapsed time, cost in USD, and context window usage.
- Works with any OpenAI-compatible API. Providers are declared in `providers.json`; none is assumed.

## Structure

```
src/
  main.rs      entry point: REPL (--plain) or TUI, or the `ctx` subcommand when invoked as `light ctx`
  dispatch.rs  routes each line (skill, command, or turn) and runs the action; returns a `ui::Reply`. Used by both the REPL and the TUI
  agent.rs     agent loop (generic over `ChatModel`): turns, tools, approvals, compaction, and budget
  client.rs    `ChatModel` trait and HTTP client for /chat/completions; provider registration and explicit persistence
  stream.rs    SSE stream parser for /chat/completions; separates reasoning (`Delta`) from the answer
  providers.rs provider configuration (providers.json) and last selected model (state.json)
  provider_form.rs fields and validation of the /provider form (no drawing)
  models.rs    per-provider model catalog, listing, and selection (/model)
  budget.rs    budget (time, cost, tokens) and its formatting
  markdown.rs  Markdown rendering (pulldown-cmark) to ratatui lines
  banner.rs    welcome header (mark and session details), for the TUI and --plain
  skills.rs    skill discovery (SKILL.md), prompt index, and /skill
  commands.rs  slash-command parsing, catalog, and help text
  tui/         ratatui interface (fullscreen or inline, per LIGHT_TUI): mod.rs holds the state and loop;
               actions.rs (submission and commands), keys.rs, composer.rs (composer and suggestions), form.rs (/provider),
               picker.rs (model picker), search.rs, selection.rs (mouse selection), clipboard.rs (clipboard copy),
               transcript.rs (scroll and flush), render.rs, text.rs (pure layout)
  ui.rs        `Ui` trait (the agent reports progress and asks for approval) and `Reply`, the response shown by the REPL and TUI
  error.rs     `Cancelled`: turn cancelled by the user
  journal.rs   `Op` and `Event`: context operations and their on-disk log
  context.rs   context groups and drop/summarize operations
  ctx.rs       `ctx` subcommand invoked by the model from bash
  mcp.rs       MCP client over stdio (line-delimited JSON-RPC) and server configuration
  session.rs   session directory, state.json (typed: `State`), ops.jsonl, and bin/ctx
  conversation.rs `Store`: saved conversations (JSONL in ~/.local/share/light/conversations), their transcript, and resumption
  memory.rs    `Memory`: user memories (memory.md in ~/.config/light), suggestions, and their prompt block
  paths.rs     paths under $HOME
  text.rs      shared text preview
  testing.rs   temporary directories for tests (only in `cargo test`)
  tools.rs     definition and execution of the bash tool
tests/
  ctx_cli.rs   integration tests for the ctx subcommand
  fixtures/    fake MCP server in Python for mcp.rs tests
```

The model uses `ctx` through the session's `bin/ctx`, a link to the binary (`ctx.exe` copy on Windows). The binary recognises it by the name it was started with. The two processes communicate through files inside the session directory.

Add modules when needed; do not create modules ahead of time.

## Commands

```sh
cargo build            # build
cargo run              # start the REPL
cargo run -- --yes     # start without confirmation for bash
cargo test             # unit tests
cargo clippy --all-targets -- -D warnings
cargo fmt
cargo deny check         # advisories, licenses, bans, sources (deny.toml)
cargo llvm-cov --summary-only --fail-under-lines 90   # line coverage gate (needs cargo-llvm-cov)
```

Environment variables:

- Providers: `~/.config/light/providers.json` (or `LIGHT_PROVIDERS_CONFIG`), written from the `/provider` form. The key is read from the variable named in `api_key_env` and is never stored by Light; no provider is assumed.
- Last selected provider and model: `~/.config/light/state.json`, used on startup.
- `LIGHT_CTX_LIMIT`: context window size in tokens (default 200000).
- `LIGHT_TUI`: TUI mode, `fullscreen` (default, alternate screen) or `inline` (the conversation stays in the terminal scrollback; no own scroll, search, or mouse capture).
- `LIGHT_MCP_CONFIG`: path to the MCP servers JSON (default `~/.config/light/mcp.json`).
- `LIGHT_SKILLS_DIRS`: global skill directories separated like `PATH` (default `~/.agents/skills`).

The `mcp.rs` tests need `python3` in the PATH (they use `tests/fixtures/fake_mcp.py`).

## Conventions

- Rust edition 2024. All project content is in English: code, names, UI, CLI, messages, documentation, and comments. Interactions with the user (chat) may be in Spanish or English.
- Errors: `Result<T, Box<dyn std::error::Error>>`. Do not introduce `anyhow` or `thiserror` without a reason.
- Minimal dependencies. Any new crate must be justified in the commit message.
- Do not add comments unless they explain something non-obvious in the code.
- Before every commit: `cargo fmt`, `cargo clippy --all-targets -- -D warnings`, and `cargo test` must pass. The pre-commit hook (`.githooks/pre-commit`, enabled with `git config core.hooksPath .githooks`) runs fmt, clippy, and `cargo deny check`; it does not run the tests, and it must never be bypassed with `--no-verify` without confirmation.
- Before writing code that uses an external crate, check its current documentation (Context7).

## Git

- `main` only receives merges of complete work, with tests, clippy, and fmt passing.
- Each change lives in a branch with a type prefix (`feat/`, `fix/`, `docs/`, `refactor/`), with one or more atomic commits.
- Integrate into `main` with `git merge --no-ff`, so each change is visible in the history. Delete the branch afterwards.
- Commit messages in conventional commits format (`feat:`, `fix:`, `test:`, `docs:`, `refactor:`), in English.
- Never rewrite published history or force push without confirmation.

## Security

- Never log or commit API keys.
- The `bash` tool runs real commands on the user's machine. Keep confirmation on by default; only `ctx` is approved automatically.
