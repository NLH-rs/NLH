//! JSON helpers (the table/tournament views are read tolerantly) and address helpers.
use crate::rpc::keccak;
use rand::{Rng, RngExt};
use serde_json::Value;

pub fn str_at<'a>(v: &'a Value, keys: &[&str]) -> Option<&'a str> {
    keys.iter().find_map(|k| v.get(*k).and_then(Value::as_str))
}

/// An id that may be a plain string or nested as `{ "id": ... }` under one of the keys.
pub fn id_at(v: &Value, keys: &[&str]) -> Option<String> {
    for k in keys {
        match v.get(*k) {
            Some(Value::String(s)) => return Some(s.clone()),
            Some(o @ Value::Object(_)) => {
                if let Some(s) = o.get("id").and_then(Value::as_str) {
                    return Some(s.to_string());
                }
            }
            _ => {}
        }
    }
    None
}

pub fn u64_at(v: &Value, keys: &[&str]) -> Option<u64> {
    keys.iter().find_map(|k| match v.get(*k)? {
        Value::Number(n) => n.as_u64(),
        Value::String(s) => s.parse().ok(),
        _ => None,
    })
}

pub fn u128_at(v: &Value, keys: &[&str]) -> Option<u128> {
    keys.iter().find_map(|k| match v.get(*k)? {
        Value::Number(n) => n.as_u64().map(u128::from),
        Value::String(s) => s.parse().ok(),
        _ => None,
    })
}

/// The elements of a JSON array response (empty when the value is not an array).
pub fn list(v: &Value) -> Vec<Value> {
    v.as_array().cloned().unwrap_or_default()
}

pub fn random_address(rng: &mut impl Rng) -> String {
    let mut b = [0u8; 20];
    rng.fill_bytes(&mut b);
    format!("0x{}", hex::encode(b))
}

/// EIP-55 mixed-case checksum encoding of a 0x address.
pub fn checksum(addr: &str) -> String {
    let lower = addr.trim_start_matches("0x").to_lowercase();
    let h = hex::encode(keccak(lower.as_bytes()));
    let mut out = String::from("0x");
    for (c, hc) in lower.chars().zip(h.chars()) {
        if c.is_ascii_alphabetic() && hc.to_digit(16).unwrap_or(0) >= 8 {
            out.push(c.to_ascii_uppercase());
        } else {
            out.push(c);
        }
    }
    out
}

/// A valid address in a random accepted spelling (lowercase or EIP-55).
pub fn spell(addr: &str, rng: &mut impl Rng) -> String {
    if rng.random_bool(0.5) {
        addr.to_lowercase()
    } else {
        checksum(addr)
    }
}

/// Flips the case of one letter so that a mixed-case address fails its checksum.
pub fn break_checksum(addr: &str) -> Option<String> {
    let mut chars: Vec<char> = checksum(addr).chars().collect();
    let i = chars.iter().position(|c| c.is_ascii_alphabetic())?;
    chars[i] = if chars[i].is_ascii_uppercase() {
        chars[i].to_ascii_lowercase()
    } else {
        chars[i].to_ascii_uppercase()
    };
    Some(chars.into_iter().collect())
}

/// Finds every boolean that looks like an invariant flag anywhere in a JSON document.
pub fn invariant_flags(v: &Value, path: &str, out: &mut Vec<(String, bool)>) {
    match v {
        Value::Object(m) => {
            for (k, x) in m {
                let p = format!("{path}/{k}");
                if let Value::Bool(b) = x {
                    let kl = k.to_lowercase();
                    if kl == "ok" || kl.contains("invariant") {
                        out.push((p.clone(), *b));
                    }
                }
                invariant_flags(x, &p, out);
            }
        }
        Value::Array(a) => {
            for (i, x) in a.iter().enumerate() {
                invariant_flags(x, &format!("{path}[{i}]"), out);
            }
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eip55_known_vectors() {
        assert_eq!(
            checksum("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed"),
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed"
        );
        assert_ne!(
            break_checksum("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed").unwrap(),
            checksum("0x5aaeb6053f3e94c9b9a09f33669435e7ef1beaed")
        );
    }

    #[test]
    fn invariant_search() {
        let v = serde_json::json!({"assets":{"eth":{"invariant_ok":true}},"ok":false});
        let mut f = vec![];
        invariant_flags(&v, "", &mut f);
        assert_eq!(f.len(), 2);
        assert!(f.iter().any(|(_, b)| !b));
    }
}
