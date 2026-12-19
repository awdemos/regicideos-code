# Phase 1 Minimal Loop Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Build a tested three-turn code-mode agent loop with one `run_code` tool and an OpenAI-compatible streaming client.

**Architecture:** Four workspace crates separate the loop, runtime contracts, host functions, and CLI. Object-safe async traits allow scripted tests and later Monty integration without changing the loop.

**Tech Stack:** Rust 1.100.1, edition 2024, Tokio, async-trait, reqwest, serde, thiserror, anyhow, tracing, Clap.

---

### Task 1: Workspace and contracts

**Files:**
- Create: `Cargo.toml`, `rust-toolchain.toml`, `crates/*/Cargo.toml`
- Create: `crates/runtime/src/lib.rs`, `crates/core/src/lib.rs`

- [ ] Pin Rust 1.100.1, set `rust-version = "1.99"`, and configure edition 2024.
- [ ] Define message, tool, event, runtime, host, and error types.
- [ ] Check with `cargo check --workspace`; expected result is successful type checking after Task 2 supplies the loop.

### Task 2: Three-turn golden transcript

**Files:**
- Create: `crates/core/tests/phase1_loop.rs`
- Create: `crates/core/tests/golden/three_turn_transcript.json`

- [ ] Write the integration test before the agent implementation. Its wished-for API is:

```rust
let model = Arc::new(MockModel::new(scripted_responses()));
let runtime = Arc::new(MockRuntime::new([
    RunOutput::string("3 findings"),
    RunOutput::string("summary ready"),
]));
let agent = Agent::new(model, runtime, Arc::new(NoopHost), 3)?;
let result = agent.run("Fix the parser").await?;
let actual = format!("{}\n", serde_json::to_string_pretty(result.messages())?);
assert_eq!(actual, include_str!("golden/three_turn_transcript.json"));
```

- [ ] Run `cargo test -p regicideos-core --test phase1_loop`; expected RED result is an unresolved `Agent` import before implementation.
- [ ] Implement the loop with exactly `run_code`, append-only messages, sequential tool execution, and a model-request turn limit.
- [ ] Run the same test; expected GREEN result is one passing golden transcript test.

### Task 3: Turn limit

**Files:**
- Modify: `crates/core/tests/phase1_loop.rs`

- [ ] Script one tool call, configure one turn, and assert `AgentError::MaxTurnsExceeded { max_turns: 1 }`.
- [ ] Verify the test fails if the loop performs an extra model request or returns success.
- [ ] Run `cargo test -p regicideos-core --test phase1_loop`; both integration tests must pass.

### Task 4: Streaming clients and demo

**Files:**
- Create: `crates/core/src/model.rs`, `crates/core/src/openai.rs`
- Create: `crates/tools/src/lib.rs`, `crates/cli/src/main.rs`

- [ ] Test SSE decoding across arbitrary chunk boundaries, including streamed tool-call arguments and `[DONE]`.
- [ ] Implement `MockModel` from scripted responses and the reqwest OpenAI-compatible client using `OPENAI_BASE_URL`, `OPENAI_API_KEY`, and `OPENAI_MODEL`.
- [ ] Implement `regicideos demo` through the real `Agent::run` path with scripted model and runtime responses.
- [ ] Run `cargo run -p regicideos -- demo`; expected stdout is `Fixed the parser and verified the tests.`.

### Task 5: Verification and documentation

**Files:**
- Create: `README.md`, `DESIGN.md`

- [ ] Run `cargo fmt --all -- --check`.
- [ ] Run `cargo build`; expected result is zero errors.
- [ ] Run `cargo clippy -- -D warnings`; expected result is zero warnings.
- [ ] Run `cargo test`; expected result is all unit, integration, and documentation tests passing.
- [ ] Record architecture, environment variables, test commands, acceptance results, deviations, and open risks.
