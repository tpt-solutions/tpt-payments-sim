//! A line-based script that drives the simulation. It is the engine behind the
//! `tpt-sim` command, and the replay: the same seed and the same script always give the
//! same transcript and the same audit log root.
//!
//! Commands, one per line. Blank lines and lines starting with `#` are ignored.
//!
//! ```text
//! card PAN BALANCE                 open a card with funds (NZD)
//! authorise MERCHANT PAN AMOUNT    merchant is one word; prints the trace number and state
//! capture STAN AMOUNT
//! refund STAN AMOUNT REFERENCE
//! route primary up|down            primary route is SCHEME-A; the backup is SCHEME-B
//! advance TICKS
//! faults REQUEST RESPONSE          loss rates in parts per thousand
//! settle                           matched count and discrepancies
//! report                           lifecycle and refusals, from the audit log
//! ```
//!
//! A command that the simulation refuses is printed as `error: ...`, and the script
//! carries on. A line that does not parse stops the script with its line number.

use std::fmt::Write as _;

use tpt_math_money::{Currency, Decimal, Money};

use crate::network::Faults;
use crate::report;
use crate::{Simulation, TxnState};

/// A line that could not be read as a command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    pub line: usize,
    pub message: String,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "script line {}: {}", self.line, self.message)
    }
}

impl std::error::Error for ScriptError {}

/// A short description of a transaction state, for transcripts.
pub fn describe(state: &TxnState) -> String {
    match state {
        TxnState::Authorised => "Authorised".into(),
        TxnState::Declined(r) => format!("Declined ({r})"),
        TxnState::Blocked(r) => format!("Blocked ({r})"),
        TxnState::Reversed(r) => format!("Reversed ({r})"),
        TxnState::Captured => "Captured".into(),
        TxnState::Expired => "Expired".into(),
        TxnState::NeedsReview(r) => format!("NeedsReview ({r})"),
    }
}

/// Lowercase hex, for printing digests.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn amount(text: &str, line: usize) -> Result<Money, ScriptError> {
    let decimal = Decimal::parse(text).map_err(|e| ScriptError {
        line,
        message: format!("bad amount {text:?}: {e}"),
    })?;
    let nzd = Currency::new("NZD").map_err(|e| ScriptError {
        line,
        message: e.to_string(),
    })?;
    Ok(Money::new(decimal, nzd))
}

fn number(text: &str, line: usize) -> Result<u64, ScriptError> {
    text.parse().map_err(|_| ScriptError {
        line,
        message: format!("expected a number, got {text:?}"),
    })
}

/// The arguments after the command name, which must be exactly `N` of them.
fn expect_args<'a, const N: usize>(parts: &[&'a str], usage: &str, line: usize) -> Result<[&'a str; N], ScriptError> {
    parts[1..].try_into().map_err(|_| ScriptError {
        line,
        message: format!("usage: {usage}"),
    })
}

/// Runs a script against `sim` and returns the transcript. The transcript ends with the
/// entry count and the audit log root, so two runs can be compared by their last line.
pub fn run(sim: &mut Simulation, script: &str) -> Result<String, ScriptError> {
    let mut out = String::new();
    for (index, raw) in script.lines().enumerate() {
        let line = index + 1;
        let text = raw.trim();
        if text.is_empty() || text.starts_with('#') {
            continue;
        }
        let parts: Vec<&str> = text.split_whitespace().collect();
        command(sim, &parts, line, &mut out)?;
    }
    let log = sim.log();
    let _ = writeln!(out, "end: {} log entries, root {}", log.len(), hex(&log.root()));
    Ok(out)
}

