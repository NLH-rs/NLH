//! Altcha v1 proof of work (<https://altcha.org>), served and verified in
//! process.
//!
//! # Protocol
//! `GET /v1/altcha` hands out a [`Challenge`]:
//!
//! ```json
//! {"algorithm":"SHA-256","challenge":"<hex sha256(salt + number)>",
//!  "maxnumber":100000,"salt":"<random hex>?expires=<unix secs>&",
//!  "signature":"<hex hmac_sha256(key, challenge)>"}
//! ```
//!
//! The client searches the secret `number` in `0..=maxnumber` for which
//! `sha256(salt + decimal number)` equals `challenge` (about `maxnumber / 2`
//! hashes). The `&` that ends the salt keeps it apart from the number: without
//! it a client could move leading digits of the number into `expires`, which
//! hashes the same, and spend one solution again after the replay set forgot it.
//! The client then sends `Altcha: base64(JSON {algorithm, challenge, number,
//! salt, signature})` with the protected request.
//!
//! # Verification ([`Altcha::verify`])
//! In order, cheapest first and without touching shared state until the proof
//! is valid: header size, base64, JSON, algorithm, the `expires` in the salt,
//! `sha256(salt + number) == challenge`, then the signature with a
//! constant-time HMAC comparison. Only then is the challenge spent: its
//! signature goes into an in-memory replay set (signature to expiry). The set
//! is pruned by expiry on every use and hard-bounded (`[altcha] max_pending`);
//! when it is full of unexpired entries the request is refused as
//! [`VerifyError::Busy`] instead of letting memory grow.
//!
//! Solving one challenge costs a client real CPU time while costing the server
//! one SHA-256 and one HMAC, which is what makes mass sign-ups and table
//! creation expensive. The key signs challenges so the server stays stateless
//! until one is solved; share it between instances with
//! `NLH_ALTCHA_HMAC_KEY`, otherwise each process has its own random key (and a
//! restart invalidates the challenges in flight).

use std::{
    collections::{BTreeSet, HashMap},
    net::IpAddr,
    sync::{Mutex, PoisonError},
};

use base64::{
    Engine as _,
    engine::general_purpose::{STANDARD, STANDARD_NO_PAD},
};
use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::config::{ALTCHA_KEY_MIN_BYTES, ALTCHA_MAX_NUMBER, AltchaConfig, Secret};

type HmacSha256 = Hmac<Sha256>;

/// The only algorithm of the protocol this server speaks.
pub const ALGORITHM: &str = "SHA-256";
/// Request header carrying the solved challenge.
pub const HEADER: &str = "Altcha";
/// Longest accepted header value in bytes; a real payload is about 300.
const MAX_HEADER_BYTES: usize = 1024;
/// Random bytes of a salt (hex encoded in the challenge).
const SALT_BYTES: usize = 16;
/// Client addresses whose challenge counts are remembered; beyond it the
/// newcomers get the hardest difficulty (memory stays bounded).
const MAX_TRACKED_CLIENTS: usize = 16_384;

/// A challenge as served by `GET /v1/altcha`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Challenge {
    /// Always [`ALGORITHM`].
    pub algorithm: String,
    /// Hex `sha256(salt + number)`.
    pub challenge: String,
    /// Upper bound of the secret number.
    pub maxnumber: u32,
    /// Random hex plus the `?expires=<unix secs>&` parameter.
    pub salt: String,
    /// Hex `hmac_sha256(key, challenge)`.
    pub signature: String,
}

impl Challenge {
    /// Finds the secret number by brute force, as a client does. Meant for
    /// tests and tooling; it hashes up to `maxnumber + 1` times (at most
    /// `ALTCHA_MAX_NUMBER + 1` with the default configuration and escalation).
    pub fn solve(&self) -> Option<u64> {
        let target = hex::decode(&self.challenge).ok()?;
        (0..=u64::from(self.maxnumber)).find(|&n| digest(&self.salt, n)[..] == target[..])
    }

    /// The `Altcha` header value proving `number` solves this challenge.
    pub fn header_value(&self, number: u64) -> String {
        let payload = Payload {
            algorithm: self.algorithm.clone(),
            challenge: self.challenge.clone(),
            number,
            salt: self.salt.clone(),
            signature: self.signature.clone(),
        };
        let json = serde_json::to_vec(&payload).expect("a payload serializes");
        STANDARD.encode(json)
    }
}

/// The decoded `Altcha` header.
#[derive(Debug, Deserialize, Serialize)]
struct Payload {
    algorithm: String,
    challenge: String,
    number: u64,
    salt: String,
    signature: String,
}

