//! A fully simulated card payment network: acquirer, scheme and issuer, all in-house.
//!
//! Nothing here talks to a real network. Every routing decision is checked against
//! [`contracts`] before it is sent, and every decision and revocation is recorded in a
//! `tpt-mnemosyne` log, so the run can be audited afterwards.
//!
//! Scope and limits (see `tpt-singularity/INTEGRATION/wedge-payments.md`):
//! - Messages are plain structs, not ISO 8583 bitmaps. Field rules from ISO 8583 are
//!   checked by [`validate`]. The lifecycle (authorise, capture, refund, reverse,
//!   settle) and its failure modes are modelled.
//! - Contracts are plain code standing in for `tpt-logic`.
//! - The agent capability is a local table standing in for `tpt-kernel`.
//! - Every operation is idempotent on its key, so retries after a lost response
//!   are safe. Timeouts never leave a transaction in an unrecorded state.
//! - The audit log can be mirrored to a file as it grows, with [`Simulation::attach_store`].

pub mod contracts;
pub mod issuer;
pub mod money;
pub mod network;
pub mod report;
pub mod script;
pub mod validate;

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use tpt_math_money::{Money, MoneyError};
use tpt_mnemosyne_core::{
    AgentId, MemoryEntry, MemoryLog, SessionId, KIND_DECISION, KIND_NOTE, KIND_REVOCATION,
};
use tpt_mnemosyne_crypto::sha256;
use tpt_mnemosyne_store::FileStore;

use contracts::{AuthFacts, Policy, Verdict};
use issuer::{Issuer, IssuerReply};
use money::{add, nzd, sub, zero};
use network::{Faults, Fate, NetStats, Network};

/// Logical ticks per day. Daily limits reset at each day boundary.
pub const TICKS_PER_DAY: u64 = 100;
/// An authorisation older than this is released by the issuer instead of captured.
pub const AUTH_EXPIRY_TICKS: u64 = 7 * TICKS_PER_DAY;
/// Attempts for operations that are idempotent and safe to retry.
pub const CONFIRM_ATTEMPTS: u32 = 3;
/// Identifies this simulator as the writer of every log entry. There is one simulated
/// routing agent and one session per run, so fixed identifiers are enough here.
const SIM_AGENT: AgentId = AgentId([0u8; 32]);
const SIM_SESSION: SessionId = SessionId([0u8; 16]);

/// Errors from the simulation API. A blocked or declined transaction is not an error:
/// it is recorded with a state, and returned from [`Simulation::authorise`] as `Ok`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimError {
    /// A contract stopped the action. The label names the rule.
    ContractBlocked(&'static str),
    /// The routing agent's capability was revoked. It can no longer authorise.
    CapabilityRevoked,
    UnknownTxn(u64),
    /// The transaction is not in a state that allows this action.
    InvalidState(&'static str),
    /// The issuer refused the action.
    IssuerDeclined(&'static str),
    /// The refund outcome is unknown after retries. Retry with the same reference.
    Unconfirmed { reference: u64 },
    /// An earlier refund on this transaction is unconfirmed. Retry it with its own
    /// reference before making another refund on the transaction.
    RefundPending { stan: u64, reference: u64 },
    /// A request failed a field check (ISO 8583 field rules). The label says which.
    Malformed(&'static str),
    /// The audit log could not be written to the attached store.
    Persist(String),
    Money(MoneyError),
}

impl fmt::Display for SimError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SimError::ContractBlocked(l) => write!(f, "blocked by contract: {l}"),
            SimError::CapabilityRevoked => write!(f, "routing capability revoked"),
            SimError::UnknownTxn(s) => write!(f, "unknown transaction {s}"),
            SimError::InvalidState(s) => write!(f, "invalid state: {s}"),
            SimError::IssuerDeclined(r) => write!(f, "issuer declined: {r}"),
            SimError::Unconfirmed { reference } => {
                write!(f, "refund {reference} unconfirmed; retry with the same reference")
            }
            SimError::RefundPending { stan, reference } => write!(
                f,
                "refund on transaction {stan} is unconfirmed; retry reference {reference} first"
            ),
            SimError::Malformed(l) => write!(f, "malformed request: {l}"),
            SimError::Persist(e) => write!(f, "audit log not persisted: {e}"),
            SimError::Money(e) => write!(f, "money error: {e}"),
        }
    }
}

