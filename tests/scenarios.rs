//! Lifecycle, contract, failure-mode and invariant tests for the simulated network.

use tpt_math_money::{Currency, Decimal, Money};
use tpt_mnemosyne_core::{MemoryLog, KIND_DECISION, KIND_NOTE, KIND_REVOCATION};
use tpt_payments_sim::contracts::Policy;
use tpt_payments_sim::money::{nzd, zero};
use tpt_payments_sim::network::{Fate, Faults, Rng};
use tpt_payments_sim::{default_policy, SimError, Simulation, TxnState, AUTH_EXPIRY_TICKS, TICKS_PER_DAY};

const PAN: &str = "4000000000000002";
const MERCHANT: &str = "Kiwi Cafe";

fn no_faults() -> Faults {
    Faults::default()
}

fn sim_with(seed: u64, faults: Faults, policy: Policy) -> Simulation {
    let mut s = Simulation::new(seed, faults, policy);
    s.issuer_mut().add_account(PAN, nzd("5000"));
    s
}

fn sim() -> Simulation {
    sim_with(1, no_faults(), default_policy())
}

fn available(s: &Simulation) -> Money {
    *s.issuer().available(PAN).expect("account exists")
}

fn assert_money(actual: &Money, expected: &str) {
    assert_eq!(actual, &nzd(expected), "expected {expected}, got {actual}");
}

fn all_faults(request: u32, response: u32) -> Faults {
    Faults {
        drop_request_permille: request,
        drop_response_permille: response,
    }
}

fn outgoing(s: &Simulation) -> Money {
    // Sum of holds, posted and refunded per card: the conservation check.
    let mut holds = zero();
    for h in s.issuer().holds().values().filter(|h| h.pan == PAN) {
        holds = holds.checked_add(&h.amount).unwrap();
    }
    let mut posted = zero();
    for (stan, amount) in s.issuer().posted() {
        if s.txn(*stan).map(|t| t.pan == PAN).unwrap_or(false) {
            posted = posted.checked_add(amount).unwrap();
        }
    }
    let mut refunded = zero();
    for (stan, amount) in s.issuer().refunded() {
        if s.txn(*stan).map(|t| t.pan == PAN).unwrap_or(false) {
            refunded = refunded.checked_add(amount).unwrap();
        }
    }
    holds
        .checked_add(&posted)
        .unwrap()
        .checked_sub(&refunded)
        .unwrap()
}

fn assert_conserved(s: &Simulation, initial: &str) {
    let total = available(s).checked_add(&outgoing(s)).unwrap();
    assert_eq!(total, nzd(initial), "money was created or destroyed");
}

// ---- Happy path ----

#[test]
fn authorise_capture_refund_and_settle() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    assert_eq!(s.txn(stan).unwrap().state, TxnState::Authorised);
    assert_money(&available(&s), "4900");

    assert_eq!(s.capture(stan, nzd("80")).unwrap(), TxnState::Captured);
    assert_money(&available(&s), "4920"); // unused hold released

    s.refund(stan, nzd("30"), 1).unwrap();
    assert_money(&available(&s), "4950");

    let report = s.settle().unwrap();
    assert_eq!(report.matched, 1);
    assert!(report.discrepancies.is_empty());
    assert_eq!(report.merchant_net[MERCHANT], nzd("50"));
    assert_conserved(&s, "5000");
}

// ---- Contract negative tests: each blocked action is recorded and changes no money ----

#[test]
fn per_transaction_limit_c1_blocks_and_is_recorded() {
    let mut policy = default_policy();
    policy.per_txn_limit = nzd("300");
    let mut s = sim_with(1, no_faults(), policy);
    let stan = s.authorise(MERCHANT, PAN, nzd("400")).unwrap();
    assert_eq!(s.txn(stan).unwrap().state, TxnState::Blocked("C1 per-transaction limit"));
    assert_money(&available(&s), "5000");
    assert!(s.log().entries().iter().any(|e| e.kind == KIND_DECISION
        && String::from_utf8_lossy(&e.payload).contains("C1 per-transaction limit")));
}

