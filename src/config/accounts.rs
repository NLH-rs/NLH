//! `[accounts]`, `[altcha]` and `[referrals]`: sign-up and account limits.

use serde::Deserialize;

use super::Errs;
use crate::poker::engine::BASIS_POINTS;

/// Smallest `altcha.max_number`: below it the proof of work costs nothing.
pub const ALTCHA_MIN_NUMBER: u32 = 1_000;
/// Largest `altcha.max_number`: above it a browser takes minutes to solve.
pub const ALTCHA_MAX_NUMBER: u32 = 10_000_000;
/// Shortest and longest `altcha.expires_secs`.
pub const ALTCHA_EXPIRES_SECS: std::ops::RangeInclusive<u64> = 10..=86_400;
/// Largest `altcha.max_pending` (each entry costs about 100 bytes).
pub const ALTCHA_MAX_PENDING_LIMIT: usize = 1_000_000;

/// `[accounts]` section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AccountsConfig {
    /// Hard cap on registered accounts.
    pub max_accounts: u64,
    /// Maximum account name length in bytes.
    pub max_name_bytes: usize,
    /// Most player notes one account may keep.
    pub max_notes: u64,
    /// Longest player note in bytes.
    pub max_note_bytes: usize,
    /// Most agent keys (`POST /v1/me/agent-keys`) one account may hold.
    pub max_agent_keys: u64,
}

impl Default for AccountsConfig {
    fn default() -> Self {
        Self {
            max_accounts: 100_000,
            max_name_bytes: 32,
            max_notes: 5000,
            max_note_bytes: 2000,
            max_agent_keys: 5,
        }
    }
}

/// `[altcha]` section: proof of work required to sign up and to open tables
/// and tournaments (see [`crate::altcha`]).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct AltchaConfig {
    /// Require the proof and serve `GET /v1/altcha`.
    pub enabled: bool,
    /// The secret number of a challenge is uniform in `0..=max_number`;
    /// solving takes half that many SHA-256 hashes on average.
    pub max_number: u32,
    /// Seconds a challenge stays valid.
    pub expires_secs: u64,
    /// Most solved challenges remembered to refuse replays; beyond that the
    /// protected endpoints answer 503 until entries expire.
    pub max_pending: usize,
    /// Challenges one client address may fetch per `escalation_window_secs`
    /// at the base difficulty; every further block of this many doubles
    /// `max_number` for that address (0 disables the escalation).
    pub escalate_after: u32,
    /// Most doublings of `max_number` (the result never exceeds the
    /// [`ALTCHA_MAX_NUMBER`] cap).
    pub max_escalation: u32,
    /// Length of the window in which challenges per address are counted.
    pub escalation_window_secs: u64,
}

impl Default for AltchaConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            max_number: 100_000,
            expires_secs: 300,
            max_pending: 100_000,
            escalate_after: 10,
            max_escalation: 6,
            escalation_window_secs: 3600,
        }
    }
}

/// `[referrals]`: shares of real-money game revenue, in basis points.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ReferralsConfig {
    /// Paid to the account that invited the player.
    pub inviter_bps: u16,
    /// Returned to the referred player.
    pub friend_bps: u16,
}

impl Default for ReferralsConfig {
    fn default() -> Self {
        Self {
            inviter_bps: 500,
            friend_bps: 1000,
        }
    }
}

impl AccountsConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        e.positive("accounts.max_accounts", self.max_accounts);
        if !(1..=256).contains(&self.max_name_bytes) {
            e.push("accounts.max_name_bytes", "must be between 1 and 256");
        }
        e.positive("accounts.max_notes", self.max_notes);
        e.positive("accounts.max_agent_keys", self.max_agent_keys);
        if !(1..=65_536).contains(&self.max_note_bytes) {
            e.push("accounts.max_note_bytes", "must be between 1 and 65536");
        }
    }
}

impl AltchaConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if !(ALTCHA_MIN_NUMBER..=ALTCHA_MAX_NUMBER).contains(&self.max_number) {
            e.push(
                "altcha.max_number",
                format!("must be between {ALTCHA_MIN_NUMBER} and {ALTCHA_MAX_NUMBER}"),
            );
        }
        if !ALTCHA_EXPIRES_SECS.contains(&self.expires_secs) {
            e.push(
                "altcha.expires_secs",
                format!(
                    "must be between {} and {}",
                    ALTCHA_EXPIRES_SECS.start(),
                    ALTCHA_EXPIRES_SECS.end()
                ),
            );
        }
        if !(1..=ALTCHA_MAX_PENDING_LIMIT).contains(&self.max_pending) {
            e.push(
                "altcha.max_pending",
                format!("must be between 1 and {ALTCHA_MAX_PENDING_LIMIT}"),
            );
        }
        if self.max_escalation > 16 {
            e.push("altcha.max_escalation", "must be at most 16".to_owned());
        }
        e.positive("altcha.escalation_window_secs", self.escalation_window_secs);
    }
}

impl ReferralsConfig {
    pub(super) fn validate(&self, e: &mut Errs) {
        if u64::from(self.inviter_bps) + u64::from(self.friend_bps) > BASIS_POINTS {
            e.push(
                "referrals",
                "inviter_bps + friend_bps must be at most 10000",
            );
        }
    }
}