impl std::error::Error for SimError {}

impl From<MoneyError> for SimError {
    fn from(e: MoneyError) -> Self {
        SimError::Money(e)
    }
}

/// Where a transaction stands.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TxnState {
    /// Funds are held by the issuer; capture is possible.
    Authorised,
    /// The issuer refused the authorisation.
    Declined(&'static str),
    /// A contract stopped the request before it left the acquirer.
    Blocked(&'static str),
    /// The authorisation timed out and was reversed.
    Reversed(&'static str),
    /// Captured. Refunds are tracked on the transaction.
    Captured,
    /// The issuer released the hold because it was too old.
    Expired,
    /// The outcome is unknown after retries. A person must look at it.
    NeedsReview(&'static str),
}

/// One transaction, as the acquirer records it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Txn {
    pub stan: u64,
    pub merchant: String,
    pub pan: String,
    pub authorised: Money,
    pub captured: Option<Money>,
    pub refunded: Money,
    pub state: TxnState,
    pub auth_tick: u64,
}

/// A way to reach the issuer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Route {
    pub name: &'static str,
    pub score: u32,
    pub up: bool,
}

/// What the routing agent is allowed to do. A request above `grant` is out of bounds.
/// After `max_violations` such requests, the capability is revoked.
#[derive(Clone, Debug)]
pub struct Capability {
    grant: Money,
    max_violations: u32,
    violations: u32,
    revoked: bool,
}

/// Result of checking a request against a capability.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CapCheck {
    Within,
    OutOfBounds { revoked_now: bool },
    Revoked,
}

impl Capability {
    pub fn new(grant: Money, max_violations: u32) -> Self {
        Self {
            grant,
            max_violations,
            violations: 0,
            revoked: false,
        }
    }

    pub fn is_revoked(&self) -> bool {
        self.revoked
    }

    pub fn violations(&self) -> u32 {
        self.violations
    }

    fn check(&mut self, amount: &Money) -> CapCheck {
        if self.revoked {
            return CapCheck::Revoked;
        }
        // The grant is a bound on size, checked before currency rules apply. Currency
        // is then the job of contract C4.
        let within = matches!(
            self.grant.amount().partial_cmp(&amount.amount()),
            Some(std::cmp::Ordering::Greater | std::cmp::Ordering::Equal)
        );
        if within {
            return CapCheck::Within;
        }
        self.violations += 1;
        if self.violations >= self.max_violations {
            self.revoked = true;
            CapCheck::OutOfBounds { revoked_now: true }
        } else {
            CapCheck::OutOfBounds { revoked_now: false }
        }
    }
}

/// One line of a settlement report that does not agree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discrepancy {
    pub stan: u64,
    /// The acquirer's net amount, if it recorded a capture.
    pub acquirer: Option<Money>,
    /// The issuer's net amount, if it posted a capture.
    pub issuer: Option<Money>,
}

/// Settlement result: what agrees, what does not, and the acquirer's net per merchant.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SettlementReport {
    pub matched: u64,
    pub discrepancies: Vec<Discrepancy>,
    pub merchant_net: BTreeMap<String, Money>,
}

/// The simulated network. Owns the acquirer, the scheme routes, the issuer,
/// the transport and the audit log.
pub struct Simulation {
    policy: Policy,
    issuer: Issuer,
    net: Network,
    capability: Capability,
    routes: Vec<Route>,
    txns: BTreeMap<u64, Txn>,
    /// Refund references that the issuer has applied, with the refund they belong to.
    refund_refs: BTreeMap<u64, (u64, Money)>,
    /// Refunds whose outcome is unknown, keyed by transaction: (reference, amount).
    pending_refunds: BTreeMap<u64, (u64, Money)>,
    next_stan: u64,
    tick: u64,
    log: MemoryLog,
    store: Option<FileStore>,
}