#[test]
fn merchant_daily_limit_c2_blocks_and_resets_next_day() {
    let mut policy = default_policy();
    policy.merchant_daily_limit = nzd("150");
    let mut s = sim_with(1, no_faults(), policy);
    let first = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    assert_eq!(s.txn(first).unwrap().state, TxnState::Authorised);
    let second = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    assert_eq!(s.txn(second).unwrap().state, TxnState::Blocked("C2 merchant daily limit"));
    // A different merchant has its own limit.
    let other = s.authorise("Bay Hardware", PAN, nzd("100")).unwrap();
    assert_eq!(s.txn(other).unwrap().state, TxnState::Authorised);
    // The next day, the first merchant's limit resets.
    s.advance(TICKS_PER_DAY);
    let third = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    assert_eq!(s.txn(third).unwrap().state, TxnState::Authorised);
}

#[test]
fn currency_c4_blocks_unlisted_currency() {
    let mut s = sim();
    let usd = Money::new(Decimal::parse("20").unwrap(), Currency::new("USD").unwrap());
    let stan = s.authorise(MERCHANT, PAN, usd).unwrap();
    assert_eq!(s.txn(stan).unwrap().state, TxnState::Blocked("C4 currency not allowed"));
}

#[test]
fn capture_above_authorisation_c6_is_refused_and_state_is_unchanged() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    let err = s.capture(stan, nzd("100.01")).unwrap_err();
    assert_eq!(err, SimError::ContractBlocked("C6 capture exceeds authorisation"));
    assert_eq!(s.txn(stan).unwrap().state, TxnState::Authorised);
    assert_money(&available(&s), "4900");
}

#[test]
fn refund_above_captured_c5_is_refused() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.capture(stan, nzd("60")).unwrap();
    s.refund(stan, nzd("40"), 1).unwrap();
    let err = s.refund(stan, nzd("20.01"), 2).unwrap_err();
    assert_eq!(err, SimError::ContractBlocked("C5 refund exceeds captured amount"));
    // 100 held, 60 captured (40 released), then 40 refunded: 4940 + 40 = 4980.
    assert_money(&available(&s), "4980");
    assert_conserved(&s, "5000");
}

#[test]
fn route_failover_uses_backup_and_min_score_blocks_it_c3() {
    let mut s = sim();
    s.set_primary_route_up(false);
    let stan = s.authorise(MERCHANT, PAN, nzd("10")).unwrap();
    assert_eq!(s.txn(stan).unwrap().state, TxnState::Authorised, "backup at 60 >= 50");

    let mut policy = default_policy();
    policy.min_route_score = 70;
    let mut strict = sim_with(1, no_faults(), policy);
    strict.set_primary_route_up(false);
    let stan = strict.authorise(MERCHANT, PAN, nzd("10")).unwrap();
    assert_eq!(strict.txn(stan).unwrap().state, TxnState::Blocked("C3 route score below minimum"));
}

#[test]
fn issuer_decline_leaves_no_hold() {
    let mut poor = Simulation::new(1, no_faults(), default_policy());
    poor.issuer_mut().add_account(PAN, nzd("100"));
    let stan = poor.authorise(MERCHANT, PAN, nzd("200")).unwrap();
    assert_eq!(poor.txn(stan).unwrap().state, TxnState::Declined("insufficient funds"));
    assert!(poor.issuer().holds().is_empty());
    assert_money(&available(&poor), "100");
}


#[test]
fn expired_authorisation_is_released_by_the_issuer() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.advance(AUTH_EXPIRY_TICKS + 1);
    assert_eq!(s.capture(stan, nzd("100")).unwrap(), TxnState::Expired);
    assert_money(&available(&s), "5000");
    assert_conserved(&s, "5000");
}

