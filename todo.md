# tpt-payments-sim: Todo

Spec: [spec.txt](spec.txt). Parent: [tpt-singularity](../tpt-singularity/todo.md), Phase 3.

Status key: [x] done and tested, [~] partly done (see note), [ ] not started or blocked (see note).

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

## Done (v0.2)

- [x] Property tests over seeded random sequences, checking I1 to I7 after every operation (`tests/properties.rs`). The run must reach every transaction state, so it cannot pass vacuously.
- [x] Fault coverage: every fate sequence for authorise (with reversal), capture and refund (`tests/faults.rs`)
- [x] Refund after a lost refund response: a second refund on the transaction is refused until the first is confirmed (`RefundPending`). A reference reused for a different refund is refused too.
- [x] Capture retry after a lost response, applied once (`script_network`, `Fate`)
- [x] Expiry boundary at exactly `AUTH_EXPIRY_TICKS`, and daily and per-transaction limits at exactly their values
- [x] Settlement finds a refund the issuer posted and the acquirer did not record, and clears when retried
- [x] Field checks: PAN length and Luhn, amount scale and width, currency ISO 4217 numeric code. The currency table covers nine codes (`validate.rs`).
- [x] Audit log written to a `FileStore` during the run, not only at the end (`attach_store`; demo and `tests/persistence.rs`)
- [x] Deterministic replay: `tpt-sim --seed N --script FILE` prints the transcript and log root (`script.rs`)
- [x] Report generator: `tpt-sim report LOG_FILE` prints each lifecycle and every refusal with its rule (`report.rs`)
- [x] Command-line front end behind the `cli` feature, with no extra dependencies (`src/bin/tpt-sim.rs`)

## Open: correctness and coverage

(none)

## Open: messages and wire format

- [ ] Confirm the message format decision (ISO 8583 recommended; tpt-singularity INTEGRATION/wedge-payments.md section 2). **Blocked on maintainer confirmation.** The wedge plan still says "not yet confirmed".
- [ ] If confirmed: ISO 8583 encode and decode for 0100/0110 (authorisation), 0200/0210 (capture), 0400/0410 (reversal or refund), with a round-trip test per message. Blocked on the item above.
- [~] Field-level validation is done on the structs (PAN, amount, currency; see Done v0.2). It still needs the wire fields once ISO 8583 is in, and the currency table covers only the nine listed codes.
- [~] Reject malformed messages with a typed error, not a panic: done for `authorise` (`SimError::Malformed`). The decoder fuzz target waits for the ISO 8583 decoder.

## Open: integration with the stack

- [ ] Replace plain-code contracts with `tpt-logic` evaluation. **Blocked:** `tpt-logic` is not published. Its GitHub `master` holds only `.gitignore`, `spec.txt` and `todo.md`, and the local HEAD (`5b85651`) is not pushed, so Cargo cannot fetch it. Once it is pushed, the bridge crates (`tpt-logic-bridge`, `-solver`, `-ast`, `-parser`) have only in-repo path dependencies and can be pinned. Also note: C4 (a set of allowed currencies) is a disjunction, which a single conjunctive `ensures` cannot express; it would stay a membership check.
- [ ] Replace the proof reference (SHA-256 of payload) with the `tpt-logic` certificate hash. Blocked on the item above. `decide()` is still the single place for the change.
- [ ] Replace the local `Capability` with `tpt-kernel` capability tokens. **Blocked:** `crates/tpt-k-ipc-cap/Cargo.toml` depends on `tpt-primitives` through `../../../tpt-primitives`, a path outside the kernel repo, so a git checkout cannot build it. Upstream needs a published `tpt-primitives` dependency or a workspace that holds both.
- [x] Record verified decisions in a `tpt-mnemosyne` log that persists through `tpt-mnemosyne-store`, not only exported at the end of the demo.
- [ ] Use `tpt-mnemosyne-checkpoint` to seal the log at the end of each run, and verify the seal in the demo. **Blocked:** `crates/tpt-mnemosyne-checkpoint/Cargo.toml` depends on `tpt-primitives` and `tpt-sign` through paths outside the mnemosyne repo, so the same upstream fix is needed.
- [~] Connect the merchant side: `tpt-payment-merchant` is cloned to `../tpt-payment-merchant`. It is a Node/TypeScript service (Stripe-style gateway interface), not a Rust crate, so it cannot be a Cargo dependency. Connecting it needs (a) an HTTP front end here, which is not built yet (the CLI is), and (b) a gateway adapter in that repo. Decision needed before either is written.
- [~] Replace the path dependencies on the sibling repos with versioned dependencies before any publication. Done for the git dependencies on `tpt-math` and `tpt-mnemosyne`, pinned to revisions (commit `2cc9165`). Publication is still blocked, because the sibling crates are not on crates.io and `publish = false`.

## Open: runnable application

- [x] A command-line front end that accepts requests and returns states (`tpt-sim`, behind the `cli` feature). An HTTP front end is not built; see the merchant item above.
- [x] A deterministic replay command: given a seed and a script file, reproduce a run and print the log root.
- [x] A report generator: from an audit log, print each transaction's lifecycle and every contract block.

## Open: documentation

- [ ] Fill in the wedge-proven report (tpt-singularity INTEGRATION/wedge-payments.md section 6) once the integration items above are closed. Blocked: the tpt-logic, tpt-kernel and checkpoint items are open.
- [ ] Add a CHANGELOG.md once the first tagged version is cut. No version is tagged yet.

## Out of scope for v0.1

Listed in spec.txt section 2 and section 7. In short: real networks, real money, batch clearing, BIN tables, 3-D Secure, tokenisation, concurrency. Live money is gated behind PCI DSS and a QSA (tpt-singularity Phase 8). Do not start any of it from this repo.