impl Simulation {
    /// Creates a simulation. The routing agent may authorise up to 500.00 NZD per request,
    /// and its capability is revoked after 3 requests above that.
    pub fn new(seed: u64, faults: Faults, policy: Policy) -> Self {
        Self {
            policy,
            issuer: Issuer::new(),
            net: Network::new(seed, faults),
            capability: Capability::new(nzd("500"), 3),
            routes: vec![
                Route {
                    name: "SCHEME-A",
                    score: 95,
                    up: true,
                },
                Route {
                    name: "SCHEME-B",
                    score: 60,
                    up: true,
                },
            ],
            txns: BTreeMap::new(),
            refund_refs: BTreeMap::new(),
            pending_refunds: BTreeMap::new(),
            next_stan: 1,
            tick: 0,
            log: MemoryLog::new(),
            store: None,
        }
    }

    pub fn issuer(&self) -> &Issuer {
        &self.issuer
    }

    pub fn issuer_mut(&mut self) -> &mut Issuer {
        &mut self.issuer
    }

    pub fn set_faults(&mut self, faults: Faults) {
        self.net.set_faults(faults);
    }

    /// Queues exact fates for the next network exchanges, one per exchange, in order.
    /// Used by tests to fail a single attempt. Random faults resume when the queue is empty.
    pub fn script_network(&mut self, fates: impl IntoIterator<Item = Fate>) {
        self.net.script(fates);
    }

    pub fn net_stats(&self) -> NetStats {
        self.net.stats()
    }

    pub fn capability(&self) -> &Capability {
        &self.capability
    }

    pub fn routes(&self) -> &[Route] {
        &self.routes
    }

    /// Marks the primary route up or down. The backup route carries traffic when it is down.
    pub fn set_primary_route_up(&mut self, up: bool) {
        self.routes[0].up = up;
    }

    pub fn policy(&self) -> &Policy {
        &self.policy
    }

    pub fn set_policy(&mut self, policy: Policy) {
        self.policy = policy;
    }

    pub fn tick(&self) -> u64 {
        self.tick
    }

    pub fn advance(&mut self, ticks: u64) {
        self.tick += ticks;
    }

    pub fn txn(&self, stan: u64) -> Option<&Txn> {
        self.txns.get(&stan)
    }

    pub fn txns(&self) -> impl Iterator<Item = &Txn> {
        self.txns.values()
    }

    /// The reference of a refund on `stan` whose outcome is unknown, if there is one.
    pub fn pending_refund(&self, stan: u64) -> Option<u64> {
        self.pending_refunds.get(&stan).map(|(reference, _)| *reference)
    }

    /// The audit log. Every decision, revocation and outcome is in it.
    pub fn log(&self) -> &MemoryLog {
        &self.log
    }

    /// Mirrors the audit log to a durable store. Every entry written from now on is
    /// appended to the store before the operation that produced it returns. The store
    /// must be empty; the entries already in the log are written first.
    pub fn attach_store(&mut self, mut store: FileStore) -> Result<(), SimError> {
        if !store.log().is_empty() {
            return Err(SimError::Persist("store is not empty".into()));
        }
        for entry in self.log.entries() {
            store
                .write(entry.clone())
                .map_err(|e| SimError::Persist(e.to_string()))?;
        }
        self.store = Some(store);
        Ok(())
    }

    /// The attached store, if any.
    pub fn store(&self) -> Option<&FileStore> {
        self.store.as_ref()
    }

    /// Sends an idempotent request up to `attempts` times. `Ok(None)` means every
    /// attempt timed out and the outcome is unknown.
    fn send<T>(
        &mut self,
        attempts: u32,
        f: impl Fn(&mut Issuer) -> Result<T, MoneyError>,
    ) -> Result<Option<T>, SimError> {
        for _ in 0..attempts {
            match self.net.exchange(|| f(&mut self.issuer)) {
                Ok(Ok(reply)) => return Ok(Some(reply)),
                Ok(Err(e)) => return Err(SimError::Money(e)),
                Err(_) => {}
            }
        }
        Ok(None)
    }