#[test]
fn revoked_capability_refuses_new_authorisations() {
    let mut s = sim();
    for _ in 0..3 {
        let stan = s.authorise(MERCHANT, PAN, nzd("600")).unwrap();
        assert_eq!(s.txn(stan).unwrap().state, TxnState::Blocked("CAP grant exceeded"));
    }
    assert!(s.capability().is_revoked());
    assert_eq!(s.authorise(MERCHANT, PAN, nzd("10")).unwrap_err(), SimError::CapabilityRevoked);
    assert!(s.log().entries().iter().any(|e| e.kind == KIND_REVOCATION));
}

// ---- Failure modes: timeouts never leave a hold or a capture unrecorded ----

#[test]
fn lost_request_and_lost_reversal_end_in_needs_review_with_no_hold() {
    let mut s = sim();
    s.set_faults(all_faults(1000, 0));
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    assert_eq!(
        s.txn(stan).unwrap().state,
        TxnState::NeedsReview("authorisation timed out; reversal unconfirmed")
    );
    assert!(s.issuer().holds().is_empty());
    assert_money(&available(&s), "5000");
}

#[test]
fn lost_auth_response_is_reversed_and_the_hold_is_released() {
    let mut s = sim();
    // The issuer places the hold, but the reply is lost. The reversal reaches the
    // issuer, which releases the hold, but its reply is also lost.
    s.set_faults(all_faults(0, 1000));
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    assert!(matches!(s.txn(stan).unwrap().state, TxnState::NeedsReview(_)));
    assert!(s.issuer().holds().is_empty(), "no hold may survive a timed-out authorisation");
    assert_money(&available(&s), "5000");
}

#[test]
fn lost_capture_response_leaves_a_settlement_discrepancy_that_is_detected() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.set_faults(all_faults(0, 1000));
    assert_eq!(
        s.capture(stan, nzd("100")).unwrap(),
        TxnState::NeedsReview("capture timed out")
    );
    s.set_faults(no_faults());
    let report = s.settle().unwrap();
    assert_eq!(report.discrepancies.len(), 1);
    let d = &report.discrepancies[0];
    assert_eq!(d.stan, stan);
    assert_eq!(d.acquirer, None, "the acquirer never confirmed the capture");
    assert_eq!(d.issuer, Some(nzd("100")), "the issuer did post it");
}

#[test]
fn refund_retry_with_the_same_reference_is_applied_once() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.capture(stan, nzd("100")).unwrap();

    s.set_faults(all_faults(0, 1000));
    let err = s.refund(stan, nzd("40"), 77).unwrap_err();
    assert_eq!(err, SimError::Unconfirmed { reference: 77 });

    s.set_faults(no_faults());
    s.refund(stan, nzd("40"), 77).unwrap(); // the retry
    s.refund(stan, nzd("40"), 77).unwrap(); // a second retry is a no-op
    assert_money(&available(&s), "4940");
    assert_eq!(s.txn(stan).unwrap().refunded, nzd("40"));
    assert_eq!(s.settle().unwrap().matched, 1);
    assert_conserved(&s, "5000");
}

#[test]
fn unknown_transaction_and_wrong_state_are_errors() {
    let mut s = sim();
    assert_eq!(s.capture(999, nzd("1")).unwrap_err(), SimError::UnknownTxn(999));
    let stan = s.authorise(MERCHANT, PAN, nzd("10")).unwrap();
    s.capture(stan, nzd("10")).unwrap();
    assert!(matches!(
        s.capture(stan, nzd("10")),
        Err(SimError::InvalidState(_))
    ));
    assert!(matches!(
        s.refund(stan + 100, nzd("1"), 5),
        Err(SimError::UnknownTxn(_))
    ));
}

// ---- Invariants under random faults ----