fn command(sim: &mut Simulation, parts: &[&str], line: usize, out: &mut String) -> Result<(), ScriptError> {
    match parts[0] {
        "card" => {
            let [pan, balance] = expect_args::<2>(parts, "card PAN BALANCE", line)?;
            let funds = amount(balance, line)?;
            sim.issuer_mut().add_account(pan, funds);
            let _ = writeln!(out, "card {pan} opened with {funds}");
        }
        "authorise" => {
            let [merchant, pan, value] = expect_args::<3>(parts, "authorise MERCHANT PAN AMOUNT", line)?;
            let value = amount(value, line)?;
            match sim.authorise(merchant, pan, value) {
                Ok(stan) => {
                    let state = sim.txn(stan).map(|t| describe(&t.state)).unwrap_or_default();
                    let _ = writeln!(out, "stan {stan}: {state}");
                }
                Err(e) => {
                    let _ = writeln!(out, "error: {e}");
                }
            }
        }
        "capture" => {
            let [stan, value] = expect_args::<2>(parts, "capture STAN AMOUNT", line)?;
            let stan = number(stan, line)?;
            let value = amount(value, line)?;
            match sim.capture(stan, value) {
                Ok(state) => {
                    let _ = writeln!(out, "stan {stan}: {}", describe(&state));
                }
                Err(e) => {
                    let _ = writeln!(out, "error: {e}");
                }
            }
        }
        "refund" => {
            let [stan, value, reference] = expect_args::<3>(parts, "refund STAN AMOUNT REFERENCE", line)?;
            let stan = number(stan, line)?;
            let value = amount(value, line)?;
            let reference = number(reference, line)?;
            match sim.refund(stan, value, reference) {
                Ok(()) => {
                    let _ = writeln!(out, "stan {stan}: refund {reference} applied");
                }
                Err(e) => {
                    let _ = writeln!(out, "error: {e}");
                }
            }
        }
        "route" => {
            let [name, state] = expect_args::<2>(parts, "route primary up|down", line)?;
            if name != "primary" {
                return Err(ScriptError {
                    line,
                    message: format!("unknown route {name:?}; only primary is settable"),
                });
            }
            let up = match state {
                "up" => true,
                "down" => false,
                other => {
                    return Err(ScriptError {
                        line,
                        message: format!("expected up or down, got {other:?}"),
                    })
                }
            };
            sim.set_primary_route_up(up);
            let _ = writeln!(out, "primary route {}", if up { "up" } else { "down" });
        }
        "advance" => {
            let [ticks] = expect_args::<1>(parts, "advance TICKS", line)?;
            sim.advance(number(ticks, line)?);
            let _ = writeln!(out, "tick {}", sim.tick());
        }
        "faults" => {
            let [request, response] = expect_args::<2>(parts, "faults REQUEST RESPONSE", line)?;
            let to_rate = |text: &str| -> Result<u32, ScriptError> {
                let n = number(text, line)?;
                u32::try_from(n).ok().filter(|n| *n <= 1000).ok_or(ScriptError {
                    line,
                    message: "loss rates are parts per thousand, 0 to 1000".into(),
                })
            };
            sim.set_faults(Faults {
                drop_request_permille: to_rate(request)?,
                drop_response_permille: to_rate(response)?,
            });
            let _ = writeln!(out, "faults set");
        }
        "settle" => {
            expect_args::<0>(parts, "settle", line)?;
            match sim.settle() {
                Ok(report) => {
                    let _ = writeln!(
                        out,
                        "settlement: {} matched, {} discrepancies",
                        report.matched,
                        report.discrepancies.len()
                    );
                    for d in &report.discrepancies {
                        let show = |m: &Option<Money>| m.map(|m| m.to_string()).unwrap_or_else(|| "none".into());
                        let _ = writeln!(out, "  stan {}: acquirer={} issuer={}", d.stan, show(&d.acquirer), show(&d.issuer));
                    }
                }
                Err(e) => {
                    let _ = writeln!(out, "error: {e}");
                }
            }
        }
        "report" => {
            expect_args::<0>(parts, "report", line)?;
            out.push_str(&report::render(sim.log()));
        }
        other => {
            return Err(ScriptError {
                line,
                message: format!("unknown command {other:?}"),
            })
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::default_policy;

    fn fresh(seed: u64) -> Simulation {
        Simulation::new(seed, Faults::default(), default_policy())
    }

    #[test]
    fn a_script_runs_the_lifecycle() {
        let mut sim = fresh(1);
        let transcript = run(
            &mut sim,
            "# open a card and take a payment\n\
             card 4000000000000002 500.00\n\
             authorise Kiwi_Cafe 4000000000000002 100.00\n\
             capture 1 80.00\n\
             refund 1 30.00 1\n\
             settle\n",
        )
        .unwrap();
        assert!(transcript.contains("stan 1: Authorised"), "{transcript}");
        assert!(transcript.contains("stan 1: Captured"), "{transcript}");
        assert!(transcript.contains("stan 1: refund 1 applied"), "{transcript}");
        assert!(transcript.contains("settlement: 1 matched, 0 discrepancies"), "{transcript}");
    }

    #[test]
    fn refused_commands_print_an_error_and_the_script_goes_on() {
        let mut sim = fresh(1);
        let transcript = run(
            &mut sim,
            "card 4000000000000002 500.00\n\
             authorise Kiwi_Cafe 4000000000000001 10.00\n\
             authorise Kiwi_Cafe 4000000000000002 10.00\n",
        )
        .unwrap();
        assert!(transcript.contains("error: malformed request: PAN fails the Luhn check"), "{transcript}");
        assert!(transcript.contains("stan 2: Authorised"), "{transcript}");
    }

    #[test]
    fn a_bad_line_stops_the_script_with_its_number() {
        let mut sim = fresh(1);
        let err = run(&mut sim, "card 4000000000000002 500.00\nfly away\n").unwrap_err();
        assert_eq!(err.line, 2);
        assert!(err.message.contains("unknown command"));
    }

    #[test]
    fn replay_gives_the_same_transcript_and_root() {
        let script = "card 4000000000000002 800.00\n\
                      card 4000000000000010 800.00\n\
                      faults 150 150\n\
                      authorise Kiwi_Cafe 4000000000000002 100.00\n\
                      authorise Bay_Hardware 4000000000000010 250.00\n\
                      advance 3\n\
                      capture 1 100.00\n\
                      refund 1 20.00 7\n\
                      settle\n\
                      report\n";
        let first = run(&mut fresh(42), script).unwrap();
        let second = run(&mut fresh(42), script).unwrap();
        assert_eq!(first, second);
        let other_seed = run(&mut fresh(43), script).unwrap();
        assert_ne!(first.lines().last(), other_seed.lines().last(), "different seeds should differ");
    }

    #[test]
    fn route_and_fault_commands_validate_their_input() {
        let mut sim = fresh(1);
        assert!(run(&mut sim, "route primary sideways\n").is_err());
        assert!(run(&mut sim, "route backup up\n").is_err());
        assert!(run(&mut sim, "faults 1001 0\n").is_err());
        assert!(run(&mut sim, "authorise only_two_args 4000000000000002\n").is_err());
    }
}