/// Why a proof was not accepted.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum VerifyError {
    /// Malformed, expired, forged or already used.
    #[error("the proof of work is invalid, expired or already used")]
    Invalid,
    /// The replay set is full of unexpired entries; retry later.
    #[error("too many proofs are pending, retry shortly")]
    Busy,
}

fn digest(salt: &str, number: u64) -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(salt.as_bytes());
    hasher.update(number.to_string().as_bytes());
    hasher.finalize().into()
}

/// The `expires` parameter (Unix seconds) of a salt this server made: the one
/// parameter, ended by the delimiter that separates it from the number.
fn expiry_of(salt: &str) -> Option<u64> {
    let (_, params) = salt.split_once('?')?;
    params
        .strip_prefix("expires=")?
        .strip_suffix('&')?
        .parse()
        .ok()
}

/// Solved challenges that must not be accepted again.
#[derive(Default)]
struct Spent {
    /// Signature to the challenge's expiry.
    by_signature: HashMap<[u8; 32], u64>,
    /// The same entries ordered by expiry, for pruning.
    by_expiry: BTreeSet<(u64, [u8; 32])>,
}

impl Spent {
    fn prune(&mut self, now_secs: u64) {
        while let Some(&(expires, signature)) = self.by_expiry.first() {
            if expires >= now_secs {
                break;
            }
            self.by_expiry.pop_first();
            self.by_signature.remove(&signature);
        }
    }

    /// Spends `signature` unless it was spent before or the set is full.
    fn spend(
        &mut self,
        signature: [u8; 32],
        expires: u64,
        now_secs: u64,
        capacity: usize,
    ) -> Result<(), VerifyError> {
        self.prune(now_secs);
        if self.by_signature.contains_key(&signature) {
            return Err(VerifyError::Invalid);
        }
        if self.by_signature.len() >= capacity {
            return Err(VerifyError::Busy);
        }
        self.by_signature.insert(signature, expires);
        self.by_expiry.insert((expires, signature));
        Ok(())
    }
}

/// Issues and verifies challenges. One per process, shared through
/// [`crate::api::AppState`].
pub struct Altcha {
    key: HmacSha256,
    max_number: u32,
    expires_secs: u64,
    capacity: usize,
    escalate_after: u32,
    max_escalation: u32,
    window_secs: u64,
    spent: Mutex<Spent>,
    /// Per client address: start of its counting window and the challenges
    /// handed out since.
    issued: Mutex<HashMap<IpAddr, (u64, u32)>>,
}

impl std::fmt::Debug for Altcha {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Altcha(<redacted>)")
    }
}

/// The signing key could not be made.
#[derive(Debug, thiserror::Error)]
pub enum KeyError {
    /// `NLH_ALTCHA_HMAC_KEY` is shorter than [`ALTCHA_KEY_MIN_BYTES`].
    #[error("the Altcha key must be at least {ALTCHA_KEY_MIN_BYTES} bytes")]
    TooShort,
    /// The operating system has no entropy for a random key.
    #[error("no operating system randomness for the Altcha key")]
    NoEntropy,
}

impl Altcha {
    /// Builds the service from `[altcha]`. Without `key` a random 32-byte key
    /// is generated for this process.
    pub fn new(cfg: &AltchaConfig, key: Option<&Secret>) -> Result<Self, KeyError> {
        let mac = match key {
            Some(secret) if secret.expose().len() < ALTCHA_KEY_MIN_BYTES => {
                return Err(KeyError::TooShort);
            }
            Some(secret) => HmacSha256::new_from_slice(secret.expose().as_bytes()),
            None => {
                let mut bytes = [0u8; 32];
                getrandom::fill(&mut bytes).map_err(|_| KeyError::NoEntropy)?;
                HmacSha256::new_from_slice(&bytes)
            }
        };
        Ok(Self {
            // Any key length is valid for HMAC.
            key: mac.expect("HMAC accepts keys of any length"),
            max_number: cfg.max_number,
            expires_secs: cfg.expires_secs,
            capacity: cfg.max_pending,
            escalate_after: cfg.escalate_after,
            max_escalation: cfg.max_escalation,
            window_secs: cfg.escalation_window_secs,
            spent: Mutex::new(Spent::default()),
            issued: Mutex::new(HashMap::new()),
        })
    }

    fn sign(&self, challenge: &str) -> HmacSha256 {
        let mut mac = self.key.clone();
        mac.update(challenge.as_bytes());
        mac
    }

