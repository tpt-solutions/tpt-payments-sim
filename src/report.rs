//! Report generator. Reads an audit log and says what happened to each transaction,
//! and which contract or capability rule stopped each refused action.
//!
//! The report reads only the log, so it works on a log written by a previous run,
//! reopened from a file store. Payloads follow the formats written by [`crate::Simulation`]:
//! decisions are `stan=S label=L outcome=O`, notes are `stan=S text`, and revocations
//! carry no trace number.

use std::collections::BTreeMap;
use std::fmt::Write;

use tpt_mnemosyne_core::{MemoryLog, KIND_DECISION, KIND_NOTE, KIND_REVOCATION};

/// One audit entry, read back from its payload.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Event {
    /// A contract or routing decision. `verified` is true for every decision.
    Decision { tick: u64, label: String, outcome: String },
    /// An issuer outcome or other note.
    Note { tick: u64, text: String },
    /// The routing capability was revoked.
    Revocation { tick: u64 },
}

/// Parses the log into events for each trace number, plus the revocations.
/// Entries of an unknown kind or with a malformed payload are skipped.
pub fn parse(log: &MemoryLog) -> (BTreeMap<u64, Vec<Event>>, Vec<Event>) {
    let mut by_stan: BTreeMap<u64, Vec<Event>> = BTreeMap::new();
    let mut revocations = Vec::new();
    for entry in log.entries() {
        let tick = entry.timestamp;
        let text = String::from_utf8_lossy(&entry.payload);
        match entry.kind {
            KIND_DECISION => {
                if let Some((stan, label, outcome)) = parse_decision(&text) {
                    by_stan
                        .entry(stan)
                        .or_default()
                        .push(Event::Decision { tick, label, outcome });
                }
            }
            KIND_NOTE => {
                if let Some((stan, rest)) = parse_stan_prefix(&text) {
                    by_stan
                        .entry(stan)
                        .or_default()
                        .push(Event::Note { tick, text: rest.to_string() });
                }
            }
            KIND_REVOCATION => revocations.push(Event::Revocation { tick }),
            _ => {}
        }
    }
    (by_stan, revocations)
}

fn parse_stan_prefix(text: &str) -> Option<(u64, &str)> {
    let rest = text.strip_prefix("stan=")?;
    let (stan, rest) = rest.split_once(' ')?;
    Some((stan.parse().ok()?, rest))
}

fn parse_decision(text: &str) -> Option<(u64, String, String)> {
    let (stan, rest) = parse_stan_prefix(text)?;
    let rest = rest.strip_prefix("label=")?;
    let (label, outcome) = rest.rsplit_once(" outcome=")?;
    Some((stan, label.to_string(), outcome.to_string()))
}

/// Whether a decision refused or blocked the action, rather than allowing it.
fn is_refusal(outcome: &str) -> bool {
    outcome.starts_with("blocked") || outcome.starts_with("refused")
}

/// Renders the report as text: each transaction's lifecycle, every refusal with its
/// rule, and every capability revocation.
pub fn render(log: &MemoryLog) -> String {
    let (by_stan, revocations) = parse(log);
    let mut out = String::new();
    let _ = writeln!(out, "Audit report: {} entries, {} transactions", log.len(), by_stan.len());

    let _ = writeln!(out, "\nTransactions");
    for (stan, events) in &by_stan {
        let _ = writeln!(out, "  stan {stan}");
        for event in events {
            match event {
                Event::Decision { tick, label, outcome } => {
                    let _ = writeln!(out, "    t{tick:<6} decision  {label}: {outcome}");
                }
                Event::Note { tick, text } => {
                    let _ = writeln!(out, "    t{tick:<6} note      {text}");
                }
                Event::Revocation { .. } => {}
            }
        }
    }

    let _ = writeln!(out, "\nBlocked before reaching the issuer");
    let mut refusals = 0usize;
    for (stan, events) in &by_stan {
        for event in events {
            if let Event::Decision { tick, label, outcome } = event {
                if is_refusal(outcome) {
                    refusals += 1;
                    let _ = writeln!(out, "  stan {stan:<4} t{tick:<6} {label} ({outcome})");
                }
            }
        }
    }
    if refusals == 0 {
        let _ = writeln!(out, "  none");
    }

    let _ = writeln!(out, "\nCapability revocations: {}", revocations.len());
    for event in &revocations {
        if let Event::Revocation { tick } = event {
            let _ = writeln!(out, "  t{tick}");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use tpt_mnemosyne_core::{AgentId, MemoryEntry, SessionId};

    fn entry(tick: u64, kind: u16, payload: &str) -> MemoryEntry {
        MemoryEntry::new(tick, AgentId([0; 32]), SessionId([0; 16]), kind, payload.as_bytes().to_vec())
    }

    #[test]
    fn parses_decisions_notes_and_revocations() {
        let mut log = MemoryLog::new();
        log.append(entry(1, KIND_DECISION, "stan=3 label=C1 per-transaction limit outcome=blocked"));
        log.append(entry(2, KIND_DECISION, "stan=4 label=SCHEME-A outcome=allowed"));
        log.append(entry(2, KIND_NOTE, "stan=4 issuer approved"));
        log.append(entry(5, KIND_REVOCATION, "routing capability revoked"));

        let (by_stan, revocations) = parse(&log);
        assert_eq!(
            by_stan[&3],
            vec![Event::Decision {
                tick: 1,
                label: "C1 per-transaction limit".into(),
                outcome: "blocked".into(),
            }]
        );
        assert_eq!(by_stan[&4].len(), 2);
        assert_eq!(revocations, vec![Event::Revocation { tick: 5 }]);
    }

    #[test]
    fn render_lists_refusals_with_their_rule() {
        let mut log = MemoryLog::new();
        log.append(entry(1, KIND_DECISION, "stan=7 label=C2 merchant daily limit outcome=blocked"));
        log.append(entry(1, KIND_DECISION, "stan=8 label=CAP capability outcome=refused: revoked"));
        let text = render(&log);
        assert!(text.contains("stan 7    t1      C2 merchant daily limit (blocked)"), "{text}");
        assert!(text.contains("CAP capability (refused: revoked)"), "{text}");
        assert!(text.contains("Capability revocations: 0"));
    }

    #[test]
    fn malformed_payloads_are_skipped() {
        let mut log = MemoryLog::new();
        log.append(entry(1, KIND_DECISION, "not a decision"));
        log.append(entry(1, KIND_NOTE, "no stan here"));
        let (by_stan, revocations) = parse(&log);
        assert!(by_stan.is_empty());
        assert!(revocations.is_empty());
        assert!(render(&log).contains("Blocked before reaching the issuer\n  none"));
    }
}
