# RegicideOS Code design

## Runtime architecture

`regicideos-core` owns the append-only message log, model abstractions, OpenAI-compatible streaming client, mock model, tool schemas, agent loop, skills, compaction, event routing, and baseline mode. `regicideos-runtime` defines the object-safe `CodeRuntime` and `HostFns` contracts, a scripted runtime for deterministic tests, the Monty worker pool, and the authenticated cloud client. `regicideos-tools` implements workspace-jailed primitives, process polling, persistent event handlers, and deferred tool descriptions. The `regicideos` binary provides local and cloud execution, device login, statistics, benchmarks, an end-to-end scripted demo, and the optional cloud backend.

Each model turn collects one streamed assistant response. Every requested `run_code` invocation is executed and its returned value is appended as a tool message. A response without tool calls ends the session. The turn limit counts model requests.

## Deviations and decisions

1. OpenAI-compatible requests use a function tool whose JSON schema contains one string field named `code`. This is the specification's portable fallback because freeform custom tool inputs are not uniformly supported by OpenAI-compatible providers.
2. `ModelClient::complete` returns a boxed stream. This keeps the trait object-safe while preserving streaming events. `CodeRuntime` and `HostFns` use `async-trait`, which also preserves object safety for `Arc<dyn ...>`.
3. If an assistant response contains several `run_code` calls, the loop executes them sequentially in response order. This keeps transcript ordering deterministic. Model-written programs can still make parallel host calls through Monty's supported `asyncio` subset.
4. Unit tests and the demo use a scripted runtime for deterministic loop verification. Real `run` and `cloud` commands use the Monty subprocess backend, and integration tests exercise that backend directly.
5. The CLI exposes local and cloud execution, device login, statistics, benchmarks, and the optional cloud backend. Account and payment state live in the website Worker and Durable Object. RegicideOS packaging follows the existing `regicide-rust` overlay conventions.
6. Rust is pinned to 1.100.1 with minimum version 1.99 and edition 2024, superseding the original stable-toolchain constraint.
7. The upstream 192-line Monty protocol worker is vendored with attribution so the agent remains one binary. `monty-pool` invokes the hidden `subprocess` command with fresh workers.
8. `salsa` and `salsa-macro-rules` are pinned to 0.28.5 because Monty 1.7.0's own lockfile requires them and newer macro rules reject its `ty` dependencies.
9. `search(query)` uses Wikipedia's public search API. `fetch` permits HTTPS and localhost HTTP with bounded responses and no redirects.
10. Workspace file writes persist through a read-write capability mount. Mount I/O cannot be cancelled after it starts, although the worker and whole run have deadlines.
11. Runtime and host errors currently terminate the agent turn rather than becoming model-correctable tool observations. This will be revisited if benchmark results show avoidable retry loops.
12. Complete JSON request bodies cannot be prefixes of later bodies because their closing message-array and object suffixes differ. The Phase 3 test asserts byte stability through the last prior message and its following comma, which is the meaningful provider-prefix boundary.
13. Cache statistics persist per workspace in `.regicideos/stats.json`. The `stats` subcommand is the CLI equivalent of `/stats` in the current non-interactive binary.
14. Each `exec_wait` call holds that process's async lock for at most its poll slice. A false result releases the lock and leaves the process running for the next model turn.
15. One compaction runs per user `run` call. This prevents recursive summaries while retaining asynchronous behavior and allowing later user runs to compact again.
16. Skill frontmatter intentionally supports the spec's `name` and `description` fields only. Other Hermes frontmatter is preserved in the document but not interpreted by this loader.
17. Phase 7 adds `on`, `decide`, and `event_context` to the twelve base primitives. These are event-specific capabilities loaded with the same deferred tool descriptions rather than an expanded upfront prompt.
18. Baseline tools use the same `positional` and `keyword` JSON envelope as the host boundary instead of provider-specific schemas for every primitive. This keeps A/B semantics identical and avoids inventing per-provider parameter conventions.
19. Cloud execution is a separate backend because Cloudflare Workers do not run the Rust Monty worker. The website owns identity, device approval, entitlement, Stripe reconciliation, and usage state; the Rust backend owns execution and run isolation.
20. Code-specific Stripe links and price IDs are required configuration. No RegicideDB payment link is reused for Code entitlements.
