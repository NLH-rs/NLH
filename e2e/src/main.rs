#![allow(dead_code)] // harness structs mirror the wire formats even where fields are unused
mod bootstrap;
mod deploy;
mod keys;
mod rpc;
mod sim;

use anyhow::Result;
use clap::{Parser, Subcommand};
use std::{path::PathBuf, time::Duration};

#[derive(Parser)]
#[command(
    name = "nlh-e2e",
    about = "End-to-end harness for the nlh poker server"
)]
struct Cli {
    #[command(subcommand)]
    cmd: Cmd,
}

#[derive(Subcommand)]
enum Cmd {
    /// Print the i-th Anvil dev account (secret key and address) as KEY=VALUE lines.
    AnvilKey {
        #[arg(long)]
        index: u32,
    },
    /// Compile and deploy contracts/TestToken.sol; prints the lowercase address on stdout.
    DeployToken {
        #[arg(long, env = "ANVIL_URL", default_value = "http://127.0.0.1:8545")]
        anvil_url: String,
        #[arg(long, default_value = "contracts")]
        contracts: PathBuf,
        /// solc binary (default: $SOLC or `solc`; falls back to the committed TestToken.bin).
        #[arg(long)]
        solc: Option<String>,
        /// Extra address to mint 1e15 TUSD base units to (the hot wallet and payers are always funded).
        #[arg(long)]
        mint_to: Vec<String>,
    },
    /// Deploy Payroof's deposit factory; prints its lowercase address on stdout.
    DeployFactory {
        #[arg(long, env = "ANVIL_URL", default_value = "http://127.0.0.1:8545")]
        anvil_url: String,
        #[arg(long, default_value = "contracts")]
        contracts: PathBuf,
    },
    /// Randomized end-to-end simulation against a running stack.
    Simulate(sim::SimArgs),
    /// Create the Payroof project and webhook; writes KEY=VALUE lines to --out.
    BootstrapPayroof {
        #[arg(long, env = "PAYROOF_URL", default_value = "http://127.0.0.1:8080")]
        payroof_url: String,
        #[arg(long, default_value = "nlh-e2e")]
        project: String,
        /// How the project makes addresses.
        #[arg(long, value_enum, default_value_t = bootstrap::Mode::Create2)]
        mode: bootstrap::Mode,
        #[arg(long, default_value = "http://nlh:8080/v1/payroof/webhook")]
        webhook_url: String,
        #[arg(long)]
        out: PathBuf,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    match Cli::parse().cmd {
        Cmd::AnvilKey { index } => {
            let a = keys::anvil_account(index)?;
            println!(
                "ANVIL_{index}_KEY={}\nANVIL_{index}_ADDRESS={}",
                a.secret_hex, a.address
            );
        }
        Cmd::DeployToken {
            anvil_url,
            contracts,
            solc,
            mint_to,
        } => {
            let rpc = rpc::Rpc::new(&anvil_url);
            let mut mint = vec![(
                keys::anvil_account(keys::HOT_WALLET)?.address,
                10u128.pow(15),
            )];
            for i in 1..=keys::PAYERS {
                mint.push((keys::anvil_account(i)?.address, 10u128.pow(15)));
            }
            mint.extend(mint_to.into_iter().map(|a| (a, 10u128.pow(15))));
            let d = deploy::deploy(&rpc, contracts, solc.as_deref(), &mint).await?;
            println!("{}", d.address);
        }
        Cmd::DeployFactory {
            anvil_url,
            contracts,
        } => {
            let rpc = rpc::Rpc::new(&anvil_url);
            println!("{}", deploy::deploy_factory(&rpc, &contracts).await?);
        }
        Cmd::Simulate(args) => {
            if !sim::run(args).await? {
                std::process::exit(1);
            }
        }
        Cmd::BootstrapPayroof {
            payroof_url,
            project,
            mode,
            webhook_url,
            out,
        } => {
            let b = tokio::time::timeout(
                Duration::from_secs(180),
                bootstrap::bootstrap(&payroof_url, &project, mode, &webhook_url),
            )
            .await??;
            let text = format!(
                "PAYROOF_PROJECT_ID={}\nNLH_PAYROOF_TOKEN={}\nNLH_PAYROOF_WEBHOOK_SECRET={}\nPAYROOF_WEBHOOK_ID={}\nPAYROOF_TEST_MNEMONIC=\"{}\"\nPAYROOF_RECOVERY_SECRET={}\n",
                b.project_id,
                b.token,
                b.webhook_secret,
                b.webhook_id,
                b.mnemonic,
                b.recovery_secret_hex
            );
            std::fs::write(&out, text)?;
            eprintln!("bootstrapped project {} -> {}", b.project_id, out.display());
        }
    }
    Ok(())
}
