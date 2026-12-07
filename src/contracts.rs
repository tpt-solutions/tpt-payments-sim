//! Payments contracts. Each check returns Allow or Block with a label (C1, C2, ...)
//! that names the rule, so the audit log says which rule stopped an action.
//!
//! In the full stack these checks are formal contracts evaluated by `tpt-logic`
//! over QF_LRA constraints. Here they are plain code with the same inputs and
//! verdicts, so the routing and lifecycle logic can be tested now. The swap point is
//! [`check_auth`], [`check_capture`] and [`check_refund`].

use tpt_math_money::{Currency, Money, MoneyError};

use crate::money::{add, at_least, sub};

/// The outcome of a contract check.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    Allow,
    /// The action is blocked. The label names the contract.
    Block(&'static str),
}

/// Business limits for the acquirer.
#[derive(Clone, Debug)]
pub struct Policy {
    /// C1: largest single authorisation.
    pub per_txn_limit: Money,
    /// C2: largest total authorised per merchant per day.
    pub merchant_daily_limit: Money,
    /// C3: lowest acceptable route score.
    pub min_route_score: u32,
    /// C4: currencies the acquirer will process.
    pub allowed_currencies: Vec<Currency>,
}

/// Facts about one authorisation request, as the contracts see them.
#[derive(Clone, Copy, Debug)]
pub struct AuthFacts {
    pub amount: Money,
    /// Amount already authorised today for this merchant, before this request.
    pub merchant_day_total: Money,
    pub route_score: u32,
    pub currency: Currency,
}

/// Checks an authorisation against C1 to C4, in that order.
pub fn check_auth(policy: &Policy, facts: &AuthFacts) -> Result<Verdict, MoneyError> {
    if !policy.allowed_currencies.contains(&facts.currency) {
        return Ok(Verdict::Block("C4 currency not allowed"));
    }
    if !at_least(&policy.per_txn_limit, &facts.amount) {
        return Ok(Verdict::Block("C1 per-transaction limit"));
    }
    let projected = add(&facts.merchant_day_total, &facts.amount)?;
    if !at_least(&policy.merchant_daily_limit, &projected) {
        return Ok(Verdict::Block("C2 merchant daily limit"));
    }
    if facts.route_score < policy.min_route_score {
        return Ok(Verdict::Block("C3 route score below minimum"));
    }
    Ok(Verdict::Allow)
}

/// C6: a capture may not exceed the authorised amount.
pub fn check_capture(authorised: &Money, amount: &Money) -> Verdict {
    if at_least(authorised, amount) {
        Verdict::Allow
    } else {
        Verdict::Block("C6 capture exceeds authorisation")
    }
}

/// C5: a refund may not exceed what was captured and not yet refunded.
pub fn check_refund(captured: &Money, already_refunded: &Money, amount: &Money) -> Result<Verdict, MoneyError> {
    let remaining = sub(captured, already_refunded)?;
    if at_least(&remaining, amount) {
        Ok(Verdict::Allow)
    } else {
        Ok(Verdict::Block("C5 refund exceeds captured amount"))
    }
}