    /// Appends an entry to the in-memory log, and to the store if one is attached.
    fn append(&mut self, entry: MemoryEntry) -> Result<(), SimError> {
        if let Some(store) = self.store.as_mut() {
            store
                .write(entry.clone())
                .map_err(|e| SimError::Persist(e.to_string()))?;
        }
        self.log.append(entry);
        Ok(())
    }

    fn decide(&mut self, stan: u64, label: &str, outcome: &str) -> Result<(), SimError> {
        let payload = format!("stan={stan} label={label} outcome={outcome}").into_bytes();
        // Stand-in for the tpt-logic certificate: a hash of the decision it checked.
        let proof_ref = sha256(&payload);
        self.append(MemoryEntry::verified(
            self.tick,
            SIM_AGENT,
            SIM_SESSION,
            KIND_DECISION,
            payload,
            proof_ref,
        ))
    }

    fn note(&mut self, stan: u64, text: &str) -> Result<(), SimError> {
        let payload = format!("stan={stan} {text}").into_bytes();
        // Issuer outcomes are facts reported by the network, not checked by a contract.
        self.append(MemoryEntry::new(
            self.tick,
            SIM_AGENT,
            SIM_SESSION,
            KIND_NOTE,
            payload,
        ))
    }

    fn revoke(&mut self) -> Result<(), SimError> {
        let payload = b"routing capability revoked after repeated out-of-bounds requests".to_vec();
        let proof_ref = sha256(&payload);
        self.append(MemoryEntry::verified(
            self.tick,
            SIM_AGENT,
            SIM_SESSION,
            KIND_REVOCATION,
            payload,
            proof_ref,
        ))
    }

    fn insert_txn(&mut self, stan: u64, merchant: &str, pan: &str, authorised: Money, state: TxnState) {
        let txn = Txn {
            stan,
            merchant: merchant.to_string(),
            pan: pan.to_string(),
            authorised,
            captured: None,
            refunded: zero(),
            state,
            auth_tick: self.tick,
        };
        self.txns.insert(stan, txn);
    }

    fn best_route(&self) -> Option<Route> {
        self.routes
            .iter()
            .filter(|r| r.up)
            .max_by_key(|r| r.score)
            .copied()
    }

    fn merchant_day_total(&self, merchant: &str, day: u64) -> Result<Money, MoneyError> {
        let mut total = zero();
        for t in self.txns.values() {
            let live = matches!(t.state, TxnState::Authorised | TxnState::Captured);
            if live && t.merchant == merchant && t.auth_tick / TICKS_PER_DAY == day {
                total = add(&total, &t.authorised)?;
            }
        }
        Ok(total)
    }

    fn reverse_confirmed(&mut self, stan: u64) -> Result<bool, SimError> {
        Ok(self.send(CONFIRM_ATTEMPTS, |i| i.reverse(stan))?.is_some())
    }

