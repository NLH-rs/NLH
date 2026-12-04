//! EVM address parsing (EIP-55) and normalization.

use alloy_primitives::Address;

/// Why an address string was rejected.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum AddressError {
    /// Not `0x` followed by 40 hex digits.
    #[error("invalid address: expected 0x followed by 40 hex digits")]
    Format,
    /// Mixed-case address whose EIP-55 checksum does not match.
    #[error("invalid address: EIP-55 checksum mismatch")]
    Checksum,
}

/// Parses `0x` + 40 hex digits. All-lowercase is accepted as is; anything with
/// uppercase hex letters must carry a valid EIP-55 checksum.
pub fn parse_address(s: &str) -> Result<Address, AddressError> {
    let digits = s.strip_prefix("0x").ok_or(AddressError::Format)?;
    if digits.len() != 40 || !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(AddressError::Format);
    }
    let mut bytes = [0u8; 20];
    hex::decode_to_slice(digits, &mut bytes).map_err(|_| AddressError::Format)?;
    let addr = Address::from(bytes);
    if digits.bytes().any(|b| b.is_ascii_uppercase()) && addr.to_checksum(None) != s {
        return Err(AddressError::Checksum);
    }
    Ok(addr)
}

/// Lowercase `0x` form used for storage and comparison.
pub fn to_lower_hex(a: &Address) -> String {
    format!("0x{}", hex::encode(a.as_slice()))
}

/// Validates and returns the lowercase storage form.
pub fn normalize_address(s: &str) -> Result<String, AddressError> {
    parse_address(s).map(|a| to_lower_hex(&a))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn eip55_spec_vectors() {
        for v in [
            "0x5aAeb6053F3E94C9b9A09f33669435E7Ef1BeAed",
            "0xfB6916095ca1df60bB79Ce92cE3Ea74c37c5d359",
            "0xdbF03B407c01E7cD3CBea99509d93f8DDDC8C6FB",
            "0xD1220A0cf47c7B9Be7A2E6BA89F429762e7b9aDb",
        ] {
            let a = parse_address(v).expect("checksummed address parses");
            assert_eq!(a.to_checksum(None), v);
            assert_eq!(parse_address(&v.to_lowercase()), Ok(a));
            assert_eq!(
                normalize_address(v).as_deref(),
                Ok(v.to_lowercase().as_str())
            );
        }
    }

    #[test]
    fn rejects_bad_checksum_and_format() {
        // flip the case of one letter of a valid checksummed address
        let bad = "0x5AAeb6053F3E94C9b9A09f33669435E7Ef1BeAed";
        assert_eq!(parse_address(bad), Err(AddressError::Checksum));
        let upper = format!("0x{}", "5AAEB6053F3E94C9B9A09F33669435E7EF1BEAED");
        assert_eq!(parse_address(&upper), Err(AddressError::Checksum));
        for s in [
            "",
            "0x",
            "5aaeb6053f3e94c9b9a09f33669435e7ef1beaed",
            "0x12",
            "0xzz".repeat(20).as_str(),
        ] {
            assert_eq!(parse_address(s), Err(AddressError::Format), "{s}");
        }
        assert_eq!(
            parse_address(&format!("0x{}", "1".repeat(41))),
            Err(AddressError::Format)
        );
    }
}
