# Phase 1 adversarial review

Reviewed commit `5333351961ae7d5f279c3f393d5da0a0be4ec7ad` through 10 waves and 30 independent reviewers. Baseline and final formatting, Clippy, and six tests passed. No review edits were made.

## Release blockers

1. Stream completion is not validated. EOF without `[DONE]` succeeds, `Finished` is ignored, post-terminal events are accepted, provider error objects and refusals disappear, unsuccessful finish reasons can succeed, and multiple choices are merged. Locations: `crates/core/src/openai.rs`, `crates/core/src/agent.rs`.
2. Tool batches execute before complete validation. Earlier calls can run before a later malformed call fails. Empty and duplicate IDs, unknown argument fields, and unbounded call counts are accepted.
3. Provider-controlled work is unbounded. HTTP has no deadlines, error and SSE bodies are unbounded, and repeated buffer scanning and front draining can be quadratic.
4. Credential and prompt disclosure paths exist through automatic redirects, non-Unicode base URL fallback, raw provider error bodies, full URL debug output, and reqwest errors.

## Additional findings

- SSE CR-only framing, leading BOM, `tool_calls: null`, and fragmentation-dependent event delivery need conformance tests.
- Public message fields permit invalid role states. Consuming `Agent::run` discards partial transcripts on errors.
- Reasoning metadata is not preserved. Strict mode is forced for every tool schema.
- Public error enums are exhaustive and expose reqwest types.
- Mocks do not record requests, code, or hosts. Streaming tests do not prove early delivery, and the CLI test checks only stdout.
- GPL text is absent and path-only dependencies block registry publication.
- Final-turn calls execute before `MaxTurnsExceeded`. This matches the current design but requires transcript visibility before side-effecting primitives.

## Remediation order

1. Implement explicit terminal-response state and provider outcome handling.
2. Prevalidate complete tool batches and add execution budgets.
3. Add network deadlines, memory bounds, and linear parsing.
4. Close redirect, environment, URL, and error-body disclosure paths.
5. Add adversarial tests and preserve partial transcripts.
6. Address API evolution and distribution metadata before publishing.
