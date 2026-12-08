//! Runs a seeded scenario on the simulated payment network, then writes the audit
//! log to a file, reopens it, and checks the root and an inclusion proof.
//!
//! Usage: `cargo run --bin demo -- [seed] [log-path]`

use std::collections::BTreeMap;

use tpt_math_money::{Decimal, Money, Rounding};
use tpt_mnemosyne_core::{MemoryLog, MemoryEntry};
use tpt_mnemosyne_store::FileStore;
use tpt_payments_sim::contracts::Policy;
use tpt_payments_sim::money::nzd;
use tpt_payments_sim::network::{Faults, Rng};
use tpt_payments_sim::{default_policy, Simulation, TxnState};

const TRANSACTIONS: u64 = 80;

fn cents(c: u64) -> Money {
    let s = format!("{}.{:02}", c / 100, c % 100);
    Money::new(
        Decimal::parse(&s).expect("formatted amount"),
        tpt_math_money::Currency::new("NZD").expect("NZD"),
    )
}

/// `pct` percent of `m`, rounded half-even to cents, and never zero.
fn portion(m: &Money, pct: u64) -> Money {
    let factor = Decimal::new(pct as i128, 2).expect("percentage fits");
    let part = m
        .checked_mul(&factor)
        .and_then(|x| x.round(2, Rounding::HalfEven))
        .expect("portion of a valid amount");
    if part.amount().is_zero() {
        cents(1)
    } else {
        part
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn state_label(s: &TxnState) -> String {
    match s {
        TxnState::Authorised => "Authorised".into(),
        TxnState::Declined(r) => format!("Declined ({r})"),
        TxnState::Blocked(r) => format!("Blocked ({r})"),
        TxnState::Reversed(r) => format!("Reversed ({r})"),
        TxnState::Captured => "Captured".into(),
        TxnState::Expired => "Expired".into(),
        TxnState::NeedsReview(r) => format!("NeedsReview ({r})"),
    }
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let seed: u64 = args.get(1).and_then(|s| s.parse().ok()).unwrap_or(42);
    let log_path = args.get(2).cloned().unwrap_or_else(|| {
        std::env::temp_dir()
            .join(format!("tpt-payments-sim-{seed}.mnemo"))
            .to_string_lossy()
            .into_owned()
    });

    let faults = Faults {
        drop_request_permille: 30,
        drop_response_permille: 30,
    };
    let policy: Policy = default_policy();
    let mut sim = Simulation::new(seed, faults, policy);

    // The audit log is written to the file as the run goes, not only at the end.
    let _ = std::fs::remove_file(&log_path);
    let (store, _) = FileStore::open(&log_path).expect("open log file");
    sim.attach_store(store).expect("attach log file");

    // Test PANs with valid Luhn check digits.
    let cards = [
        ("4000000000000002", "800.00"),
        ("4000000000000010", "1500.00"),
        ("4000000000000028", "300.00"),
        ("4000000000000036", "2500.00"),
    ];
    for (pan, bal) in cards {
        sim.issuer_mut().add_account(pan, nzd(bal));
    }
    let merchants = ["Kiwi Cafe", "Bay Hardware", "Ridge Fuel"];

    let mut rng = Rng::new(seed ^ 0xA5A5_5A5A);
    let mut stans = Vec::new();
    let mut refund_ref: u64 = 1;
    let mut errors: BTreeMap<String, u64> = BTreeMap::new();

    for i in 0..TRANSACTIONS {
        sim.advance(rng.below(8));
        // The primary route is down for a stretch, to exercise failover.
        sim.set_primary_route_up(!(30..45).contains(&i));

        let pan = cards[rng.below(cards.len() as u64) as usize].0;
        let merchant = merchants[rng.below(merchants.len() as u64) as usize];
        // Most requests are within the agent's 500.00 grant. About 2% are above it,
        // which is rare enough that the capability usually survives the run.
        let amount = if rng.below(100) < 2 {
            cents(50_001 + rng.below(70_000))
        } else {
            cents(500 + rng.below(45_000))
        };

        match sim.authorise(merchant, pan, amount) {
            Ok(stan) => stans.push(stan),
            Err(e) => *errors.entry(e.to_string()).or_default() += 1,
        }
    }

    // Capture most approved authorisations, then refund some of the captures.
    for stan in stans.clone() {
        let Some(txn) = sim.txn(stan).cloned() else { continue };
        if txn.state != TxnState::Authorised {
            continue;
        }
        if rng.below(100) < 75 {
            let pct = 50 + rng.below(51); // capture 50% to 100% of the hold
            let amount = portion(&txn.authorised, pct);
            if let Err(e) = sim.capture(stan, amount) {
                *errors.entry(e.to_string()).or_default() += 1;
            }
        }
    }
    for stan in stans.clone() {
        let Some(txn) = sim.txn(stan).cloned() else { continue };
        if txn.state != TxnState::Captured || rng.below(100) >= 30 {
            continue;
        }
        let captured = txn.captured.expect("captured state has an amount");
        let amount = portion(&captured, 10 + rng.below(91)); // refund 10% to 100%
        let reference = refund_ref;
        refund_ref += 1;
        if let Err(e) = sim.refund(stan, amount, reference) {
            *errors.entry(e.to_string()).or_default() += 1;
        }
    }

    // Report.
    println!("== tpt-payments-sim demo (seed {seed}) ==");
    let mut counts: BTreeMap<String, u64> = BTreeMap::new();
    for t in sim.txns() {
        let key = match &t.state {
            TxnState::Authorised => "Authorised".to_string(),
            TxnState::Declined(_) => "Declined".to_string(),
            TxnState::Blocked(r) => format!("Blocked: {r}"),
            TxnState::Reversed(_) => "Reversed".to_string(),
            TxnState::Captured => "Captured".to_string(),
            TxnState::Expired => "Expired".to_string(),
            TxnState::NeedsReview(_) => "NeedsReview".to_string(),
        };
        *counts.entry(key).or_default() += 1;
    }
    println!("\nTransactions by state:");
    for (k, v) in &counts {
        println!("  {v:>3}  {k}");
    }
    let review: Vec<_> = sim
        .txns()
        .filter(|t| matches!(t.state, TxnState::NeedsReview(_)))
        .map(|t| format!("    stan {}: {}", t.stan, state_label(&t.state)))
        .collect();
    if !review.is_empty() {
        println!("\nNeeds review:");
        for line in review {
            println!("{line}");
        }
    }

    println!("\nRouting capability: revoked={} violations={}", sim.capability().is_revoked(), sim.capability().violations());
    let stats = sim.net_stats();
    println!(
        "Network: {} exchanges, {} request drops, {} response drops",
        stats.exchanges, stats.request_drops, stats.response_drops
    );
    if !errors.is_empty() {
        println!("\nErrors returned to the caller:");
        for (k, v) in &errors {
            println!("  {v:>3}  {k}");
        }
    }

    match sim.settle() {
        Ok(report) => {
            println!("\nSettlement: {} matched, {} discrepancies", report.matched, report.discrepancies.len());
            for d in &report.discrepancies {
                println!(
                    "  stan {}: acquirer={} issuer={}",
                    d.stan,
                    d.acquirer.map(|m| m.to_string()).unwrap_or_else(|| "none".into()),
                    d.issuer.map(|m| m.to_string()).unwrap_or_else(|| "none".into())
                );
            }
            println!("Acquirer net per merchant:");
            for (m, net) in &report.merchant_net {
                println!("  {m}: {net}");
            }
        }
        Err(e) => println!("settlement failed: {e}"),
    }

    // Reopen the file the run wrote, and check it against the in-memory log.
    let log = sim.log();
    let root = log.root();
    let (store, report) = FileStore::open(&log_path).expect("reopen log file");
    let reopened: &MemoryLog = store.log();
    println!("\nAudit log: {} entries, root {}", log.len(), hex(&root));
    println!(
        "Reopened from {}: {} entries recovered, root {}",
        log_path,
        report.recovered,
        hex(&reopened.root())
    );
    assert_eq!(reopened.root(), root, "persisted root must match");

    let verified = reopened.verified_entries().count();
    println!("Verified entries (carry a proof reference): {verified}");

    let index = reopened.len() / 2;
    let proof = reopened.prove_inclusion(index).expect("index in range");
    let entry: &MemoryEntry = reopened.get(index).expect("index in range");
    let ok = MemoryLog::verify_entry(entry, index as u64, reopened.len() as u64, &proof, &reopened.root());
    println!(
        "Inclusion proof for entry {index} ({} sibling hashes): {}",
        proof.len(),
        if ok { "valid" } else { "INVALID" }
    );
    assert!(ok, "inclusion proof must verify");
}
