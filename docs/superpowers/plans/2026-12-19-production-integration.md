# RegicideOS Code Production Integration Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [x]`) syntax for tracking.

**Goal:** Deliver a secure local code-mode harness, measured baseline comparison, paid cloud integration, RegicideOS packaging, and persistent Hermes operating guidance.

**Architecture:** Keep the Rust harness independent with core, runtime, tools, and CLI crates. Integrate Hermes through CLI plus skills. Integrate the website through its existing Pocket ID worker and Stripe purchase flow, with a separate Code entitlement and execution API. Package the local binary through the existing RegicideOS overlay and systemd conventions.

**Tech Stack:** Rust 1.100.1, edition 2024, Tokio, Monty 1.7.0 and monty-pool, reqwest, serde, Clap, Cloudflare Workers JavaScript, Pocket ID, Stripe payment links, Jujutsu, Hermes skills.

---

### Task 1: Persistent Hermes integration

**Files:** `regicideos-code/AGENTS.md`, `$HERMES_HOME/skills/regicideos/code-mode/`, `adversarial-security-review`, `requesting-code-review`, `dotfiles/conf/SOUL.md`.

- [x] Record repository rules, architecture, current status, review findings, Monty facts, and product boundaries.
- [x] Add mutation-testing, stream-security, batch-preflight, Jujutsu, and risk-scaled review guidance.
- [x] Record Cargo as the explicit RegicideOS Code exception to the host-wide Forge default because the product specification and acceptance commands use Cargo.
- [x] Verify skill frontmatter, paths, and a fresh-session discovery prompt.

### Task 2: Provider and loop hardening

**Files:** `crates/core/src/`, `crates/core/tests/`.

- [x] Add failing tests for premature EOF, post-terminal events, provider errors, unsuccessful finish reasons, refusals, multiple choices, CR/BOM/null SSE, timeouts, limits, redirects, and secret redaction.
- [x] Implement explicit response state, whole-batch validation, bounded linear parsing, deadlines, redirect denial, and sanitized errors.
- [x] Preserve final-turn execution as documented while retaining the transcript on errors.
- [x] Pass `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and `cargo test --workspace --locked`.

### Task 3: Monty runtime and primitives

**Files:** `crates/runtime/`, `crates/tools/`.

- [x] Pin Monty 1.7.0 crates and verify the suspend/resume and pool APIs from source.
- [x] Add execution policy, whole-run deadline, memory and host-call budgets, workspace capability, conversion errors, and return-only truncation.
- [x] Implement the specified primitives with default-deny OS handling, descriptor-relative paths, full host outputs, process timeouts, and `asyncio.gather` support.
- [x] Pass parallel-call, path-escape, infinite-loop, memory, call-cap, and full-output/truncation tests.

### Task 4: Prefix accounting and cache-aware processes

**Files:** `crates/core/`, `crates/cli/`.

- [x] Add cached-token usage events and deterministic request-prefix tests.
- [x] Add `/stats` reporting and configurable polling below the cache TTL with fake-clock tests.
- [x] Verify long commands return control between poll slices without losing output.

### Task 5: Skills and asynchronous compaction

**Files:** `crates/core/`, `crates/tools/`.

- [x] Add hierarchical frontmatter skill indexes with bounded starting context and nested `describe`.
- [x] Snapshot at 70%, summarize on a Tokio task using the copied context plus appended instructions, preserve post-snapshot messages, and block only at the hard threshold.
- [x] Verify nonblocking behavior, summary swap ordering, and hard-threshold behavior with delayed mock models.

### Task 6: Event handlers and Decider

**Files:** `crates/core/`, `crates/runtime/`, `crates/tools/`.

- [x] Persist `on(event_pattern, code)` handlers and execute them without the main model.
- [x] Route `decide` to a separately configured cheaper client and escalate only the exact `escalate` result.
- [x] Verify 100 events produce one main-model call and persistence survives reload.

### Task 7: Evaluation harness

**Files:** `crates/cli/`, `bench/`.

- [x] Add YAML task execution, setup and checker scripts, JSON/text metrics, and baseline separate-tool mode.
- [x] Ship the five required sample tasks and deterministic local checkers.
- [x] Verify pass rate, cost, round trips, input tokens, and cache hit rate reporting.

### Task 8: Account, purchase, and cloud integration

**Files:** website worktree `worker/`, `dist/`, `scripts/`, Code `crates/cli/`.

- [x] Add a product-scoped Code entitlement API with server-side authorization and a CLI device-authorization flow.
- [x] Add Code purchase links, plan/usage presentation, and honest local/free versus cloud/paid copy.
- [x] Add a cloud execution endpoint with entitlement checks, quotas, timeouts, bounded payloads, and audit identifiers.
- [x] Run website unit tests, site checks, search regeneration, and Wrangler dry-run.

### Task 9: RegicideOS packaging

**Files:** `packaging/`, RegicideOS overlay integration sources.

- [x] Add a pinned source package recipe, unprivileged systemd service, hardening, and install documentation.
- [x] Record default-image inclusion separately from optional user installation.
- [x] Verify release binary, service configuration, and package metadata without destructive OS builds.

### Task 10: Production verification

- [x] Run all Rust, website, packaging, and Hermes checks on the final artifacts.
- [x] Run an independent adversarial review of the completed diff and remediate release blockers.
- [x] Update README, DESIGN, phase acceptance tables, and unresolved external deployment requirements.
- [x] Commit each logical subsystem and leave every working copy accounted for.

## External release gate

Live deployment, domain changes, signup or billing activation, and paid entitlement activation require the owner NCO mandated by `regicideos.com/README.md`. Source implementation and local dry-runs do not satisfy that external authorization gate.