    /// The number of doublings of the difficulty for `client`, whose request
    /// at `now_secs` is counted: every `escalate_after` challenges fetched in
    /// the window double the work, up to `max_escalation` times. A client that
    /// signs up or opens tables in a loop therefore pays more and more, while
    /// a person who fetches the odd challenge always gets the base difficulty.
    fn escalation(&self, client: IpAddr, now_secs: u64) -> u32 {
        if self.escalate_after == 0 {
            return 0;
        }
        let mut issued = self.issued.lock().unwrap_or_else(PoisonError::into_inner);
        if issued.len() >= MAX_TRACKED_CLIENTS && !issued.contains_key(&client) {
            issued.retain(|_, (start, _)| now_secs.saturating_sub(*start) < self.window_secs);
            if issued.len() >= MAX_TRACKED_CLIENTS {
                return self.max_escalation;
            }
        }
        let entry = issued.entry(client).or_insert((now_secs, 0));
        if now_secs.saturating_sub(entry.0) >= self.window_secs {
            *entry = (now_secs, 0);
        }
        let level = (entry.1 / self.escalate_after).min(self.max_escalation);
        entry.1 = entry.1.saturating_add(1);
        level
    }

    /// A fresh challenge valid for `expires_secs` from `now_secs`, at the base
    /// difficulty.
    pub fn challenge(&self, now_secs: u64) -> Result<Challenge, KeyError> {
        self.challenge_for(now_secs, None)
    }

    /// Like [`Altcha::challenge`], with the difficulty escalated by how many
    /// challenges `client` fetched recently (see `[altcha] escalate_after`).
    pub fn challenge_for(
        &self,
        now_secs: u64,
        client: Option<IpAddr>,
    ) -> Result<Challenge, KeyError> {
        let level = client.map_or(0, |ip| self.escalation(ip, now_secs));
        let max_number = u32::try_from(
            (u64::from(self.max_number) << level)
                .min(u64::from(ALTCHA_MAX_NUMBER.max(self.max_number))),
        )
        .unwrap_or(u32::MAX);
        let mut raw = [0u8; SALT_BYTES];
        getrandom::fill(&mut raw).map_err(|_| KeyError::NoEntropy)?;
        let salt = format!(
            "{}?expires={}&",
            hex::encode(raw),
            now_secs.saturating_add(self.expires_secs)
        );
        let number = crate::poker::rng::below(max_number as usize + 1) as u64;
        let challenge = hex::encode(digest(&salt, number));
        let signature = hex::encode(self.sign(&challenge).finalize().into_bytes());
        Ok(Challenge {
            algorithm: ALGORITHM.to_owned(),
            challenge,
            maxnumber: max_number,
            salt,
            signature,
        })
    }

    /// Checks the value of an `Altcha` header and spends the challenge.
    pub fn verify(&self, header: &str, now_secs: u64) -> Result<(), VerifyError> {
        if header.len() > MAX_HEADER_BYTES {
            return Err(VerifyError::Invalid);
        }
        let bytes = STANDARD
            .decode(header.trim())
            .or_else(|_| STANDARD_NO_PAD.decode(header.trim()))
            .map_err(|_| VerifyError::Invalid)?;
        let payload: Payload = serde_json::from_slice(&bytes).map_err(|_| VerifyError::Invalid)?;
        if payload.algorithm != ALGORITHM {
            return Err(VerifyError::Invalid);
        }
        let expires = expiry_of(&payload.salt).ok_or(VerifyError::Invalid)?;
        if now_secs > expires {
            return Err(VerifyError::Invalid);
        }
        let hashed = hex::encode(digest(&payload.salt, payload.number));
        if hashed != payload.challenge {
            return Err(VerifyError::Invalid);
        }
        let mut signature = [0u8; 32];
        hex::decode_to_slice(&payload.signature, &mut signature)
            .map_err(|_| VerifyError::Invalid)?;
        // `verify_slice` compares in constant time.
        self.sign(&payload.challenge)
            .verify_slice(&signature)
            .map_err(|_| VerifyError::Invalid)?;
        self.spent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .spend(signature, expires, now_secs, self.capacity)
    }