#[test]
fn money_is_conserved_under_random_faults() {
    for seed in 1..=20u64 {
        let faults = all_faults(60, 60);
        let mut s = sim_with(seed, faults, default_policy());
        let mut rng = Rng::new(seed * 7919);
        let mut stans = Vec::new();
        let mut reference = 1u64;
        for _ in 0..150 {
            s.advance(rng.below(5));
            s.set_primary_route_up(rng.below(4) != 0);
            let amount = nzd(&format!("{}.{:02}", 1 + rng.below(400), rng.below(100)));
            if let Ok(stan) = s.authorise(MERCHANT, PAN, amount) {
                stans.push(stan);
            }
            if let Some(&stan) = stans.get(rng.below(stans.len().max(1) as u64) as usize) {
                let action = rng.below(3);
                let _ = match action {
                    0 => s.capture(stan, nzd("50")).map(|_| ()),
                    1 => {
                        reference += 1;
                        let amt = nzd(&format!("{}.00", 1 + rng.below(30)));
                        s.refund(stan, amt, reference)
                    }
                    _ => Ok(()),
                };
            }
            assert_conserved(&s, "5000");
        }
        // Heal the network and check the books agree for every captured transaction.
        s.set_faults(no_faults());
        let report = s.settle().unwrap();
        for d in &report.discrepancies {
            // Only lost capture replies may disagree, and only where the issuer posted.
            assert!(d.issuer.is_some(), "seed {seed}: acquirer-only capture {d:?}");
        }
    }
}

#[test]
fn audit_log_is_append_only_and_every_entry_is_provable() {
    let mut s = sim_with(3, all_faults(100, 100), default_policy());
    for i in 0..30u64 {
        let _ = s.authorise(MERCHANT, PAN, nzd(&format!("{}.00", 10 + i)));
    }
    let log: &MemoryLog = s.log();
    let root = log.root();
    for i in 0..log.len() {
        let proof = log.prove_inclusion(i).unwrap();
        assert!(MemoryLog::verify_entry(
            log.get(i).unwrap(),
            i as u64,
            log.len() as u64,
            &proof,
            &root
        ));
    }
    // Decisions are verified; issuer outcomes are facts reported by the network and are not.
    for e in log.entries() {
        match e.kind {
            KIND_NOTE => assert!(!e.is_verified()),
            KIND_DECISION | KIND_REVOCATION => assert!(e.is_verified()),
            _ => panic!("unexpected kind {}", e.kind),
        }
    }
}

#[test]
fn same_seed_gives_the_same_run() {
    let run = |seed: u64| {
        let mut s = sim_with(seed, all_faults(80, 80), default_policy());
        for i in 0..40u64 {
            let _ = s.authorise(MERCHANT, PAN, nzd(&format!("{}.50", 5 + i)));
        }
        (s.log().root(), s.net_stats(), s.txns().count())
    };
    assert_eq!(run(9), run(9));
    assert_ne!(run(9).0, run(10).0, "different seeds should differ");
}

#[test]
fn zero_amount_is_authorised_without_moving_money() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, zero()).unwrap();
    assert_eq!(s.txn(stan).unwrap().state, TxnState::Authorised);
    assert_money(&available(&s), "5000");
}

// ---- Boundaries ----

#[test]
fn per_transaction_limit_boundary_equal_is_allowed() {
    let mut policy = default_policy();
    policy.per_txn_limit = nzd("300");
    let mut s = sim_with(1, no_faults(), policy);
    let at = s.authorise(MERCHANT, PAN, nzd("300")).unwrap();
    assert_eq!(s.txn(at).unwrap().state, TxnState::Authorised, "300.00 equals the limit");
    let over = s.authorise(MERCHANT, PAN, nzd("300.01")).unwrap();
    assert_eq!(s.txn(over).unwrap().state, TxnState::Blocked("C1 per-transaction limit"));
}

#[test]
fn daily_limit_boundary_projected_total_equal_to_limit_is_allowed() {
    let mut policy = default_policy();
    policy.merchant_daily_limit = nzd("150");
    let mut s = sim_with(1, no_faults(), policy);
    let a = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    let b = s.authorise(MERCHANT, PAN, nzd("50")).unwrap();
    assert_eq!(s.txn(a).unwrap().state, TxnState::Authorised);
    assert_eq!(s.txn(b).unwrap().state, TxnState::Authorised, "150.00 equals the limit");
    let c = s.authorise(MERCHANT, PAN, nzd("0.01")).unwrap();
    assert_eq!(s.txn(c).unwrap().state, TxnState::Blocked("C2 merchant daily limit"));
}

