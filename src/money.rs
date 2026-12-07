//! Small helpers over `tpt-math-money`, so the simulation reads cleanly.

use core::cmp::Ordering;

use tpt_math_money::{Currency, Decimal, Money, MoneyError};

/// Builds an NZD amount from a literal such as `"12.50"`.
///
/// Panics on a malformed literal. Use it only with constants.
pub fn nzd(literal: &str) -> Money {
    Money::new(
        Decimal::parse(literal).expect("valid NZD literal"),
        Currency::new("NZD").expect("valid currency code"),
    )
}

/// The zero NZD amount.
pub fn zero() -> Money {
    nzd("0")
}

/// `a >= b`. Both must be in the same currency; different currencies compare as `false`.
pub fn at_least(a: &Money, b: &Money) -> bool {
    a.currency() == b.currency()
        && matches!(
            a.amount().partial_cmp(&b.amount()),
            Some(Ordering::Greater | Ordering::Equal)
        )
}

/// `a - b`, checked.
pub fn sub(a: &Money, b: &Money) -> Result<Money, MoneyError> {
    a.checked_sub(b)
}

/// `a + b`, checked.
pub fn add(a: &Money, b: &Money) -> Result<Money, MoneyError> {
    a.checked_add(b)
}
