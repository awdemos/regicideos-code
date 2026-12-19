# RegicideOS Code

A Rust code-mode agent harness for RegicideOS. The model writes short programs and receives only each program's returned value. This repository is separate from the public website and OS image sources.

## Production status

All seven phases, the separate-tool benchmark, account-connected cloud execution, and RegicideOS packaging are implemented. Local verification includes real Monty subprocess execution, provider and Durable Object integration tests, a release build, and systemd validation. Live provider, Stripe lifecycle, installed service, and production deployment require separate checks and the owner NCO.

## Architecture

- `crates/core`: append-only messages, agent loop, tool schemas, model traits, mock model, OpenAI-compatible HTTP/SSE client, hierarchical skills, asynchronous compaction, event routing, and separate-tool baseline.
- `crates/runtime`: object-safe `CodeRuntime` and `HostFns` traits, Monty worker pool, deterministic mock runtime, and authenticated cloud client.
- `crates/tools`: workspace-jailed primitives, persistent event handlers, process polling, and deferred tool descriptions.
- `crates/cli`: single `regicideos` binary with local and cloud execution, device login, statistics, benchmarks, and the optional cloud backend.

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
Scripted demo complete: two mocked run_code calls; no Python was executed.
```

The demo drives the real agent loop with two scripted `run_code` calls followed by a final assistant response.

## OpenAI-compatible client

`regicideos_core::openai::OpenAIClient::from_env()` reads:

- `OPENAI_BASE_URL`, default `https://api.openai.com/v1`
- `OPENAI_API_KEY`, required
- `OPENAI_MODEL`, required

The client sends `POST /chat/completions` with `stream: true`, bearer authentication, and exactly one strict function tool. Its schema has one string field named `code`. Text deltas are streamed immediately. Tool-call argument deltas are assembled before the complete call enters the agent loop.

The HTTP tests use a local server. No external provider request is made by the test suite or demo.

## Run a configured provider

Set `OPENAI_API_KEY` and `OPENAI_MODEL`, optionally `OPENAI_BASE_URL`, then run:

```bash
cargo run -p regicideos -- run "Inspect this workspace and summarize the build state"
```

The command uses the local Monty subprocess runtime and workspace host. Provider charges are separate from the free local harness.

## Monty 1.7.0 feature audit

The runtime pins Monty 1.7.0 and `salsa` 0.28.5 to match the upstream lockfile. It supports `async def`, `await`, `asyncio.run`, `asyncio.gather`, `asyncio.create_task`, `asyncio.wait`, `asyncio.sleep`, `match`, simple classes, comprehensions, and the documented standard-library subset.

