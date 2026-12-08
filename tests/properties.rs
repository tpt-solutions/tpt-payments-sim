//! Property tests. Random operation sequences, generated from a seed, are run against the
//! simulation. After every operation the invariants I1 to I7 from spec.txt are checked.
//! The generator is the simulator's own seeded RNG, so no dependency is added and every
//! failure can be replayed from its seed.

use std::collections::BTreeSet;

use tpt_math_money::Money;
use tpt_mnemosyne_core::{KIND_DECISION, KIND_NOTE, KIND_REVOCATION};
use tpt_payments_sim::money::nzd;
use tpt_payments_sim::network::{Faults, Rng};
use tpt_payments_sim::{default_policy, SimError, Simulation, TxnState, AUTH_EXPIRY_TICKS};

/// Cards and opening balances. The third card is poor, so the issuer declines some requests.
const CARDS: [(&str, &str); 3] = [
    ("4000000000000002", "5000"),
    ("4000000000000010", "5000"),
    ("4000000000000028", "200"),
];
const PANS: [&str; 3] = ["4000000000000002", "4000000000000010", "4000000000000028"];
const INVALID_PAN: &str = "4000000000000001"; // fails the Luhn check
const MERCHANTS: [&str; 3] = ["Kiwi Cafe", "Bay Hardware", "Ridge Fuel"];
const OPERATIONS: u64 = 120;
/// Sum of the opening balances of all cards.
const OPENING_TOTAL: &str = "10200.00";
const SEEDS: u64 = 40;

fn cents(c: u64) -> Money {
    nzd(&format!("{}.{:02}", c / 100, c % 100))
}

fn fault_profile(rng: &mut Rng) -> Faults {
    let rate = [0, 200, 400, 600][rng.below(4) as usize];
    Faults {
        drop_request_permille: rate,
        drop_response_permille: rate,
    }
}

fn new_sim(seed: u64) -> Simulation {
    let mut s = Simulation::new(seed, Faults::default(), default_policy());
    for (pan, balance) in CARDS {
        s.issuer_mut().add_account(pan, nzd(balance));
    }
    s
}

/// Sum of available, holds, posted and refunded across all cards. I1 says the total
/// never changes from the sum of the opening balances.
fn total_money(s: &Simulation) -> Money {
    let mut total = nzd("0");
    for pan in PANS {
        total = total.checked_add(s.issuer().available(pan).unwrap()).unwrap();
    }
    for h in s.issuer().holds().values() {
        total = total.checked_add(&h.amount).unwrap();
    }
    for amount in s.issuer().posted().values() {
        total = total.checked_add(amount).unwrap();
    }
    for amount in s.issuer().refunded().values() {
        total = total.checked_sub(amount).unwrap();
    }
    total
}

/// Checks the state-based invariants after an operation.
fn check_state(s: &Simulation, seed: u64, step: u64) {
    let context = format!("seed {seed} step {step}");
    assert_eq!(total_money(s), nzd(OPENING_TOTAL), "I1 {context}");

    for t in s.txns() {
        // I7: a capture never exceeds the authorisation, and a refund never exceeds the capture.
        if let Some(captured) = t.captured {
            assert!(
                matches!(
                    t.authorised.amount().partial_cmp(&captured.amount()),
                    Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                ),
                "I7 capture above authorisation, stan {} {context}",
                t.stan
            );
            assert!(
                matches!(
                    captured.amount().partial_cmp(&t.refunded.amount()),
                    Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
                ),
                "I7 refund above capture, stan {} {context}",
                t.stan
            );
        }
        // I3 and I4: a transaction that ended without money moving has no hold.
        let holds = s.issuer().holds().contains_key(&t.stan);
        match &t.state {
            TxnState::Blocked(_) | TxnState::Declined(_) | TxnState::Reversed(_) => {
                assert!(!holds, "I3/I4 hold left for {:?}, stan {} {context}", t.state, t.stan);
            }
            TxnState::Captured | TxnState::Expired => {
                assert!(!holds, "hold left after {:?}, stan {} {context}", t.state, t.stan);
            }
            TxnState::Authorised | TxnState::NeedsReview(_) => {}
        }
    }
}

fn state_name(state: &TxnState) -> &'static str {
    match state {
        TxnState::Authorised => "Authorised",
        TxnState::Declined(_) => "Declined",
        TxnState::Blocked(_) => "Blocked",
        TxnState::Reversed(_) => "Reversed",
        TxnState::Captured => "Captured",
        TxnState::Expired => "Expired",
        TxnState::NeedsReview(_) => "NeedsReview",
    }
}