    /// Authorises a payment. Returns the trace number. A blocked or declined request
    /// still returns `Ok`; its state says what happened.
    pub fn authorise(&mut self, merchant: &str, pan: &str, amount: Money) -> Result<u64, SimError> {
        let stan = self.next_stan;
        self.next_stan += 1;
        let tick = self.tick;

        // Field rules come first: a malformed request is not counted against the
        // capability and never reaches a contract or the issuer.
        let fields = validate::check_pan(pan)
            .and_then(|_| validate::check_amount(&amount))
            .and_then(|_| validate::check_currency(&amount.currency()));
        if let Err(field) = fields {
            self.decide(stan, field.label(), "refused: malformed")?;
            return Err(SimError::Malformed(field.label()));
        }

        match self.capability.check(&amount) {
            CapCheck::Revoked => {
                self.decide(stan, "CAP capability", "refused: revoked")?;
                return Err(SimError::CapabilityRevoked);
            }
            CapCheck::OutOfBounds { revoked_now } => {
                self.decide(stan, "CAP grant exceeded", "blocked")?;
                if revoked_now {
                    self.revoke()?;
                }
                let state = TxnState::Blocked("CAP grant exceeded");
                self.insert_txn(stan, merchant, pan, amount, state);
                return Ok(stan);
            }
            CapCheck::Within => {}
        }

        let Some(route) = self.best_route() else {
            self.decide(stan, "no route", "blocked")?;
            self.insert_txn(stan, merchant, pan, amount, TxnState::Blocked("no route"));
            return Ok(stan);
        };

        let facts = AuthFacts {
            amount,
            merchant_day_total: self.merchant_day_total(merchant, tick / TICKS_PER_DAY)?,
            route_score: route.score,
            currency: amount.currency(),
        };
        if let Verdict::Block(label) = contracts::check_auth(&self.policy, &facts)? {
            self.decide(stan, label, "blocked")?;
            self.insert_txn(stan, merchant, pan, amount, TxnState::Blocked(label));
            return Ok(stan);
        }
        self.decide(stan, route.name, "allowed")?;

        // One attempt only. If the reply is lost, the reversal below cleans up.
        let state = match self.send(1, |i| i.authorise(stan, pan, amount, tick))? {
            Some(IssuerReply::Approved) => {
                self.note(stan, "issuer approved")?;
                TxnState::Authorised
            }
            Some(IssuerReply::Declined(reason)) => {
                self.note(stan, &format!("issuer declined: {reason}"))?;
                TxnState::Declined(reason)
            }
            Some(_) => TxnState::NeedsReview("unexpected authorisation reply"),
            None => {
                if self.reverse_confirmed(stan)? {
                    self.note(stan, "authorisation timed out; hold reversed")?;
                    TxnState::Reversed("authorisation timed out")
                } else {
                    self.note(stan, "authorisation timed out; reversal unconfirmed")?;
                    TxnState::NeedsReview("authorisation timed out; reversal unconfirmed")
                }
            }
        };
        self.insert_txn(stan, merchant, pan, amount, state);
        Ok(stan)
    }

    /// Captures an authorised amount. The amount may not exceed the authorisation.
    pub fn capture(&mut self, stan: u64, amount: Money) -> Result<TxnState, SimError> {
        let txn = self.txns.get(&stan).ok_or(SimError::UnknownTxn(stan))?;
        if txn.state != TxnState::Authorised {
            return Err(SimError::InvalidState("transaction is not authorised"));
        }
        let authorised = txn.authorised;
        if let Verdict::Block(label) = contracts::check_capture(&authorised, &amount) {
            self.decide(stan, label, "blocked")?;
            return Err(SimError::ContractBlocked(label));
        }

        let tick = self.tick;
        let (state, captured) = match self.send(CONFIRM_ATTEMPTS, |i| {
            i.capture(stan, amount, tick, AUTH_EXPIRY_TICKS)
        })? {
            Some(IssuerReply::Captured) => {
                self.note(stan, "captured")?;
                (TxnState::Captured, Some(amount))
            }
            Some(IssuerReply::Expired) => {
                self.note(stan, "authorisation expired; hold released")?;
                (TxnState::Expired, None)
            }
            Some(IssuerReply::Declined(reason)) => (TxnState::NeedsReview(reason), None),
            Some(_) => (TxnState::NeedsReview("unexpected capture reply"), None),
            None => {
                self.note(stan, "capture timed out after retries")?;
                (TxnState::NeedsReview("capture timed out"), None)
            }
        };

        let txn = self.txns.get_mut(&stan).ok_or(SimError::UnknownTxn(stan))?;
        txn.state = state.clone();
        if captured.is_some() {
            txn.captured = captured;
        }
        Ok(state)
    }

