//! Simulated transport between the acquirer, the scheme and the issuer.
//!
//! Each exchange can lose the request (the other side never acts) or lose the
//! response (the other side acts, but the caller sees a timeout). The second case
//! is the one that matters: the caller cannot tell whether the action happened,
//! so every operation that is retried must be idempotent on the other side.
//!
//! Faults come from a seeded generator, so a run with the same seed is reproducible.

/// The caller got no answer. Whether the other side acted is not known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Timeout;

/// Fault rates in parts per thousand.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Faults {
    /// Chance the request is lost before the other side sees it.
    pub drop_request_permille: u32,
    /// Chance the other side acts, but its response is lost.
    pub drop_response_permille: u32,
}

/// The fate of one exchange. Used to script exact failures for a single attempt.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Fate {
    /// The exchange completes.
    Ok,
    /// The request is lost; the other side does not act.
    DropRequest,
    /// The other side acts, but the response is lost.
    DropResponse,
}

/// Counters for a run.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct NetStats {
    pub exchanges: u64,
    pub request_drops: u64,
    pub response_drops: u64,
}

/// A small, seedable generator (xorshift64*). Not for cryptography.
#[derive(Clone, Debug)]
pub struct Rng(u64);

impl Rng {
    /// Seeds the generator. A zero seed is mapped to a non-zero state.
    pub fn new(seed: u64) -> Self {
        Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1)
    }

    /// Next 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform value in `0..n`. `n` must be non-zero.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }
}

use std::collections::VecDeque;

/// The transport. It decides whether each exchange is lost.
#[derive(Debug)]
pub struct Network {
    rng: Rng,
    faults: Faults,
    stats: NetStats,
    script: VecDeque<Fate>,
}

impl Network {
    /// Creates a transport with the given seed and fault rates.
    pub fn new(seed: u64, faults: Faults) -> Self {
        Self {
            rng: Rng::new(seed),
            faults,
            stats: NetStats::default(),
            script: VecDeque::new(),
        }
    }

    /// Changes the fault rates. Used by tests to force specific failures.
    pub fn set_faults(&mut self, faults: Faults) {
        self.faults = faults;
    }

    /// Queues exact fates for the next exchanges. Each queued fate is used once, in
    /// order, instead of a random roll. When the queue is empty, the rates apply again.
    pub fn script(&mut self, fates: impl IntoIterator<Item = Fate>) {
        self.script.extend(fates);
    }

    /// Counters since creation.
    pub fn stats(&self) -> NetStats {
        self.stats
    }

    fn roll(&mut self, permille: u32) -> bool {
        self.rng.below(1000) < permille as u64
    }

    /// Runs one exchange. `apply` is the other side's action.
    ///
    /// - Request lost: `apply` does not run, and the caller gets `Timeout`.
    /// - Response lost: `apply` runs, and the caller still gets `Timeout`.
    /// - Otherwise: `apply`'s result is returned.
    pub fn exchange<T>(&mut self, apply: impl FnOnce() -> T) -> Result<T, Timeout> {
        self.stats.exchanges += 1;
        let fate = match self.script.pop_front() {
            Some(fate) => fate,
            None if self.roll(self.faults.drop_request_permille) => Fate::DropRequest,
            None if self.roll(self.faults.drop_response_permille) => Fate::DropResponse,
            None => Fate::Ok,
        };
        match fate {
            Fate::DropRequest => {
                self.stats.request_drops += 1;
                Err(Timeout)
            }
            Fate::DropResponse => {
                apply();
                self.stats.response_drops += 1;
                Err(Timeout)
            }
            Fate::Ok => Ok(apply()),
        }
    }
}
