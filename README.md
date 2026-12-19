# RegicideOS Code

A Rust code-mode agent harness for RegicideOS. The model writes short programs and receives only each program's returned value. This repository is separate from the public website and OS image sources.

## Phase 1 status

The minimal loop, portable `run_code` function tool, OpenAI-compatible streaming client, scripted model, scripted runtime, and end-to-end demo are implemented. Monty, host primitives, accounts, paid cloud execution, and website integration begin in their specified later phases.

## Architecture

- `crates/core`: append-only messages, agent loop, tool schema, model trait, mock model, and OpenAI-compatible HTTP/SSE client.
- `crates/runtime`: object-safe `CodeRuntime` and `HostFns` traits, `RunOutput`, and deterministic mock runtime.
- `crates/tools`: host-function boundary. `NoopHost` rejects calls until Phase 2 registers primitives.
- `crates/cli`: single `regicideos` binary with the Phase 1 demo.

The system prompt and tool definition are constants. Assistant messages preserve tool calls, and every returned program value is appended as a correlated tool message. The loop stops on a response without tool calls or after the configured number of model requests.

## Toolchain

The repository pins Rust 1.100.1, requires Rust 1.99 or newer, and uses edition 2024.

```bash
cargo build
cargo clippy -- -D warnings
cargo test
```

## Run the demo

```bash
cargo run -p regicideos -- demo
```

Expected output:

```text
Fixed the parser and verified the tests.
```

The demo drives the real agent loop with two scripted `run_code` calls followed by a final assistant response.

## OpenAI-compatible client

`regicideos_core::openai::OpenAIClient::from_env()` reads:

- `OPENAI_BASE_URL`, default `https://api.openai.com/v1`
- `OPENAI_API_KEY`, required
- `OPENAI_MODEL`, required

The client sends `POST /chat/completions` with `stream: true`, bearer authentication, and exactly one strict function tool. Its schema has one string field named `code`. Text deltas are streamed immediately. Tool-call argument deltas are assembled before the complete call enters the agent loop.

The HTTP tests use a local server. No external provider request is made by the test suite or demo.

## Monty feature audit

Monty is not included in Phase 1. Its current API, supported Python syntax, async host calls, concurrency mechanism, timeout interruption, and memory controls must be verified from crate documentation and source before the Phase 2 backend is implemented. No unsupported-feature list is claimed yet.

## Phase 1 acceptance

| Requirement | Test | Result |
|---|---|---|
| Exactly one model-facing `run_code` tool with a string code field | `run_code_is_the_only_model_facing_tool` | Pass |
| Three-turn session matches the golden append-only transcript | `three_turn_session_matches_golden_transcript` | Pass |
| Max-turn limit stops a session that still requests code execution | `model_request_limit_stops_the_loop` | Pass |
| Fragmented SSE and streamed tool arguments decode correctly | `sse_decoder_handles_every_split_and_assembles_tool_calls` | Pass |
| OpenAI-compatible HTTP request and streaming response work | `client_posts_one_tool_and_streams_response` | Pass |
| Single binary runs the three-turn loop end to end | `demo_runs_three_turn_session_end_to_end` | Pass |

## Open Phase 1 risks

- Freeform custom tools are documented by OpenAI, but their Chat Completions streaming delta shape was not verified. Phase 1 uses the documented function-tool string field instead.
- The client is tested against a local OpenAI-compatible server, not a live external provider.
- The scripted runtime validates loop behavior only. Sandbox and Python execution claims begin with the Monty backend in Phase 2.