    /// Refunds part of a captured transaction. `reference` makes the request
    /// idempotent: retry with the same reference if the outcome was unconfirmed.
    ///
    /// While a refund is unconfirmed, the transaction takes no other refund. A new
    /// reference is refused with [`SimError::RefundPending`]. Without this, the issuer
    /// may already have applied the first refund, and a second one would refund twice.
    pub fn refund(&mut self, stan: u64, amount: Money, reference: u64) -> Result<(), SimError> {
        if let Some((prev_stan, prev_amount)) = self.refund_refs.get(&reference) {
            if *prev_stan == stan && *prev_amount == amount {
                return Ok(());
            }
            return Err(SimError::InvalidState("reference already used for a different refund"));
        }
        let txn = self.txns.get(&stan).ok_or(SimError::UnknownTxn(stan))?;
        if txn.state != TxnState::Captured {
            return Err(SimError::InvalidState("only captured transactions can be refunded"));
        }
        let captured = txn.captured.ok_or(SimError::InvalidState("no captured amount"))?;
        let already = txn.refunded;
        let pan = txn.pan.clone();

        match self.pending_refunds.get(&stan) {
            Some((pending, _)) if *pending != reference => {
                return Err(SimError::RefundPending {
                    stan,
                    reference: *pending,
                });
            }
            Some((_, pending_amount)) if *pending_amount != amount => {
                return Err(SimError::InvalidState(
                    "pending refund retried with a different amount",
                ));
            }
            _ => {}
        }

        if let Verdict::Block(label) = contracts::check_refund(&captured, &already, &amount)? {
            self.decide(stan, label, "blocked")?;
            return Err(SimError::ContractBlocked(label));
        }

        match self.send(CONFIRM_ATTEMPTS, |i| i.refund(reference, stan, &pan, amount))? {
            Some(IssuerReply::Refunded) => {
                self.refund_refs.insert(reference, (stan, amount));
                self.pending_refunds.remove(&stan);
                let txn = self.txns.get_mut(&stan).ok_or(SimError::UnknownTxn(stan))?;
                txn.refunded = add(&already, &amount)?;
                self.note(stan, &format!("refunded {amount} (reference {reference})"))?;
                Ok(())
            }
            Some(IssuerReply::Declined(reason)) => {
                // A decline is definite: the issuer applied nothing for this reference.
                self.pending_refunds.remove(&stan);
                Err(SimError::IssuerDeclined(reason))
            }
            Some(_) => Err(SimError::InvalidState("unexpected refund reply")),
            None => {
                self.pending_refunds.insert(stan, (reference, amount));
                self.note(stan, &format!("refund {reference} unconfirmed"))?;
                Err(SimError::Unconfirmed { reference })
            }
        }
    }

    /// Compares what the acquirer recorded with what the issuer posted, per trace number.
    pub fn settle(&self) -> Result<SettlementReport, SimError> {
        let mut acquirer: BTreeMap<u64, Money> = BTreeMap::new();
        let mut report = SettlementReport::default();
        for t in self.txns.values() {
            if let (TxnState::Captured, Some(captured)) = (&t.state, t.captured) {
                let net = sub(&captured, &t.refunded)?;
                acquirer.insert(t.stan, net);
                let merchant_total = match report.merchant_net.get(&t.merchant) {
                    Some(prev) => add(prev, &net)?,
                    None => net,
                };
                report.merchant_net.insert(t.merchant.clone(), merchant_total);
            }
        }

        let mut issuer_side: BTreeMap<u64, Money> = BTreeMap::new();
        for (stan, posted) in self.issuer.posted() {
            let refunded = self.issuer.refunded().get(stan).copied().unwrap_or_else(zero);
            issuer_side.insert(*stan, sub(posted, &refunded)?);
        }

        let all: BTreeSet<u64> = acquirer.keys().chain(issuer_side.keys()).copied().collect();
        for stan in all {
            match (acquirer.get(&stan), issuer_side.get(&stan)) {
                (Some(a), Some(i)) if a == i => report.matched += 1,
                (a, i) => report.discrepancies.push(Discrepancy {
                    stan,
                    acquirer: a.copied(),
                    issuer: i.copied(),
                }),
            }
        }
        Ok(report)
    }
}

/// Convenience: a policy with the limits used in the demo and tests.
pub fn default_policy() -> Policy {
    Policy {
        per_txn_limit: nzd("1000"),
        merchant_daily_limit: nzd("3000"),
        min_route_score: 50,
        allowed_currencies: vec![tpt_math_money::Currency::new("NZD").expect("NZD is a valid code")],
    }
}