#[test]
fn expiry_boundary_exactly_at_the_limit_still_captures() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.advance(AUTH_EXPIRY_TICKS);
    assert_eq!(s.capture(stan, nzd("100")).unwrap(), TxnState::Captured);
    assert_conserved(&s, "5000");
}

// ---- Retries and refund guards ----

#[test]
fn capture_retry_after_a_lost_response_is_applied_once() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.script_network([Fate::DropResponse, Fate::Ok]);
    assert_eq!(s.capture(stan, nzd("80")).unwrap(), TxnState::Captured);
    assert_money(&available(&s), "4920");
    assert_eq!(s.issuer().posted()[&stan], nzd("80"));
    assert!(s.settle().unwrap().discrepancies.is_empty());
    assert_conserved(&s, "5000");
}

#[test]
fn refund_with_a_new_reference_is_refused_while_one_is_unconfirmed() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.capture(stan, nzd("100")).unwrap();
    s.set_faults(all_faults(0, 1000));
    assert_eq!(s.refund(stan, nzd("40"), 3), Err(SimError::Unconfirmed { reference: 3 }));
    s.set_faults(no_faults());
    assert_eq!(
        s.refund(stan, nzd("10"), 4),
        Err(SimError::RefundPending { stan, reference: 3 })
    );
    s.refund(stan, nzd("40"), 3).unwrap();
    s.refund(stan, nzd("10"), 4).unwrap();
    assert_money(&available(&s), "4950");
}

#[test]
fn reference_reused_for_a_different_refund_is_refused() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.capture(stan, nzd("100")).unwrap();
    s.refund(stan, nzd("40"), 5).unwrap();
    assert_eq!(
        s.refund(stan, nzd("30"), 5),
        Err(SimError::InvalidState("reference already used for a different refund"))
    );
    assert_money(&available(&s), "4940");
}

#[test]
fn settlement_finds_a_refund_the_issuer_posted_but_the_acquirer_did_not_record() {
    let mut s = sim();
    let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
    s.capture(stan, nzd("100")).unwrap();
    s.set_faults(all_faults(0, 1000));
    assert_eq!(s.refund(stan, nzd("40"), 3), Err(SimError::Unconfirmed { reference: 3 }));
    s.set_faults(no_faults());

    let report = s.settle().unwrap();
    assert_eq!(report.discrepancies.len(), 1);
    assert_eq!(report.discrepancies[0].acquirer, Some(nzd("100")));
    assert_eq!(report.discrepancies[0].issuer, Some(nzd("60")));

    // The retry with the same reference is a no-op at the issuer and clears the discrepancy.
    s.refund(stan, nzd("40"), 3).unwrap();
    let healed = s.settle().unwrap();
    assert!(healed.discrepancies.is_empty());
    assert_eq!(healed.matched, 1);
    assert_conserved(&s, "5000");
}

// ---- Field checks ----

#[test]
fn malformed_pan_is_refused_with_a_typed_error_and_no_money_moves() {
    let mut s = sim();
    let err = s.authorise(MERCHANT, "4000000000000001", nzd("10")).unwrap_err();
    assert_eq!(err, SimError::Malformed("PAN fails the Luhn check"));
    assert!(s.txns().next().is_none(), "no transaction is recorded");
    assert_money(&available(&s), "5000");
    assert_eq!(s.capability().violations(), 0, "a malformed request does not count against the grant");
    assert!(s.log().entries().iter().any(|e| e.kind == KIND_DECISION
        && String::from_utf8_lossy(&e.payload).contains("refused: malformed")));
}

#[test]
fn amount_with_more_than_two_decimal_places_is_refused() {
    let mut s = sim();
    let err = s.authorise(MERCHANT, PAN, nzd("10.005")).unwrap_err();
    assert_eq!(err, SimError::Malformed("amount has more than two decimal places"));
}
