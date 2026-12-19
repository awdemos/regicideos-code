# RegicideOS Code Production Integration Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Deliver a secure local code-mode harness, measured baseline comparison, paid cloud integration, RegicideOS packaging, and persistent Hermes operating guidance.

**Architecture:** Keep the Rust harness independent with core, runtime, tools, and CLI crates. Integrate Hermes through CLI plus skills. Integrate the website through its existing Pocket ID worker and Stripe purchase flow, with a separate Code entitlement and execution API. Package the local binary through the existing RegicideOS overlay and systemd conventions.

**Tech Stack:** Rust 1.100.1, edition 2024, Tokio, Monty 1.7.0 and monty-pool, reqwest, serde, Clap, Cloudflare Workers JavaScript, Pocket ID, Stripe payment links, Jujutsu, Hermes skills.

---

### Task 1: Persistent Hermes integration

**Files:** `regicideos-code/AGENTS.md`, `$HERMES_HOME/skills/regicideos/code-mode/`, `adversarial-security-review`, `requesting-code-review`, `dotfiles/conf/SOUL.md`.

- [ ] Record repository rules, architecture, current status, review findings, Monty facts, and product boundaries.
- [ ] Add mutation-testing, stream-security, batch-preflight, Jujutsu, and risk-scaled review guidance.
- [ ] Record Cargo as the explicit RegicideOS Code exception to the host-wide Forge default because the product specification and acceptance commands use Cargo.
- [ ] Verify skill frontmatter, paths, and a fresh-session discovery prompt.

### Task 2: Provider and loop hardening

**Files:** `crates/core/src/`, `crates/core/tests/`.

- [ ] Add failing tests for premature EOF, post-terminal events, provider errors, unsuccessful finish reasons, refusals, multiple choices, CR/BOM/null SSE, timeouts, limits, redirects, and secret redaction.
- [ ] Implement explicit response state, whole-batch validation, bounded linear parsing, deadlines, redirect denial, and sanitized errors.
- [ ] Preserve final-turn execution as documented while retaining the transcript on errors.
- [ ] Pass `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --all-features -- -D warnings`, and `cargo test --workspace --locked`.

### Task 3: Monty runtime and primitives

**Files:** `crates/runtime/`, `crates/tools/`.

- [ ] Pin Monty 1.7.0 crates and verify the suspend/resume and pool APIs from source.
- [ ] Add execution policy, whole-run deadline, memory and host-call budgets, workspace capability, conversion errors, and return-only truncation.
- [ ] Implement the specified primitives with default-deny OS handling, descriptor-relative paths, full host outputs, process timeouts, and `asyncio.gather` support.
- [ ] Pass parallel-call, path-escape, infinite-loop, memory, call-cap, and full-output/truncation tests.

### Task 4: Prefix accounting and cache-aware processes

**Files:** `crates/core/`, `crates/cli/`.

- [ ] Add cached-token usage events and deterministic request-prefix tests.
- [ ] Add `/stats` reporting and configurable polling below the cache TTL with fake-clock tests.
- [ ] Verify long commands return control between poll slices without losing output.

### Task 5: Skills and asynchronous compaction

**Files:** `crates/core/`, `crates/tools/`.

- [ ] Add hierarchical frontmatter skill indexes with bounded starting context and nested `describe`.
- [ ] Snapshot at 70%, summarize on a Tokio task using the copied context plus appended instructions, preserve post-snapshot messages, and block only at the hard threshold.
- [ ] Verify nonblocking behavior, summary swap ordering, and hard-threshold behavior with delayed mock models.

### Task 6: Event handlers and Decider

**Files:** `crates/core/`, `crates/runtime/`, `crates/tools/`.

- [ ] Persist `on(event_pattern, code)` handlers and execute them without the main model.
- [ ] Route `decide` to a separately configured cheaper client and escalate only the exact `escalate` result.
- [ ] Verify 100 events produce one main-model call and persistence survives reload.

### Task 7: Evaluation harness

**Files:** `crates/cli/`, `bench/`.

- [ ] Add YAML task execution, setup and checker scripts, JSON/text metrics, and baseline separate-tool mode.
- [ ] Ship the five required sample tasks and deterministic local checkers.
- [ ] Verify pass rate, cost, round trips, input tokens, and cache hit rate reporting.

### Task 8: Account, purchase, and cloud integration

**Files:** website worktree `worker/`, `dist/`, `scripts/`, Code `crates/cli/`.

- [ ] Add a product-scoped Code entitlement API with server-side authorization and a CLI device-authorization flow.
- [ ] Add Code purchase links, plan/usage presentation, and honest local/free versus cloud/paid copy.
- [ ] Add a cloud execution endpoint with entitlement checks, quotas, timeouts, bounded payloads, and audit identifiers.
- [ ] Run website unit tests, site checks, search regeneration, and Wrangler dry-run.

### Task 9: RegicideOS packaging

**Files:** `packaging/`, RegicideOS overlay integration sources.

- [ ] Add a pinned source package recipe, unprivileged systemd service, hardening, and install documentation.
- [ ] Record default-image inclusion separately from optional user installation.
- [ ] Verify release binary, service configuration, and package metadata without destructive OS builds.

### Task 10: Production verification

- [ ] Run all Rust, website, packaging, and Hermes checks on the final artifacts.
- [ ] Run an independent adversarial review of the completed diff and remediate release blockers.
- [ ] Update README, DESIGN, phase acceptance tables, and unresolved external deployment requirements.
- [ ] Commit each logical subsystem and leave every working copy accounted for.

## External release gate

Live deployment, domain changes, signup or billing activation, and paid entitlement activation require the owner NCO mandated by `regicideos.com/README.md`. Source implementation and local dry-runs do not satisfy that external authorization gate.