    /// Proofs currently remembered (expired ones included until the next use).
    pub fn pending(&self) -> usize {
        self.spent
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .by_signature
            .len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: u64 = 1_700_000_000;

    fn service(max_number: u32, max_pending: usize) -> Altcha {
        let cfg = AltchaConfig {
            enabled: true,
            max_number,
            expires_secs: 60,
            max_pending,
            ..AltchaConfig::default()
        };
        Altcha::new(&cfg, None).expect("altcha")
    }

    #[test]
    fn difficulty_doubles_for_a_client_that_keeps_fetching_challenges() {
        let cfg = AltchaConfig {
            max_number: 1_000,
            escalate_after: 2,
            max_escalation: 3,
            escalation_window_secs: 100,
            ..AltchaConfig::default()
        };
        let altcha = Altcha::new(&cfg, None).expect("altcha");
        let (a, b): (IpAddr, IpAddr) = ("10.0.0.1".parse().unwrap(), "10.0.0.2".parse().unwrap());
        let sizes: Vec<u32> = (0..9)
            .map(|_| altcha.challenge_for(NOW, Some(a)).unwrap().maxnumber)
            .collect();
        assert_eq!(
            sizes,
            [
                1_000, 1_000, 2_000, 2_000, 4_000, 4_000, 8_000, 8_000, 8_000
            ]
        );
        // Other addresses and anonymous callers are unaffected.
        assert_eq!(altcha.challenge_for(NOW, Some(b)).unwrap().maxnumber, 1_000);
        assert_eq!(altcha.challenge(NOW).unwrap().maxnumber, 1_000);
        // The window ends: back to the base difficulty.
        assert_eq!(
            altcha.challenge_for(NOW + 100, Some(a)).unwrap().maxnumber,
            1_000
        );
    }

    fn solved(altcha: &Altcha, now: u64) -> (Challenge, String) {
        let c = altcha.challenge(now).expect("challenge");
        let n = c.solve().expect("solvable");
        let header = c.header_value(n);
        (c, header)
    }

    #[test]
    fn a_solved_challenge_verifies_once() {
        let altcha = service(2_000, 10);
        let (c, header) = solved(&altcha, NOW);
        assert_eq!(c.algorithm, "SHA-256");
        assert_eq!(c.maxnumber, 2_000);
        assert!(c.salt.contains("?expires="));
        assert_eq!(c.challenge.len(), 64);
        assert_eq!(altcha.verify(&header, NOW + 1), Ok(()));
        assert_eq!(altcha.verify(&header, NOW + 1), Err(VerifyError::Invalid));
        assert_eq!(altcha.pending(), 1);
    }

    #[test]
    fn the_secret_number_covers_the_whole_range() {
        let altcha = service(1_000, 10);
        let numbers: Vec<u64> = (0..300)
            .map(|_| altcha.challenge(NOW).unwrap().solve().unwrap())
            .collect();
        assert!(numbers.iter().all(|&n| n <= 1_000));
        assert!(numbers.iter().any(|&n| n < 300) && numbers.iter().any(|&n| n > 700));
    }

    #[test]
    fn challenges_expire() {
        let altcha = service(1_000, 10);
        let (c, header) = solved(&altcha, NOW);
        let expires = expiry_of(&c.salt).unwrap();
        assert_eq!(expires, NOW + 60);
        assert_eq!(
            altcha.verify(&header, expires + 1),
            Err(VerifyError::Invalid)
        );
        assert_eq!(
            altcha.verify(&header, expires),
            Ok(()),
            "valid through the last second"
        );
    }

    #[test]
    fn tampering_is_rejected() {
        let altcha = service(1_000, 10);
        let c = altcha.challenge(NOW).unwrap();
        let n = c.solve().unwrap();
        let encode = |p: &Payload| STANDARD.encode(serde_json::to_vec(p).unwrap());
        let good = Payload {
            algorithm: c.algorithm.clone(),
            challenge: c.challenge.clone(),
            number: n,
            salt: c.salt.clone(),
            signature: c.signature.clone(),
        };
        let with = |f: &dyn Fn(&mut Payload)| {
            let mut p = Payload {
                algorithm: good.algorithm.clone(),
                challenge: good.challenge.clone(),
                number: good.number,
                salt: good.salt.clone(),
                signature: good.signature.clone(),
            };
            f(&mut p);
            encode(&p)
        };
        let forged_salt = format!("{}?expires={}&", "ab".repeat(16), NOW + 60);
        let own_challenge = hex::encode(digest(&forged_salt, 5));
        let cases = [
            ("wrong number", with(&|p| p.number = (n + 1) % 1_001)),
            ("other algorithm", with(&|p| p.algorithm = "SHA-512".into())),
            (
                "longer expiry",
                with(&|p| {
                    p.salt = p
                        .salt
                        .replace(&format!("{}", NOW + 60), &format!("{}", NOW + 6_000))
                }),
            ),
            (
                "no expiry",
                with(&|p| p.salt = p.salt.split('?').next().unwrap().to_owned()),
            ),
            (
                "signature of another challenge",
                with(&|p| p.signature = altcha.challenge(NOW).unwrap().signature),
            ),
            (
                "unsigned self-made challenge",
                with(&|p| {
                    p.salt = forged_salt.clone();
                    p.challenge = own_challenge.clone();
                    p.number = 5;
                }),
            ),
            ("short signature", with(&|p| p.signature = "00".into())),
            (
                "non-hex signature",
                with(&|p| p.signature = "zz".repeat(32)),
            ),
            ("not base64", "%%%".to_owned()),
            ("not json", STANDARD.encode("nope")),
            ("empty", String::new()),
            ("oversized", "A".repeat(MAX_HEADER_BYTES + 1)),
        ];
        for (what, header) in cases {
            assert_eq!(
                altcha.verify(&header, NOW),
                Err(VerifyError::Invalid),
                "{what}"
            );
        }
        assert_eq!(altcha.pending(), 0, "failed proofs spend nothing");
        assert_eq!(
            altcha.verify(&encode(&good), NOW),
            Ok(()),
            "the untouched proof still works"
        );
    }

    #[test]
    fn digits_of_the_number_cannot_extend_the_expiry() {
        let altcha = service(1_000, 10);
        let (c, number) = std::iter::repeat_with(|| altcha.challenge(NOW).unwrap())
            .find_map(|c| c.solve().filter(|n| *n >= 100).map(|n| (c, n)))
            .unwrap();
        // The same bytes are hashed, split elsewhere between salt and number.
        let digits = number.to_string();
        let spliced = Challenge {
            salt: format!("{}{}", c.salt, &digits[..1]),
            ..c.clone()
        };
        let rest = digits[1..].parse::<u64>().unwrap();
        for salt in [
            spliced.salt.clone(),
            c.salt.replace('&', &digits[..1]),
            c.salt.trim_end_matches('&').to_owned(),
        ] {
            let forged = Challenge { salt, ..c.clone() };
            assert_eq!(
                altcha.verify(&forged.header_value(rest), NOW),
                Err(VerifyError::Invalid)
            );
        }
        assert_eq!(altcha.verify(&c.header_value(number), NOW), Ok(()));
    }

    #[test]
    fn another_key_cannot_verify() {
        let (_, header) = solved(&service(1_000, 10), NOW);
        assert_eq!(
            service(1_000, 10).verify(&header, NOW),
            Err(VerifyError::Invalid)
        );
    }

    #[test]
    fn a_configured_key_is_shared_and_must_be_long_enough() {
        let cfg = AltchaConfig {
            max_number: 1_000,
            ..AltchaConfig::default()
        };
        let key = Secret::new("k".repeat(ALTCHA_KEY_MIN_BYTES));
        let (a, b) = (
            Altcha::new(&cfg, Some(&key)).unwrap(),
            Altcha::new(&cfg, Some(&key)).unwrap(),
        );
        let (_, header) = solved(&a, NOW);
        assert_eq!(
            b.verify(&header, NOW),
            Ok(()),
            "instances with one key agree"
        );
        assert!(matches!(
            Altcha::new(&cfg, Some(&Secret::new("short"))),
            Err(KeyError::TooShort)
        ));
    }

    #[test]
    fn padded_and_unpadded_base64_are_accepted() {
        let altcha = service(1_000, 10);
        let (_, header) = solved(&altcha, NOW);
        let unpadded = header.trim_end_matches('=').to_owned();
        assert_eq!(altcha.verify(&unpadded, NOW), Ok(()));
    }

    #[test]
    fn the_replay_set_is_bounded_and_pruned() {
        let altcha = service(1_000, 2);
        let (_, first) = solved(&altcha, NOW);
        let (_, second) = solved(&altcha, NOW);
        let (_, third) = solved(&altcha, NOW);
        assert_eq!(altcha.verify(&first, NOW), Ok(()));
        assert_eq!(altcha.verify(&second, NOW), Ok(()));
        assert_eq!(altcha.verify(&third, NOW), Err(VerifyError::Busy));
        assert_eq!(altcha.pending(), 2, "a refusal never grows the set");
        // The refused proof was not spent, and expired entries make room.
        let (_, fresh) = solved(&altcha, NOW + 100);
        assert_eq!(altcha.verify(&fresh, NOW + 100), Ok(()));
        assert_eq!(altcha.pending(), 1);
    }
}
