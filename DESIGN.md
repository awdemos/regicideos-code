# RegicideOS Code design

## Phase 1 architecture

`regicideos-core` owns the append-only message log, model abstraction, OpenAI-compatible streaming client, mock model, tool schema, and agent loop. `regicideos-runtime` defines the object-safe `CodeRuntime` and `HostFns` contracts plus a scripted runtime for deterministic tests. `regicideos-tools` supplies the Phase 1 host boundary; primitive implementations begin in Phase 2. The `regicideos` binary provides an end-to-end scripted demo.

Each model turn collects one streamed assistant response. Every requested `run_code` invocation is executed and its returned value is appended as a tool message. A response without tool calls ends the session. The turn limit counts model requests.

## Deviations and decisions

1. OpenAI-compatible requests use a function tool whose JSON schema contains one string field named `code`. This is the specification's portable fallback because freeform custom tool inputs are not uniformly supported by OpenAI-compatible providers.
2. `ModelClient::complete` returns a boxed stream. This keeps the trait object-safe while preserving streaming events. `CodeRuntime` and `HostFns` use `async-trait`, which also preserves object safety for `Arc<dyn ...>`.
3. If an assistant response contains several `run_code` calls, the loop executes them sequentially in response order. This keeps transcript ordering deterministic. Parallel host calls inside one program are Phase 2 work.
4. Phase 1 uses a scripted runtime in tests and the demo. Monty is introduced in Phase 2, so no Monty feature support claims are made yet.
5. The Phase 1 CLI exposes the scripted demo. Account, payment, cloud runtime, OS packaging, and website changes belong to their respective later integration phases. The existing Pocket ID sign-in and `regicide-rust` packaging conventions are the intended integration points.
6. Rust is pinned to 1.100.1 with minimum version 1.99 and edition 2024, superseding the original stable-toolchain constraint.