/// Runs one seeded sequence. Returns the audit root, for I6, and the states reached,
/// so the test can show the random runs are not vacuous.
fn run(seed: u64) -> ([u8; 32], BTreeSet<&'static str>) {
    let mut s = new_sim(seed);
    let mut rng = Rng::new(seed.wrapping_mul(0x51ED_270B));
    let mut authorised: Vec<u64> = Vec::new();
    let mut last_reference: Option<u64> = None;
    let mut next_reference = 1u64;

    for step in 0..OPERATIONS {
        let before = s.log().len();
        match rng.below(100) {
            0..=34 => {
                // Authorisation: mostly valid, sometimes a bad PAN, a foreign currency or a large amount.
                let pan = match rng.below(20) {
                    0 => INVALID_PAN,
                    _ => PANS[rng.below(PANS.len() as u64) as usize],
                };
                let merchant = MERCHANTS[rng.below(MERCHANTS.len() as u64) as usize];
                let amount = match rng.below(20) {
                    0 => cents(rng.below(100_000)),
                    _ => cents(rng.below(140_000)),
                };
                let result = if rng.below(20) == 0 {
                    let usd = tpt_math_money::Money::new(
                        tpt_math_money::Decimal::parse("20").unwrap(),
                        tpt_math_money::Currency::new("USD").unwrap(),
                    );
                    s.authorise(merchant, pan, usd)
                } else {
                    s.authorise(merchant, pan, amount)
                };
                if let Ok(stan) = result {
                    authorised.push(stan);
                }
                // I5: every authorisation attempt, including a refused one, is recorded.
                assert!(s.log().len() > before, "I5 no record for authorise, step {step}");
            }
            35..=54 if !authorised.is_empty() => {
                let stan = authorised[rng.below(authorised.len() as u64) as usize];
                let _ = s.capture(stan, cents(rng.below(150_000)));
            }
            55..=74 if !authorised.is_empty() => {
                let stan = authorised[rng.below(authorised.len() as u64) as usize];
                let reference = if rng.below(10) == 0 {
                    last_reference.unwrap_or(next_reference)
                } else {
                    next_reference += 1;
                    next_reference
                };
                let amount = cents(1 + rng.below(50_000));
                let result = s.refund(stan, amount, reference);
                if result.is_ok() || matches!(result, Err(SimError::Unconfirmed { .. })) {
                    last_reference = Some(reference);
                }
                // I2: a repeated refund with the same reference and amount changes nothing.
                if result.is_ok() {
                    let books = total_money(&s);
                    let refunded = s.txn(stan).unwrap().refunded;
                    s.refund(stan, amount, reference).unwrap();
                    assert_eq!(total_money(&s), books, "I2 refund repeated, step {step}");
                    assert_eq!(s.txn(stan).unwrap().refunded, refunded, "I2, step {step}");
                }
            }
            75..=84 => s.advance(rng.below(AUTH_EXPIRY_TICKS / 2)),
            85..=91 => s.set_primary_route_up(rng.below(3) != 0),
            92..=96 => s.set_faults(fault_profile(&mut rng)),
            _ => {
                // Idempotence of capture: a second capture of a captured transaction is refused
                // and moves no money.
                if let Some(&stan) = authorised.last() {
                    if s.txn(stan).map(|t| t.state == TxnState::Captured).unwrap_or(false) {
                        let books = total_money(&s);
                        assert!(s.capture(stan, nzd("1.00")).is_err());
                        assert_eq!(total_money(&s), books, "I2 capture repeated, step {step}");
                    }
                }
            }
        }
        check_state(&s, seed, step);
    }

    // I5 and decision kinds: decisions and revocations are verified; issuer notes are not.
    for e in s.log().entries() {
        match e.kind {
            KIND_NOTE => assert!(!e.is_verified()),
            KIND_DECISION | KIND_REVOCATION => assert!(e.is_verified()),
            other => panic!("unexpected kind {other}"),
        }
    }
    let states = s.txns().map(|t| state_name(&t.state)).collect();
    (s.log().root(), states)
}

#[test]
fn random_operation_sequences_keep_the_invariants_and_reach_every_state() {
    let mut reached = BTreeSet::new();
    for seed in 1..=SEEDS {
        reached.extend(run(seed).1);
    }
    let all = [
        "Authorised",
        "Declined",
        "Blocked",
        "Reversed",
        "Captured",
        "Expired",
        "NeedsReview",
    ];
    for name in all {
        assert!(reached.contains(name), "no seed reached {name}; the property is vacuous");
    }
}

#[test]
fn random_sequences_are_deterministic_per_seed() {
    // I6: same seed, same operations, same audit root.
    for seed in [3u64, 17, 29] {
        assert_eq!(run(seed).0, run(seed).0, "seed {seed}");
    }
}
