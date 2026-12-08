//! Field-level checks on a request, before any contract or issuer sees it.
//!
//! These follow the field rules of ISO 8583 (PAN length 13 to 19 digits, amount in
//! minor units of at most 12 digits, currency as a 3-digit ISO 4217 numeric code), so
//! that a malformed request is refused with a typed error when it enters the acquirer.
//! Messages are still Rust structs; the checks apply to the values those structs carry.

use tpt_math_money::{Currency, Money};

/// The longest amount, in minor units, that fits the 12-digit amount field.
pub const MAX_AMOUNT_DIGITS: usize = 12;

/// ISO 4217 numeric codes for the currencies this simulator knows about.
const ISO_4217_NUMERIC: &[(&str, &str)] = &[
    ("AUD", "036"),
    ("CAD", "124"),
    ("CHF", "756"),
    ("EUR", "978"),
    ("GBP", "826"),
    ("JPY", "392"),
    ("NZD", "554"),
    ("SGD", "702"),
    ("USD", "840"),
];

/// Why a field was refused. The label is recorded in the audit log.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FieldError {
    PanNotDigits,
    PanLength,
    PanLuhn,
    AmountScale,
    AmountTooLarge,
    CurrencyNotNumeric,
}

impl FieldError {
    /// A short label for the audit log and error messages.
    pub fn label(self) -> &'static str {
        match self {
            FieldError::PanNotDigits => "PAN contains a non-digit",
            FieldError::PanLength => "PAN length must be 13 to 19 digits",
            FieldError::PanLuhn => "PAN fails the Luhn check",
            FieldError::AmountScale => "amount has more than two decimal places",
            FieldError::AmountTooLarge => "amount exceeds 12 digits in minor units",
            FieldError::CurrencyNotNumeric => "currency has no ISO 4217 numeric code",
        }
    }
}

/// Checks a PAN: 13 to 19 digits that pass the Luhn check.
pub fn check_pan(pan: &str) -> Result<(), FieldError> {
    if !pan.bytes().all(|b| b.is_ascii_digit()) {
        return Err(FieldError::PanNotDigits);
    }
    if !(13..=19).contains(&pan.len()) {
        return Err(FieldError::PanLength);
    }
    if luhn_sum(pan) % 10 != 0 {
        return Err(FieldError::PanLuhn);
    }
    Ok(())
}

/// The Luhn checksum of a string of digits. A valid PAN sums to a multiple of 10.
fn luhn_sum(digits: &str) -> u32 {
    digits
        .bytes()
        .rev()
        .enumerate()
        .map(|(i, b)| {
            let d = u32::from(b - b'0');
            if i % 2 == 1 {
                let doubled = d * 2;
                if doubled > 9 {
                    doubled - 9
                } else {
                    doubled
                }
            } else {
                d
            }
        })
        .sum()
}

/// Checks an amount: at most two decimal places, and at most 12 digits in minor units.
pub fn check_amount(amount: &Money) -> Result<(), FieldError> {
    let d = amount.amount();
    let (mantissa, scale) = (d.mantissa(), d.scale());
    if scale > 2 {
        // Anything beyond two places must be zero to be a whole number of cents.
        let divisor = 10i128.pow(scale - 2);
        if mantissa % divisor != 0 {
            return Err(FieldError::AmountScale);
        }
    }
    let minor = if scale >= 2 {
        mantissa / 10i128.pow(scale - 2)
    } else {
        mantissa * 10i128.pow(2 - scale)
    };
    if minor.unsigned_abs().to_string().len() > MAX_AMOUNT_DIGITS {
        return Err(FieldError::AmountTooLarge);
    }
    Ok(())
}

/// The ISO 4217 numeric code for a currency, if this simulator knows it.
pub fn iso_4217_numeric(currency: &Currency) -> Option<&'static str> {
    ISO_4217_NUMERIC
        .iter()
        .find(|(alpha, _)| *alpha == currency.code())
        .map(|(_, numeric)| *numeric)
}

/// Checks a currency has a numeric code.
pub fn check_currency(currency: &Currency) -> Result<(), FieldError> {
    iso_4217_numeric(currency)
        .map(|_| ())
        .ok_or(FieldError::CurrencyNotNumeric)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::money::nzd;

    #[test]
    fn luhn_accepts_known_good_pans() {
        assert_eq!(check_pan("4000000000000002"), Ok(()));
        assert_eq!(check_pan("4111111111111111"), Ok(()));
    }

    #[test]
    fn pan_rules_are_enforced() {
        assert_eq!(check_pan("4000000000000001"), Err(FieldError::PanLuhn));
        assert_eq!(check_pan("400000000000"), Err(FieldError::PanLength));
        assert_eq!(check_pan("40000000000000000000"), Err(FieldError::PanLength));
        assert_eq!(check_pan("4000 0000 0000 0002"), Err(FieldError::PanNotDigits));
    }

    #[test]
    fn amount_scale_and_width() {
        assert_eq!(check_amount(&nzd("12.50")), Ok(()));
        assert_eq!(check_amount(&nzd("0")), Ok(()));
        assert_eq!(check_amount(&nzd("12.345")), Err(FieldError::AmountScale));
        assert_eq!(check_amount(&nzd("12.3400")), Ok(()), "trailing zeros are not a scale error");
        // 9_999_999_999.99 is 12 digits in minor units: the largest that fits.
        assert_eq!(check_amount(&nzd("9999999999.99")), Ok(()));
        assert_eq!(check_amount(&nzd("10000000000.00")), Err(FieldError::AmountTooLarge));
    }

    #[test]
    fn currency_needs_a_numeric_code() {
        assert_eq!(check_currency(&Currency::new("NZD").unwrap()), Ok(()));
        assert_eq!(check_currency(&Currency::new("XYZ").unwrap()), Err(FieldError::CurrencyNotNumeric));
    }
}
