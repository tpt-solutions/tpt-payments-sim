# tpt-payments-sim

A fully simulated card payment network (acquirer, scheme and issuer, all in-house) for the payments wedge. It connects to no real network, holds no card data, and moves no real money.

Part of the [tpt-singularity](../tpt-singularity/README.md) stack. Wedge plan: [INTEGRATION/wedge-payments.md](../tpt-singularity/INTEGRATION/wedge-payments.md).

## What it does

- **Authorise, capture, refund, reverse, expire** through a simulated acquirer, a route to the scheme, and a mock issuer that holds funds.
- **Checks every action against contracts** before it leaves the acquirer: per-transaction limit (C1), merchant daily limit (C2), route score (C3), currency (C4), refund within captured (C5), capture within authorisation (C6). A blocked action is recorded and changes no money.
- **Injects failures** from a seeded generator: a lost request, or a lost response after the other side has acted. Timeouts trigger a reversal. If that also fails, the transaction goes to `NeedsReview`. It never stays in an unrecorded state.
- **Keeps every operation idempotent** on its key, so retries after a lost response are safe. A refund retried with the same reference is applied once.
- **Records decisions** in a `tpt-mnemosyne` log. Contract decisions are verified entries. Issuer outcomes are unverified notes.
- **Settles** by comparing the acquirer's record with the issuer's postings for each transaction. Mismatches are reported, not hidden.
- **Revokes the routing agent's capability** after repeated requests above its grant.

## Run

```
cargo run --bin demo -- [seed] [log-path]
cargo test
cargo clippy --all-targets -- -D warnings
```

The demo runs a seeded scenario, writes the audit log to a file through `tpt-mnemosyne-store`, reopens it, and checks the root and an inclusion proof.

## Stand-ins for the full stack

| Here | In the full stack | Why it is a stand-in |
|---|---|---|
| Plain-code contracts (`contracts.rs`) | `tpt-logic` QF_LRA contracts | `tpt-logic` is not yet integrated. The inputs and verdicts are the same, so this swaps in later. |
| Proof reference = SHA-256 of the decision | `tpt-logic` certificate hash | The certificate format is not final. |
| Capability table (`Capability`) | `tpt-kernel` capability tokens | `tpt-kernel` is not cloned or built. |
| Plain structs for messages | ISO 8583 messages | The message format is recommended but not confirmed (see the wedge plan). |
| Local routes (`SCHEME-A`, `SCHEME-B`) | Real scheme connections | Simulation only. |

## Limits

- The network is a single process. There is no concurrency, and no real latency.
- Daily limits use a logical clock (`TICKS_PER_DAY`), not wall time.
- Settlement compares per-transaction nets. It does not model batch files or clearing cycles.
- The issuer does not check cards against a BIN table. Every PAN is looked up as an account.
- A lost reversal leaves the transaction in `NeedsReview` by design. A person resolves it.

## Tests

`tests/scenarios.rs` (19 tests) covers:

- the happy path and money conservation,
- each contract's block, with the change to money checked,
- route failover and the minimum route score,
- issuer declines and insufficient funds,
- expiry of an authorisation,
- revocation of the routing capability,
- lost requests and lost responses on authorisation, capture, refund and reversal,
- settlement detecting a capture the acquirer did not confirm,
- refund idempotency with a shared reference,
- an invariant: money is conserved under random faults across 20 seeds,
- the audit log: every entry provable, and decisions verified while notes are not,
- determinism: the same seed gives the same run.

## Licence

`MIT OR Apache-2.0`. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
