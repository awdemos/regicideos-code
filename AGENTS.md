# RegicideOS Code

## Repository

- Use `jj` for mutations. Use Git read-only for inspection of the colocated repository.
- Rust 1.99 or newer, edition 2024, pinned to 1.100.1. This repository is an explicit Cargo exception to the host-wide Forge default because its specification and acceptance gates use Cargo.
- Keep the four crates focused: `core`, `runtime`, `tools`, and `cli`.
- No GitHub Actions. Run verification locally.

## Invariants

- Expose only `run_code` to the main model in code mode.
- Keep the system prompt and tool ordering stable. Append state instead of editing past context, except during sanctioned compaction.
- Return full host outputs to programs. Truncate only at the model-context boundary with an explicit byte marker.
- Treat provider responses as untrusted input. Require explicit completion, bound time and memory, prevalidate complete tool batches before side effects, and redact secrets.
- Sandbox code with a workspace capability, default-deny OS handling, whole-run deadlines, memory limits, and per-run host-call budgets.
- Preserve final-turn execution before `MaxTurnsExceeded` until the design is explicitly changed. Return the partial transcript on errors.

## Workflow

- Use red-green tests that observe real request history, runtime inputs, outputs, and side effects. Critical tests must fail against a deliberately broken implementation.
- Verify external APIs against versioned primary documentation or source before use.
- Keep project status and versioned dependency facts in `docs/`, not global agent memory.

## Gates

Run from the repository root after every subsystem:

```bash
cargo fmt --all -- --check
cargo build --workspace --locked
cargo clippy --workspace --all-targets --all-features -- -D warnings
cargo test --workspace --locked
cargo run -p regicideos -- demo
```

For website integration also run `node --test worker/index.test.mjs`, `python3 scripts/check_site.py`, and the documented Wrangler dry-run from the website worktree.

## Current release gate

All seven phases, the benchmark, account-connected cloud execution, and packaging are implemented and locally verified. The real Durable Object store passed initialization and rate-limit checks. Live provider, Stripe lifecycle, installed systemd service, and production deployment remain separate release checks and require the owner NCO.