Unsupported or restricted features include generator functions, `del`, exception groups, PEP 695 aliases, metaclasses, method decorators, `async with`, `async for`, async comprehensions, third-party packages, `asyncio.wait_for`, `TaskGroup`, and an exposed event loop. Coroutines are single-shot, gather starts only when awaited, and concurrency is cooperative and host-driven. See the [versioned limitations index](https://github.com/pydantic/monty/blob/v1.7.0/docs/limitations/index.md) and [asyncio limitations](https://github.com/pydantic/monty/blob/v1.7.0/docs/limitations/asyncio.md).

Phase 2 acceptance tests run real embedded workers for three parallel calls, path escapes, infinite-loop timeout, memory and host-call limits, full internal outputs with return truncation, file operations, and process polling.

## Phase 1 acceptance

| Requirement | Test | Result |
|---|---|---|
| Exactly one model-facing `run_code` tool with a string code field | `run_code_is_the_only_model_facing_tool` | Pass |
| Three-turn session matches the golden append-only transcript | `three_turn_session_matches_golden_transcript` | Pass |
| Max-turn limit stops a session that still requests code execution | `model_request_limit_stops_the_loop` | Pass |
| Fragmented SSE and streamed tool arguments decode correctly | `sse_decoder_handles_every_split_and_assembles_tool_calls` | Pass |
| OpenAI-compatible HTTP request and streaming response work | `client_posts_one_tool_and_streams_response` | Pass |
| Single binary runs the three-turn loop end to end | `demo_runs_three_turn_session_end_to_end` | Pass |

## Cache statistics and long commands

Provider usage chunks update running token and cached-token totals through `tracing`. Each workspace persists totals in `.regicideos/stats.json`.

```bash
cargo run -p regicideos -- stats
```

`exec_wait` defaults to 240-second poll slices. A false result returns control without killing the process. The paused-clock test confirms five four-minute polls across a simulated 20-minute command.

## Phase 2 acceptance

| Requirement | Test | Result |
|---|---|---|
| Three parallel host calls join into a small summary | `three_parallel_calls_return_only_a_small_summary` | Pass |
| Workspace path escapes are rejected | `path_escape_is_rejected` | Pass |
| Infinite loops stop at the whole-run deadline | `infinite_loop_is_killed_by_timeout` | Pass |
| Large values stay full internally and truncate on return | `large_output_is_full_for_program_and_truncated_on_return` | Pass |
| File operations and process polling | `file_edit_grep_and_process_poll_work` | Pass |
| Memory and host-call limits | `memory_and_host_call_limits_are_enforced` | Pass |

## Hierarchical skills and compaction

Skill directories contain Markdown files with `name` and `description` frontmatter. Initial context contains only top-level names and descriptions. `describe("group/child")` loads nested documents, while `describe("group")` lists immediate children.

Compaction snapshots at 70% of the configured hard token threshold. A background task summarizes the copied context with appended instructions. Post-snapshot messages survive the swap, and only the hard threshold blocks the main loop. Each user run compacts at most once.

## Phase 3 and 4 acceptance

| Requirement | Test | Result |
|---|---|---|
| Stable request bytes through the last prior message | `request_prefix_is_stable_when_messages_are_appended` | Pass |
| Cached-token usage decoding | `usage_chunks_update_cache_statistics` | Pass |
| Twenty-minute command polls at four-minute intervals | `twenty_minute_command_polls_at_four_minute_intervals` | Pass |

## Event handlers and Decider

`on(event_pattern, code)` persists handlers in `.regicideos/handlers.json`. Handlers execute through Monty without the main model and can read the current event with `event_context()`. `decide(question, context)` uses a separately configured cheaper client. Only the exact string `escalate` triggers the main model.

## Phase 5 and 6 acceptance

| Requirement | Test | Result |
|---|---|---|
| Starting context stays bounded with 200 skills and nested loading works | `two_hundred_skills_keep_starting_context_small_and_nested_loading_works` | Pass |
| Main loop does not wait for a background summary | `main_loop_does_not_wait_for_summary` | Pass |
| Post-snapshot messages survive the swap | `post_snapshot_messages_survive_summary_swap` | Pass |
| Hard-threshold blocking works | `hard_threshold_waits_for_summary` | Pass |

## Account-connected cloud runtime

Authorize a device, then use the paid cloud runtime:

```bash
regicideos login
regicideos run --cloud "Analyze the build logs"
```

Tokens are stored with mode 0600 under `~/.config/regicideos/token.json`, or `REGICIDEOS_CONFIG_HOME` when set. The website checks entitlement before proxying execution to the separate Rust backend. Serve that backend with:

```bash
CODE_TRUSTED_SECRET=<shared-secret> regicideos cloud --listen 127.0.0.1:8080
```

The backend enforces account, plan, run ID, request-size, concurrency, and whole-run limits. Paid plans are activated only after verified Stripe events. Live activation and deployment require the owner NCO.

## Evaluation harness

Run the five sample tasks in code mode or separate-tool baseline mode:

```bash
cargo run -p regicideos -- bench bench/tasks.yaml --mock
cargo run -p regicideos -- bench bench/tasks.yaml --mock --baseline
```

The report includes pass rate, cost per task, model round trips, input tokens, and cache hit rate. Set `REGICIDEOS_INPUT_COST_PER_MILLION` and `REGICIDEOS_OUTPUT_COST_PER_MILLION` for nonzero cost reporting. Real provider runs omit `--mock`; deterministic local runs include it.

Current mock results: both modes pass all five tasks. Code mode averages 2.0 model round trips, baseline averages 2.4, with 1,000 versus 1,200 total input tokens and an 80% cache hit rate.

## Phase 7 acceptance

| Requirement | Test | Result |
|---|---|---|
| 100 events produce one main-model call and handlers persist | `one_hundred_events_produce_one_main_model_call_and_handlers_persist` | Pass |
| Decider routes to the cheaper model and escalates once | `decider_routes_to_cheaper_model_and_escalates_once` | Pass |

## Cloud acceptance

| Requirement | Test | Result |
|---|---|---|
| Device approval returns an approved CLI token | `device authorization returns an approved CLI token` | Pass |
| Paid execution forwards account, plan, run ID, and code | `paid execution proxies account, plan, run id, and code` | Pass |
| Free plan cannot use paid cloud | `free plan cannot use paid cloud execution` | Pass |
| Stripe activation works once per event | `valid Stripe webhook activates paid entitlement once` | Pass |
| Backend health, paid execution, and plan gate | `backend_health_paid_execution_and_plan_gate_work` | Pass |
| Payload limit | `oversized execution payload is rejected` | Pass |

## Evaluation acceptance

| Requirement | Test | Result |
|---|---|---|
| Five sample tasks pass in code mode | `regicideos bench bench/tasks.yaml --mock` | Pass: 5/5 |
| Five sample tasks pass with separate baseline tools | `regicideos bench bench/tasks.yaml --mock --baseline` | Pass: 5/5 |
| Metrics include pass rate, cost, round trips, input tokens, and cache hit rate | JSON reports inspected | Pass |

## Release checks requiring the owner NCO

- Exercise a live OpenAI-compatible provider, including streamed tool calls and cached-token usage.
- Verify Stripe checkout, webhook reconciliation, subscription renewal, cancellation, and entitlement revocation with the Code-specific prices.
- Install the Gentoo package and verify the cloud systemd service with Bubblewrap on the target RegicideOS image.
- Deploy the Worker and Rust backend, configure production secrets and Code-specific payment links, then run an end-to-end paid cloud session.
