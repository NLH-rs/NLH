//! Anvil dev accounts (default mnemonic) and BIP-32 helpers.
use anyhow::{Result, anyhow};
use bip32::{DerivationPath, XPrv};
use sha3::{Digest, Keccak256};

pub const ANVIL_MNEMONIC: &str = "test test test test test test test test test test test junk";

pub struct Account {
    pub index: u32,
    pub secret_hex: String,
    pub address: String,
}

pub fn address_of(xprv: &XPrv) -> String {
    let point = xprv.public_key().public_key().to_sec1_point(false);
    let hash = Keccak256::digest(&point.as_bytes()[1..]);
    format!("0x{}", hex::encode(&hash[12..]))
}

/// The i-th Anvil dev account: m/44'/60'/0'/0/i of the well-known test mnemonic.
pub fn anvil_account(index: u32) -> Result<Account> {
    let m = bip39::Mnemonic::parse(ANVIL_MNEMONIC)?;
    let seed = m.to_seed("");
    let path: DerivationPath = format!("m/44'/60'/0'/0/{index}")
        .parse()
        .map_err(|e| anyhow!("{e}"))?;
    let xprv = XPrv::derive_from_path(&seed, &path).map_err(|e| anyhow!("{e}"))?;
    Ok(Account {
        index,
        secret_hex: format!("0x{}", hex::encode(xprv.private_key().to_bytes())),
        address: address_of(&xprv),
    })
}

/// Accounts used by the harness (all unlocked on Anvil):
///  0 deployer, 1..=PAYERS the players' funding wallets, HOT_WALLET the nlh payout key.
pub const PAYERS: u32 = 16;
pub const HOT_WALLET: u32 = 49;
