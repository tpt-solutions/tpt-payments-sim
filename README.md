# tpt-payments-sim

A fully simulated card payment network (acquirer, scheme and issuer, all in-house) for the payments wedge. It connects to no real network, holds no card data, and moves no real money.

Part of the [tpt-singularity](../tpt-singularity/README.md) stack. Wedge plan: [INTEGRATION/wedge-payments.md](../tpt-singularity/INTEGRATION/wedge-payments.md).

## What it does

- **Authorise, capture, refund, reverse, expire** through a simulated acquirer, a route to the scheme, and a mock issuer that holds funds.
- **Checks every action against contracts** before it leaves the acquirer: per-transaction limit (C1), merchant daily limit (C2), route score (C3), currency (C4), refund within captured (C5), capture within authorisation (C6). A blocked action is recorded and changes no money.
- **Checks field rules** on every request: PAN is 13 to 19 digits and passes the Luhn check, amount has at most two decimal places and fits 12 digits in minor units, and currency has an ISO 4217 numeric code. A malformed request returns a typed error and does not count against the routing capability.
- **Injects failures** from a seeded generator: a lost request, or a lost response after the other side has acted. Timeouts trigger a reversal. If that also fails, the transaction goes to `NeedsReview`. It never stays in an unrecorded state.
- **Keeps every operation idempotent** on its key, so retries after a lost response are safe. A refund retried with the same reference is applied once.
- **Guards unconfirmed refunds.** While a refund's outcome is unknown, the transaction takes no other refund. A new reference is refused until the first one is confirmed, so a retry cannot refund twice.
- **Records decisions** in a `tpt-mnemosyne` log. Contract decisions are verified entries. Issuer outcomes are unverified notes.
- **Settles** by comparing the acquirer's record with the issuer's postings for each transaction. Mismatches are reported, not hidden.
- **Revokes the routing agent's capability** after repeated requests above its grant.

## Run

```
cargo run --bin demo -- [seed] [log-path]
cargo test
cargo clippy --all-targets -- -D warnings
```

The demo runs a seeded scenario. It writes the audit log to a file through `tpt-mnemosyne-store` as the run goes, reopens the file, and checks the root and an inclusion proof.

### Command line (`tpt-sim`)

The `cli` feature builds the `tpt-sim` command. It has no extra dependencies.

```
cargo run --features cli --bin tpt-sim -- --seed 42 --script scenario.txt [--log run.mnemo] [--faults 30 30]
cargo run --features cli --bin tpt-sim -- report run.mnemo
```

A script is one command per line: `card`, `authorise`, `capture`, `refund`, `route`, `advance`, `faults`, `settle`, `report`. The commands are listed in `src/script.rs`. A script run prints a transcript, ending with the log entry count and root. The same seed and script always give the same transcript, so a run can be replayed. `--log` writes the audit log to a new file as the run goes. An existing file is never overwritten. `report` prints each transaction's lifecycle and every refusal, with the rule that stopped it, from a log file.

## Stand-ins for the full stack

| Here | In the full stack | Why it is a stand-in |
|---|---|---|
| Plain-code contracts (`contracts.rs`) | `tpt-logic` QF_LRA contracts | `tpt-logic` is not yet integrated. The inputs and verdicts are the same, so this swaps in later. |
| Proof reference = SHA-256 of the decision | `tpt-logic` certificate hash | `tpt-logic` is not published: its GitHub repository holds only a stub, so no git dependency can resolve. |
| Capability table (`Capability`) | `tpt-kernel` capability tokens | `tpt-kernel` depends on `tpt-primitives` through a path outside its repository, so Cargo cannot fetch it. |
| Audit log has no signed checkpoint | `tpt-mnemosyne-checkpoint` seal | The checkpoint crate has the same path-dependency problem as `tpt-kernel`. |
| Plain structs for messages | ISO 8583 messages | The message format is recommended but not confirmed (see the wedge plan). |
| Local routes (`SCHEME-A`, `SCHEME-B`) | Real scheme connections | Simulation only. |

## Limits

- The network is a single process. There is no concurrency, and no real latency.
- Daily limits use a logical clock (`TICKS_PER_DAY`), not wall time.
- Settlement compares per-transaction nets. It does not model batch files or clearing cycles.
- The issuer does not check cards against a BIN table. Every PAN is looked up as an account.
- A lost reversal leaves the transaction in `NeedsReview` by design. A person resolves it.

## Tests

`cargo test` runs 47 tests:

- `tests/faults.rs`: every operation under every sequence of delivered, lost-request and lost-response attempts. Each case ends in a recorded state, with the books balanced and no orphan hold.
- `tests/properties.rs`: seeded random operation sequences over 40 seeds, with invariants I1 to I7 checked after every operation. The test also checks that the sequences reach every transaction state, so it cannot pass vacuously.
- `tests/persistence.rs`: the audit log is written to a file store during the run and reads back with the same root.
- `tests/scenarios.rs` (28 tests) covers:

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
- determinism: the same seed gives the same run,
- boundaries: each limit at its exact value, and expiry at exactly the limit,
- retries: a capture whose first response is lost, and a refund that is refused while another is unconfirmed,
- field checks: malformed PAN and amount refused with typed errors.

Unit tests in `src/validate.rs`, `src/report.rs` and `src/script.rs` cover the field rules, the report, and script replay.

## Licence

`MIT OR Apache-2.0`. See [LICENSE-MIT](LICENSE-MIT) and [LICENSE-APACHE](LICENSE-APACHE).
