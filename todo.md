# tpt-payments-sim: Todo

Spec: [spec.txt](spec.txt). Parent: [tpt-singularity](../tpt-singularity/todo.md), Phase 3.

Status key: [x] done and tested, [~] partly done (see note), [ ] not started.

## Done (v0.1)

- [x] Acquirer, scheme routes and issuer, all in-house (`lib.rs`, `issuer.rs`)
- [x] Transport with seeded request and response loss (`network.rs`)
- [x] Authorise, capture, refund, reversal and expiry lifecycle
- [x] Idempotent operations on trace number and refund reference
- [x] Contracts C1 to C6, with labels recorded in the audit log (`contracts.rs`)
- [x] Route selection with failover and minimum score (C3)
- [x] Routing capability with bounded grant and revocation (`Capability`)
- [x] Settlement per trace number, with discrepancy reporting
- [x] Audit log through tpt-mnemosyne; decisions verified, issuer outcomes as notes
- [x] Money as `tpt-math-money` values, with checked arithmetic
- [x] Demo: `cargo run --bin demo -- [seed] [log-path]`, with persist and reopen check
- [x] 19 scenario tests (`tests/scenarios.rs`), including conservation under random faults over 20 seeds
- [x] Clippy clean with `-D warnings`; licence check passes under TPT policy (`deny.toml`)
- [x] README, spec.txt and this file

## Open: correctness and coverage

- [ ] Property tests: generate random operation sequences (not only fixed scripts) and check invariants I1 to I7 from the spec. Use a seeded generator, not a new dependency.
- [ ] Fault coverage: a test per operation that loses the request and the response on every retry (currently covered for most, not all combinations).
- [ ] Refund after a lost refund response, retried with a new reference: confirm the double-refund risk is documented and surfaced, or add a guard.
- [ ] Capture retry where the first response is lost and a later attempt succeeds, to test the idempotent capture path directly. Needs per-attempt fault control in `Network`.
- [ ] Expiry boundary: a test at exactly AUTH_EXPIRY_TICKS and one tick past it.
- [ ] Daily limit boundary: a test where the projected total equals the limit exactly (should allow).
- [ ] Settlement with refunds that the issuer posted but the acquirer did not record.

## Open: messages and wire format

- [ ] Confirm the message format decision (ISO 8583 recommended; tpt-singularity INTEGRATION/wedge-payments.md section 2). Blocked on maintainer confirmation.
- [ ] If confirmed: ISO 8583 encode and decode for 0100/0110 (authorisation), 0200/0210 (capture), 0400/0410 (reversal or refund), with a round-trip test per message.
- [ ] Field-level validation: PAN length and Luhn check, amount field width, currency code (ISO 4217 numeric).
- [ ] Reject malformed messages with a typed error, not a panic. Add a fuzz target for the decoder.

## Open: integration with the stack

- [ ] Replace plain-code contracts with `tpt-logic` evaluation. Keep the same inputs (`AuthFacts`, capture and refund facts) and labels (C1 to C6). Add a test that both implementations give the same verdict on the same inputs.
- [ ] Replace the proof reference (SHA-256 of payload) with the `tpt-logic` certificate hash. Make `decide()` the single place where this changes.
- [ ] Replace the local `Capability` with `tpt-kernel` capability tokens. Keep the revoke-after-N-violations semantics. Add a test that a revoked token cannot be used through the kernel.
- [ ] Record verified decisions in a `tpt-mnemosyne` log that persists through `tpt-mnemosyne-store`, not only exported at the end of the demo.
- [ ] Use `tpt-mnemosyne-checkpoint` to seal the log at the end of each run, and verify the seal in the demo.
- [ ] Connect the merchant side: `tpt-payment-merchant` (remote, GitHub) to submit requests into `Simulation::authorise`. Needs the repo cloned.
- [ ] Replace the path dependencies on the sibling repos with versioned dependencies before any publication.

## Open: runnable application

- [ ] A small HTTP or CLI front end that accepts merchant requests and returns states, so the simulation can be driven as an application. Keep it behind a feature so the core stays dependency-free.
- [ ] A deterministic replay command: given a seed and a script file, reproduce a run and print the log root.
- [ ] A report generator: from an audit log, print each transaction's lifecycle and every contract block.

## Open: documentation

- [ ] Fill in the wedge-proven report (tpt-singularity INTEGRATION/wedge-payments.md section 6) once the integration items above are closed.
- [ ] Add a CHANGELOG.md once the first tagged version is cut.

## Out of scope for v0.1

Listed in spec.txt section 2 and section 7. In short: real networks, real money, batch clearing, BIN tables, 3-D Secure, tokenisation, concurrency. Live money is gated behind PCI DSS and a QSA (tpt-singularity Phase 8). Do not start any of it from this repo.
