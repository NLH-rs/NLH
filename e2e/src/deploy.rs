//! `deploy-token`: compile TestToken.sol with solc (fallback: committed .bin) and deploy it.
//! `deploy-factory`: deploy Payroof's deposit factory, which `create2` projects need.
use crate::{
    keys,
    rpc::{self, Rpc},
};
use anyhow::{Context, Result, bail};
use std::{
    path::{Path, PathBuf},
    process::Stdio,
    time::Duration,
};

pub async fn compile(contracts: &Path, solc: Option<&str>) -> Result<String> {
    let src = contracts.join("TestToken.sol");
    let solc = solc
        .map(str::to_string)
        .or_else(|| std::env::var("SOLC").ok())
        .unwrap_or_else(|| "solc".into());
    let out = tokio::process::Command::new(&solc)
        .args(["--bin", "--optimize", "--no-cbor-metadata"])
        .arg(&src)
        .stderr(Stdio::piped())
        .output()
        .await;
    match out {
        Ok(o) if o.status.success() => {
            let text = String::from_utf8_lossy(&o.stdout);
            let bin = text
                .lines()
                .rev()
                .find(|l| !l.trim().is_empty())
                .unwrap_or("")
                .trim()
                .to_string();
            if bin.is_empty() || hex::decode(&bin).is_err() {
                bail!("could not parse solc output");
            }
            eprintln!("compiled TestToken.sol with {solc}");
            Ok(bin)
        }
        Ok(o) => bail!("{solc} failed: {}", String::from_utf8_lossy(&o.stderr)),
        Err(e) => {
            eprintln!("solc not usable ({e}); using committed contracts/TestToken.bin");
            let bin = std::fs::read_to_string(contracts.join("TestToken.bin"))
                .context("TestToken.bin")?;
            Ok(bin.trim().to_string())
        }
    }
}

pub struct Deployed {
    pub address: String,
}

pub async fn deploy(
    rpc: &Rpc,
    contracts: PathBuf,
    solc: Option<&str>,
    mint: &[(String, u128)],
) -> Result<Deployed> {
    rpc.wait_ready(Duration::from_secs(60)).await?;
    let code = hex::decode(compile(&contracts, solc).await?)?;
    let deployer = keys::anvil_account(0)?.address;
    let hash = rpc.send(&deployer, None, 0, &code).await?;
    let receipt = rpc.wait_ok(&hash, Duration::from_secs(60)).await?;
    let address = receipt["contractAddress"]
        .as_str()
        .context("no contractAddress")?
        .to_lowercase();
    for (to, amount) in mint {
        let data = rpc::call_addr_amount("mint(address,uint256)", to, *amount)?;
        let h = rpc.send(&deployer, Some(&address), 0, &data).await?;
        rpc.wait_ok(&h, Duration::from_secs(60)).await?;
    }
    Ok(Deployed { address })
}

/// The deterministic deployment proxy every Anvil chain starts with
/// (<https://github.com/Arachnid/deterministic-deployment-proxy>).
const DEPLOY_PROXY: &str = "0x4e59b44847b379578588920ca78fbf26c0b4956c";
/// The salt of Payroof's factory (`contracts/script/Deploy.s.sol` in its repository).
const FACTORY_SALT: &[u8] = b"payroof.factory.v1";

/// Deploys the factory as Payroof does on every chain and returns its address.
/// `contracts/PayroofFactory.hex` is a copy of Payroof's `contracts/factory.creation.hex`.
pub async fn deploy_factory(rpc: &Rpc, contracts: &Path) -> Result<String> {
    rpc.wait_ready(Duration::from_secs(60)).await?;
    let code = std::fs::read_to_string(contracts.join("PayroofFactory.hex"))
        .context("PayroofFactory.hex")?;
    let code = hex::decode(code.trim().trim_start_matches("0x"))?;
    let salt = rpc::keccak(FACTORY_SALT);
    let proxy = hex::decode(&DEPLOY_PROXY[2..])?;
    let hash = rpc::keccak(&[&[0xff][..], &proxy, &salt, &rpc::keccak(&code)].concat());
    let address = format!("0x{}", hex::encode(&hash[12..]));
    let deployer = keys::anvil_account(0)?.address;
    let tx = rpc
        .send(
            &deployer,
            Some(DEPLOY_PROXY),
            0,
            &[&salt[..], &code].concat(),
        )
        .await?;
    rpc.wait_ok(&tx, Duration::from_secs(60)).await?;
    let deployed = rpc
        .call("eth_getCode", serde_json::json!([address, "latest"]))
        .await?;
    if deployed.as_str().is_none_or(|c| c.len() <= 2) {
        bail!("the factory did not appear at {address}");
    }
    Ok(address)
}
