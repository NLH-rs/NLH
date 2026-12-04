//! `deploy-token`: compile TestToken.sol with solc (fallback: committed .bin) and deploy it.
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
