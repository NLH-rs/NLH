//! EIP-1559 transfer construction and signing (native and ERC-20).

use alloy_consensus::{SignableTransaction, TxEip1559};
use alloy_eips::eip2718::Encodable2718;
use alloy_primitives::{Address, B256, Bytes, TxKind, U256};
use alloy_signer::SignerSync;
use alloy_signer_local::PrivateKeySigner;

/// `transfer(address,uint256)` selector.
pub const ERC20_TRANSFER_SELECTOR: [u8; 4] = [0xa9, 0x05, 0x9c, 0xbb];
/// `balanceOf(address)` selector.
pub const ERC20_BALANCE_OF_SELECTOR: [u8; 4] = [0x70, 0xa0, 0x82, 0x31];

/// Problems with the configured private key or while signing.
#[derive(Debug, thiserror::Error)]
pub enum SignError {
    /// Key is not `0x` + 64 hex digits or not a valid secp256k1 scalar.
    #[error("private key must be 0x followed by 64 hex digits (valid secp256k1 scalar)")]
    BadKey,
    /// The signer failed.
    #[error("signing failed: {0}")]
    Signer(String),
}

/// Parses a `0x` + 64 hex private key. The error never contains the key.
pub fn parse_private_key(s: &str) -> Result<PrivateKeySigner, SignError> {
    let digits = s.strip_prefix("0x").ok_or(SignError::BadKey)?;
    let mut bytes = [0u8; 32];
    hex::decode_to_slice(digits, &mut bytes).map_err(|_| SignError::BadKey)?;
    PrivateKeySigner::from_bytes(&B256::from(bytes)).map_err(|_| SignError::BadKey)
}

/// What is transferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TransferAsset {
    /// Native coin.
    Native,
    /// ERC-20 token at this contract.
    Erc20(Address),
}

/// Everything needed to build one transfer transaction.
#[derive(Debug, Clone, Copy)]
pub struct TransferRequest {
    /// EIP-155 chain id.
    pub chain_id: u64,
    /// Sender nonce.
    pub nonce: u64,
    /// Asset to move.
    pub asset: TransferAsset,
    /// Recipient of the funds.
    pub recipient: Address,
    /// Amount in base units.
    pub amount: U256,
    /// Gas limit.
    pub gas_limit: u64,
    /// `maxFeePerGas` in wei.
    pub max_fee_per_gas: u128,
    /// `maxPriorityFeePerGas` in wei.
    pub max_priority_fee_per_gas: u128,
}

/// A signed, EIP-2718 encoded transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SignedTx {
    /// Raw bytes for `eth_sendRawTransaction`.
    pub raw: Vec<u8>,
    /// Transaction hash.
    pub hash: B256,
}

/// ABI calldata of `transfer(to, amount)`.
pub fn erc20_transfer_calldata(to: Address, amount: U256) -> Bytes {
    let mut data = Vec::with_capacity(68);
    data.extend_from_slice(&ERC20_TRANSFER_SELECTOR);
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(to.as_slice());
    data.extend_from_slice(&amount.to_be_bytes::<32>());
    data.into()
}

/// ABI calldata of `balanceOf(owner)`.
pub fn erc20_balance_of_calldata(owner: Address) -> Bytes {
    let mut data = Vec::with_capacity(36);
    data.extend_from_slice(&ERC20_BALANCE_OF_SELECTOR);
    data.extend_from_slice(&[0u8; 12]);
    data.extend_from_slice(owner.as_slice());
    data.into()
}

/// The call a transfer makes: `(to, value, input)`.
pub fn transfer_call(
    asset: TransferAsset,
    recipient: Address,
    amount: U256,
) -> (Address, U256, Bytes) {
    match asset {
        TransferAsset::Native => (recipient, amount, Bytes::new()),
        TransferAsset::Erc20(contract) => (
            contract,
            U256::ZERO,
            erc20_transfer_calldata(recipient, amount),
        ),
    }
}

/// Builds the unsigned transaction.
pub fn build_transfer(req: &TransferRequest) -> TxEip1559 {
    let (to, value, input) = transfer_call(req.asset, req.recipient, req.amount);
    TxEip1559 {
        chain_id: req.chain_id,
        nonce: req.nonce,
        gas_limit: req.gas_limit,
        max_fee_per_gas: req.max_fee_per_gas,
        max_priority_fee_per_gas: req.max_priority_fee_per_gas,
        to: TxKind::Call(to),
        value,
        access_list: Default::default(),
        input,
    }
}

