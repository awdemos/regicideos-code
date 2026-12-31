# RegicideOS Code

[![Sponsor on GitHub](https://img.shields.io/badge/Sponsor-GitHub%20Sponsors-ea4aaa?logo=githubsponsors&logoColor=white)](https://github.com/sponsors/awdemos)

A Rust agent harness for RegicideOS that runs in "code mode": instead of calling one tool per action, the model writes a short Python program and gets back only that program's return value. The programs execute in a sandboxed runtime, and the harness handles the model loop, tool plumbing, billing hooks, and a small benchmark.

RegicideOS is the operating system project this harness targets. This repository is separate from the public website and from the OS image sources.

## What it does

- Runs an agent loop where the model-facing surface is a single `run_code` tool with one string field named `code`.
- Executes programs in Monty, an embedded Python runtime, through a worker pool, or forwards them to an authenticated cloud runtime.
- Provides workspace-scoped file, grep, event, and process tools.
- Tracks provider token and cache usage, and reports cost in a benchmark harness.

## Repository layout

- `crates/core`: append-only message log, agent loop, tool schemas, model traits, a mock model, an OpenAI-compatible HTTP client using server-sent events (SSE, the streaming HTTP response format), hierarchical skills, asynchronous context compaction, event routing, and a separate-tool baseline for comparison.
- `crates/runtime`: object-safe `CodeRuntime` and `HostFns` traits, the Monty worker pool, a deterministic mock runtime, and the cloud client.
- `crates/tools`: workspace-jailed primitives, persistent event handlers, process polling, and deferred tool descriptions.
- `crates/cli`: the single `regicideos` binary, with local and cloud execution, device login, statistics, benchmarks, and the optional cloud backend.

The system prompt and tool definition are constants. Assistant messages keep their tool calls, and every returned program value is appended as a correlated tool message. The loop stops on a response with no tool calls, or after the configured number of model requests.

## Toolchain

The toolchain is pinned in `rust-toolchain.toml`. The workspace requires Rust 1.99 or newer and uses edition 2024.

```bash
cargo build
cargo clippy -- -D warnings
cargo test
```

## Run the demo

```bash
cargo run -p regicideos -- demo
```

The demo drives the real agent loop with two scripted `run_code` calls and a final assistant response, using the mock model and mock runtime. No Python is executed.

## OpenAI-compatible client

`regicideos_core::openai::OpenAIClient::from_env()` reads:

- `OPENAI_BASE_URL`, default `https://api.openai.com/v1`
- `OPENAI_API_KEY`, required
- `OPENAI_MODEL`, required

The client sends `POST /chat/completions` with `stream: true`, bearer authentication, and exactly one strict function tool whose schema has one string field named `code`. Text deltas are streamed as they arrive. Tool-call argument deltas are assembled before the complete call enters the agent loop.

The HTTP tests use a local server, so the test suite and the demo make no external provider requests.

## Run a configured provider

Set `OPENAI_API_KEY` and `OPENAI_MODEL`, and optionally `OPENAI_BASE_URL`, then run:

```bash
cargo run -p regicideos -- run "Inspect this workspace and summarize the build state"
```

This uses the local Monty subprocess runtime and the workspace host. Provider charges are separate from running the harness locally.

## Sandbox support and limits

The runtime pins Monty 1.7.0 and `salsa` 0.28.5. Supported syntax includes `async def`, `await`, `asyncio.run`, `asyncio.gather`, `asyncio.create_task`, `asyncio.wait`, `asyncio.sleep`, `match`, simple classes, comprehensions, and the documented standard-library subset.

Unsupported or restricted features include generator functions, `del`, exception groups, PEP 695 aliases, metaclasses, method decorators, `async with`, `async for`, async comprehensions, third-party packages, `asyncio.wait_for`, `TaskGroup`, and an exposed event loop. Coroutines are single-shot, gather starts only when awaited, and concurrency is cooperative and host-driven. See the [limitations index](https://github.com/pydantic/monty/blob/v1.7.0/docs/limitations/index.md) and the [asyncio limitations](https://github.com/pydantic/monty/blob/v1.7.0/docs/limitations/asyncio.md) at the pinned tag.

The sandbox tests in `crates/cli/tests/monty_phase2.rs` cover parallel calls, path escapes, whole-run timeouts, memory and host-call limits, output truncation on return, file operations, and process polling.

## Skills and compaction

Skill directories hold Markdown files with `name` and `description` frontmatter. The initial context carries only top-level names and descriptions. `describe("group/child")` loads a nested document, and `describe("group")` lists immediate children.

Compaction snapshots at 70% of the configured hard token threshold. A background task summarizes the copied context with appended instructions. Messages appended after the snapshot survive the swap, and only the hard threshold blocks the main loop. Each user run compacts at most once.

## Event handlers and the decider

`on(event_pattern, code)` persists handlers in `.regicideos/handlers.json`. Handlers run through Monty without the main model and can read the current event with `event_context()`. `decide(question, context)` uses a separately configured cheaper client, and only the exact string `escalate` brings in the main model.

## Statistics and long commands

Provider usage chunks update running token and cached-token totals through `tracing`. Each workspace persists totals in `.regicideos/stats.json`.

```bash
cargo run -p regicideos -- stats
```

`exec_wait` polls in 240-second slices. A false result returns control to the model without killing the process, so long commands can be watched across several polls.

## Cloud runtime

The cloud path needs parts that are not in this repository: an account on the RegicideOS website, a deployed Rust backend, and a deployed Worker (Cloudflare's serverless function platform) with a Durable Object (Cloudflare's stateful actor) for account state. The website checks entitlement and proxies execution to the backend.

Authorize a device, then run against the paid cloud runtime:

```bash
regicideos login
regicideos run --cloud "Analyze the build logs"
```

Tokens are stored with mode 0600 under `~/.config/regicideos/token.json`, or under `REGICIDEOS_CONFIG_HOME` when that is set. These commands use the installed `regicideos` binary, not `cargo run`.

Serve the backend with:

```bash
CODE_TRUSTED_SECRET=<shared-secret> regicideos cloud --listen 127.0.0.1:8080
```

The backend enforces account, plan, run ID, request-size, concurrency, and whole-run limits. Paid plans activate only after verified Stripe events.

## Packaging

`packaging/README.md` describes the install path, `packaging/install.sh` performs it, `packaging/config/cloud.env.example` is the environment template for the backend, and `packaging/systemd/regicideos-cloud.service` is the unit file for running the backend as a service.

## Benchmark harness

Run the five sample tasks in code mode, or against a separate-tool baseline where each action is its own tool call:

```bash
cargo run -p regicideos -- bench bench/tasks.yaml --mock
cargo run -p regicideos -- bench bench/tasks.yaml --mock --baseline
```

The report includes pass rate, cost per task, model round trips, input tokens, and cache hit rate. Set `REGICIDEOS_INPUT_COST_PER_MILLION` and `REGICIDEOS_OUTPUT_COST_PER_MILLION` for nonzero cost figures. `--mock` keeps the run deterministic and local; drop it for real provider runs.

## Testing

`cargo test` runs the unit and integration tests. The tables below record the last run of the phase acceptance checks; regenerate them with `cargo test` and the benchmark commands above. The phase plans they came from are in `docs/superpowers/plans`, and an adversarial review of the first phase is in `docs/reviews/phase-1-adversarial.md`.

Phase 1, minimal loop:

| Requirement | Test |
|---|---|
| Exactly one model-facing `run_code` tool with a string code field | `run_code_is_the_only_model_facing_tool` |
| Three-turn session matches the golden append-only transcript | `three_turn_session_matches_golden_transcript` |
| Max-turn limit stops a session that still requests code execution | `model_request_limit_stops_the_loop` |
| Fragmented SSE and streamed tool arguments decode correctly | `sse_decoder_handles_every_split_and_assembles_tool_calls` |
| OpenAI-compatible HTTP request and streaming response work | `client_posts_one_tool_and_streams_response` |
| Single binary runs the three-turn loop end to end | `demo_runs_three_turn_session_end_to_end` |

Phase 2, sandbox:

| Requirement | Test |
|---|---|
| Three parallel host calls join into a small summary | `three_parallel_calls_return_only_a_small_summary` |
| Workspace path escapes are rejected | `path_escape_is_rejected` |
| Infinite loops stop at the whole-run deadline | `infinite_loop_is_killed_by_timeout` |
| Large values stay full internally and truncate on return | `large_output_is_full_for_program_and_truncated_on_return` |
| File operations and process polling | `file_edit_grep_and_process_poll_work` |
| Memory and host-call limits | `memory_and_host_call_limits_are_enforced` |

Phases 3 and 4, caching and long commands:

| Requirement | Test |
|---|---|
| Stable request bytes through the last prior message | `request_prefix_is_stable_when_messages_are_appended` |
| Cached-token usage decoding | `usage_chunks_update_cache_statistics` |
| Twenty-minute command polls at four-minute intervals | `twenty_minute_command_polls_at_four_minute_intervals` |

Phases 5 and 6, skills and compaction:

| Requirement | Test |
|---|---|
| Starting context stays bounded with 200 skills and nested loading works | `two_hundred_skills_keep_starting_context_small_and_nested_loading_works` |
| Main loop does not wait for a background summary | `main_loop_does_not_wait_for_summary` |
| Post-snapshot messages survive the swap | `post_snapshot_messages_survive_summary_swap` |
| Hard-threshold blocking works | `hard_threshold_waits_for_summary` |

Phase 7, events and decider:

| Requirement | Test |
|---|---|
| 100 events produce one main-model call and handlers persist | `one_hundred_events_produce_one_main_model_call_and_handlers_persist` |
| Decider routes to the cheaper model and escalates once | `decider_routes_to_cheaper_model_and_escalates_once` |

Cloud backend:

| Requirement | Test |
|---|---|
| Device approval returns an approved CLI token | `device authorization returns an approved CLI token` |
| Paid execution forwards account, plan, run ID, and code | `paid execution proxies account, plan, run id, and code` |
| Free plan cannot use paid cloud | `free plan cannot use paid cloud execution` |
| Stripe activation works once per event | `valid Stripe webhook activates paid entitlement once` |
| Backend health, paid execution, and plan gate | `backend_health_paid_execution_and_plan_gate_work` |
| Payload limit | `oversized execution payload is rejected` |

## Not verified here

These paths need credentials, a live account, or a target machine, so they are not covered by the repository tests:

- A live OpenAI-compatible provider, including streamed tool calls and cached-token usage.
- Stripe checkout, webhook reconciliation, renewal, cancellation, and entitlement revocation with the Code-specific prices.
- Installing the packaged service and running the cloud backend on a RegicideOS image.
- Deploying the Worker and Rust backend with production secrets and payment links, then running an end-to-end paid cloud session.

## Further reading

- `DESIGN.md` for the design notes.
- `AGENTS.md` for contributor and agent guidance.
- `docs/superpowers/plans` for the phase plans.
- `LICENSE` for the license terms.
