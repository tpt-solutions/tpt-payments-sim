//! Exhaustive fault coverage. Each operation is run under every sequence of fates for
//! its attempts: delivered, request lost, or response lost. Each case must end in a
//! recorded state, with the books balanced and no hold the state does not allow.

use tpt_math_money::Money;
use tpt_payments_sim::contracts::Policy;
use tpt_payments_sim::money::nzd;
use tpt_payments_sim::network::{Faults, Fate};
use tpt_payments_sim::{default_policy, SimError, Simulation, TxnState, CONFIRM_ATTEMPTS};

const PAN: &str = "4000000000000002";
const MERCHANT: &str = "Kiwi Cafe";

const FATES: [Fate; 3] = [Fate::Ok, Fate::DropRequest, Fate::DropResponse];

/// Every sequence of `n` fates.
fn all_sequences(n: usize) -> Vec<Vec<Fate>> {
    let mut out = vec![Vec::new()];
    for _ in 0..n {
        out = out
            .into_iter()
            .flat_map(|prefix| {
                FATES.iter().map(move |f| {
                    let mut next = prefix.clone();
                    next.push(*f);
                    next
                })
            })
            .collect();
    }
    out
}

fn fresh(policy: Policy) -> Simulation {
    let mut s = Simulation::new(1, Faults::default(), policy);
    s.issuer_mut().add_account(PAN, nzd("5000"));
    s
}

/// Available funds plus holds plus posted minus refunded, across the card.
/// Conservation (I1) says this always equals the initial balance.
fn books(s: &Simulation) -> Money {
    let mut total = *s.issuer().available(PAN).expect("account exists");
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

#[test]
fn authorise_every_fate_sequence_ends_recorded_with_no_orphan_hold() {
    // One fate for the authorisation, then up to CONFIRM_ATTEMPTS fates for the reversal.
    assert_eq!(CONFIRM_ATTEMPTS, 3, "the enumeration below assumes three reversal attempts");
    for seq in all_sequences(1 + CONFIRM_ATTEMPTS as usize) {
        let auth = seq[0];
        let reversal = &seq[1..];
        let mut s = fresh(default_policy());
        s.script_network(seq.clone());
        let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
        let state = s.txn(stan).unwrap().state.clone();
        let holds_now = s.issuer().holds().contains_key(&stan);

        if auth == Fate::Ok {
            assert_eq!(state, TxnState::Authorised, "{seq:?}");
            assert!(holds_now, "{seq:?}");
        } else {
            // The issuer acted on the authorisation only if the request arrived.
            let hold_left = auth == Fate::DropResponse
                && !reversal.iter().any(|f| *f != Fate::DropRequest);
            let confirmed = reversal.contains(&Fate::Ok);
            let expected = if confirmed {
                TxnState::Reversed("authorisation timed out")
            } else {
                TxnState::NeedsReview("authorisation timed out; reversal unconfirmed")
            };
            assert_eq!(state, expected, "{seq:?}");
            assert_eq!(holds_now, hold_left, "hold state wrong for {seq:?}");
        }
        assert_eq!(books(&s), nzd("5000"), "conservation for {seq:?}");
    }
}

#[test]
fn capture_every_fate_sequence_keeps_the_books_agreeing() {
    for seq in all_sequences(CONFIRM_ATTEMPTS as usize) {
        let mut s = fresh(default_policy());
        let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
        s.script_network(seq.clone());
        let state = s.capture(stan, nzd("100")).unwrap();

        let delivered = seq.contains(&Fate::Ok);
        // The issuer acts on any attempt whose request arrives. Later attempts get the cached reply.
        let issuer_acted = seq.iter().any(|f| *f != Fate::DropRequest);
        if delivered {
            assert_eq!(state, TxnState::Captured, "{seq:?}");
        } else {
            assert_eq!(state, TxnState::NeedsReview("capture timed out"), "{seq:?}");
        }
        assert_eq!(s.issuer().posted().contains_key(&stan), issuer_acted, "{seq:?}");
        assert_eq!(s.issuer().holds().contains_key(&stan), !issuer_acted, "{seq:?}");
        assert_eq!(books(&s), nzd("5000"), "conservation for {seq:?}");

        // Settlement agrees for a delivered capture. An unconfirmed one that the issuer
        // posted is a discrepancy, and nothing else is.
        let report = s.settle().unwrap();
        if delivered {
            assert!(report.discrepancies.is_empty(), "{seq:?}");
        } else {
            assert_eq!(report.discrepancies.len(), usize::from(issuer_acted), "{seq:?}");
        }
    }
}

#[test]
fn refund_every_fate_sequence_is_applied_once_after_a_retry() {
    for seq in all_sequences(CONFIRM_ATTEMPTS as usize) {
        let mut s = fresh(default_policy());
        let stan = s.authorise(MERCHANT, PAN, nzd("100")).unwrap();
        s.capture(stan, nzd("100")).unwrap();
        s.script_network(seq.clone());

        let first = s.refund(stan, nzd("40"), 9);
        if seq.contains(&Fate::Ok) {
            assert_eq!(first, Ok(()), "{seq:?}");
            assert!(s.pending_refund(stan).is_none(), "{seq:?}");
        } else {
            assert_eq!(first, Err(SimError::Unconfirmed { reference: 9 }), "{seq:?}");
            assert_eq!(s.pending_refund(stan), Some(9), "{seq:?}");
            // While reference 9 is open, a second refund on this transaction is refused.
            assert_eq!(
                s.refund(stan, nzd("10"), 10),
                Err(SimError::RefundPending { stan, reference: 9 }),
                "{seq:?}"
            );
            // The retry with the same reference and amount settles it, applied once.
            s.refund(stan, nzd("40"), 9).unwrap();
            assert!(s.pending_refund(stan).is_none(), "{seq:?}");
        }
        assert_eq!(s.txn(stan).unwrap().refunded, nzd("40"), "{seq:?}");
        assert_eq!(s.issuer().refunded().get(&stan), Some(&nzd("40")), "{seq:?}");
        assert_eq!(books(&s), nzd("5000"), "conservation for {seq:?}");
        assert!(s.settle().unwrap().discrepancies.is_empty(), "{seq:?}");
    }
}