/// Signs a transaction and returns its raw encoding and hash.
pub fn sign_tx(tx: TxEip1559, signer: &PrivateKeySigner) -> Result<SignedTx, SignError> {
    let sig = signer
        .sign_hash_sync(&tx.signature_hash())
        .map_err(|e| SignError::Signer(e.to_string()))?;
    let signed = tx.into_signed(sig);
    Ok(SignedTx {
        raw: signed.encoded_2718(),
        hash: *signed.hash(),
    })
}

#[cfg(test)]
mod tests {
    use alloy_consensus::{Transaction, TxEnvelope, transaction::SignerRecoverable};
    use alloy_eips::eip2718::Decodable2718;
    use alloy_primitives::address;

    use super::*;

    /// Foundry/anvil development account #0.
    const KEY0: &str = "0xac0974bec39a17e36ba4a6b4d238ff944bacb478cbed5efcae784d7bf4f2ff80";
    const ADDR0: Address = address!("f39Fd6e51aad88F6F4ce6aB8827279cffFb92266");

    fn req(asset: TransferAsset) -> TransferRequest {
        TransferRequest {
            chain_id: 31337,
            nonce: 7,
            asset,
            recipient: address!("70997970C51812dc3A010C7d01b50e0d17dc79C8"),
            amount: U256::from(1_000_000_000_000_000_000u128),
            gas_limit: 21_000,
            max_fee_per_gas: 2_000_000_000,
            max_priority_fee_per_gas: 1_000_000_000,
        }
    }

    #[test]
    fn key_parsing() {
        assert_eq!(parse_private_key(KEY0).expect("key").address(), ADDR0);
        for bad in [
            "",
            "0x",
            "ac09",
            &KEY0[2..],
            &format!("{KEY0}00"),
            &format!("0x{}", "0".repeat(64)),
        ] {
            let err = parse_private_key(bad).expect_err("bad key");
            assert!(
                bad.len() < 10 || !err.to_string().contains(bad),
                "error must not echo the key"
            );
        }
    }

    #[test]
    fn signs_native_transfer_and_recovers_sender() {
        let signer = parse_private_key(KEY0).expect("key");
        let r = req(TransferAsset::Native);
        let signed = sign_tx(build_transfer(&r), &signer).expect("sign");
        assert_eq!(signed.raw[0], 0x02, "EIP-1559 type byte");
        let env = TxEnvelope::decode_2718(&mut signed.raw.as_slice()).expect("decode");
        assert_eq!(env.recover_signer().expect("recover"), ADDR0);
        assert_eq!(*env.tx_hash(), signed.hash);
        assert_eq!(env.nonce(), 7);
        assert_eq!(env.chain_id(), Some(31337));
        assert_eq!(env.to(), Some(r.recipient));
        assert_eq!(env.value(), r.amount);
        // Deterministic (RFC 6979): signing twice yields the same bytes.
        assert_eq!(sign_tx(build_transfer(&r), &signer).expect("sign"), signed);
    }

    #[test]
    fn signs_erc20_transfer() {
        let signer = parse_private_key(KEY0).expect("key");
        let token = address!("dAC17F958D2ee523a2206206994597C13D831ec7");
        let r = req(TransferAsset::Erc20(token));
        let signed = sign_tx(build_transfer(&r), &signer).expect("sign");
        let env = TxEnvelope::decode_2718(&mut signed.raw.as_slice()).expect("decode");
        assert_eq!(env.recover_signer().expect("recover"), ADDR0);
        assert_eq!(env.to(), Some(token));
        assert_eq!(env.value(), U256::ZERO);
        let input = env.input().to_vec();
        assert_eq!(input.len(), 68);
        assert_eq!(&input[..4], &[0xa9, 0x05, 0x9c, 0xbb]);
        assert_eq!(&input[16..36], r.recipient.as_slice());
        assert_eq!(U256::from_be_slice(&input[36..]), r.amount);
    }

    #[test]
    fn calldata_matches_known_encoding() {
        let owner = address!("70997970C51812dc3A010C7d01b50e0d17dc79C8");
        let d = erc20_balance_of_calldata(owner);
        assert_eq!(
            hex::encode(&d),
            "70a0823100000000000000000000000070997970c51812dc3a010c7d01b50e0d17dc79c8"
        );
        let t = erc20_transfer_calldata(owner, U256::from(1u8));
        assert_eq!(
            hex::encode(&t),
            "a9059cbb00000000000000000000000070997970c51812dc3a010c7d01b50e0d17dc79c8\
             0000000000000000000000000000000000000000000000000000000000000001"
        );
    }
}
