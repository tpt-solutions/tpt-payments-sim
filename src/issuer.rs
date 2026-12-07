//! The mock card issuer: holds funds, approves authorisations, and posts captures
//! and refunds. Every operation is idempotent on its key, so a retried request
//! after a lost response does not act twice.

use std::collections::BTreeMap;

use tpt_math_money::{Money, MoneyError};

use crate::money::{at_least, sub};

const OP_AUTHORISE: u8 = 0;
const OP_CAPTURE: u8 = 1;
const OP_REFUND: u8 = 2;
const OP_REVERSE: u8 = 3;

/// The issuer's answer to one request.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssuerReply {
    Approved,
    Declined(&'static str),
    Captured,
    Expired,
    Refunded,
    Released,
}

/// Funds held against an authorisation, not yet captured.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hold {
    pub pan: String,
    pub amount: Money,
    pub tick: u64,
}

/// The mock issuer.
#[derive(Clone, Debug, Default)]
pub struct Issuer {
    accounts: BTreeMap<String, Money>,
    holds: BTreeMap<u64, Hold>,
    posted: BTreeMap<u64, Money>,
    refunded: BTreeMap<u64, Money>,
    replies: BTreeMap<(u8, u64), IssuerReply>,
}

impl Issuer {
    /// Creates an empty issuer.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds or replaces an account with the given available funds.
    pub fn add_account(&mut self, pan: &str, available: Money) {
        self.accounts.insert(pan.to_string(), available);
    }

    /// Available funds for a card.
    pub fn available(&self, pan: &str) -> Option<&Money> {
        self.accounts.get(pan)
    }

    /// Open holds, keyed by the authorisation's trace number.
    pub fn holds(&self) -> &BTreeMap<u64, Hold> {
        &self.holds
    }

    /// Amount posted by capture, keyed by the authorisation's trace number.
    pub fn posted(&self) -> &BTreeMap<u64, Money> {
        &self.posted
    }

    /// Total refunded, keyed by the original authorisation's trace number.
    pub fn refunded(&self) -> &BTreeMap<u64, Money> {
        &self.refunded
    }

    /// Places a hold if the card has enough available funds.
    pub fn authorise(
        &mut self,
        stan: u64,
        pan: &str,
        amount: Money,
        tick: u64,
    ) -> Result<IssuerReply, MoneyError> {
        if let Some(r) = self.replies.get(&(OP_AUTHORISE, stan)) {
            return Ok(*r);
        }
        let reply = match self.accounts.get(pan).cloned() {
            None => IssuerReply::Declined("unknown card"),
            Some(avail) if !at_least(&avail, &amount) => IssuerReply::Declined("insufficient funds"),
            Some(avail) => {
                self.accounts.insert(pan.to_string(), sub(&avail, &amount)?);
                self.holds.insert(
                    stan,
                    Hold {
                        pan: pan.to_string(),
                        amount,
                        tick,
                    },
                );
                IssuerReply::Approved
            }
        };
        self.replies.insert((OP_AUTHORISE, stan), reply);
        Ok(reply)
    }

    /// Posts a capture against a hold. Releases any unused part of the hold.
    /// An authorisation older than `expiry_ticks` is released instead.
    pub fn capture(
        &mut self,
        stan: u64,
        amount: Money,
        tick: u64,
        expiry_ticks: u64,
    ) -> Result<IssuerReply, MoneyError> {
        if let Some(r) = self.replies.get(&(OP_CAPTURE, stan)) {
            return Ok(*r);
        }
        let reply = match self.holds.get(&stan).cloned() {
            None => IssuerReply::Declined("no authorisation"),
            Some(hold) if tick.saturating_sub(hold.tick) > expiry_ticks => {
                self.release(stan, &hold)?;
                IssuerReply::Expired
            }
            Some(hold) if !at_least(&hold.amount, &amount) => {
                IssuerReply::Declined("capture exceeds hold")
            }
            Some(hold) => {
                // Release the unused part, then post the captured amount.
                let unused = sub(&hold.amount, &amount)?;
                if let Some(avail) = self.accounts.get(&hold.pan).cloned() {
                    let new = avail.checked_add(&unused)?;
                    self.accounts.insert(hold.pan.clone(), new);
                }
                self.holds.remove(&stan);
                self.posted.insert(stan, amount);
                IssuerReply::Captured
            }
        };
        self.replies.insert((OP_CAPTURE, stan), reply);
        Ok(reply)
    }

    /// Credits a refund to the card. `reference` is the caller's idempotency key.
    pub fn refund(
        &mut self,
        reference: u64,
        original_stan: u64,
        pan: &str,
        amount: Money,
    ) -> Result<IssuerReply, MoneyError> {
        if let Some(r) = self.replies.get(&(OP_REFUND, reference)) {
            return Ok(*r);
        }
        let reply = match self.accounts.get(pan).cloned() {
            None => IssuerReply::Declined("unknown card"),
            Some(avail) => {
                self.accounts.insert(pan.to_string(), avail.checked_add(&amount)?);
                let total = match self.refunded.get(&original_stan) {
                    Some(prev) => prev.checked_add(&amount)?,
                    None => amount,
                };
                self.refunded.insert(original_stan, total);
                IssuerReply::Refunded
            }
        };
        self.replies.insert((OP_REFUND, reference), reply);
        Ok(reply)
    }

    /// Releases a hold. Releasing a hold that does not exist is not an error.
    pub fn reverse(&mut self, stan: u64) -> Result<IssuerReply, MoneyError> {
        if let Some(r) = self.replies.get(&(OP_REVERSE, stan)) {
            return Ok(*r);
        }
        if let Some(hold) = self.holds.get(&stan).cloned() {
            self.release(stan, &hold)?;
        }
        self.replies.insert((OP_REVERSE, stan), IssuerReply::Released);
        Ok(IssuerReply::Released)
    }

    fn release(&mut self, stan: u64, hold: &Hold) -> Result<(), MoneyError> {
        if let Some(avail) = self.accounts.get(&hold.pan).cloned() {
            self.accounts
                .insert(hold.pan.clone(), avail.checked_add(&hold.amount)?);
        }
        self.holds.remove(&stan);
        Ok(())
    }
}
