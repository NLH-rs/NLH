//! Command line entry point for serving, operating, and replaying NLH games.

use std::{path::PathBuf, process::ExitCode};

use clap::{Parser, Subcommand};

use crate::{
    agent, app,
    config::{Config, ENV_BIND, LoadError, Secrets},
    hand_video, healthcheck,
};

/// nlh: a no-limit hold'em server for cash tables and tournaments.
#[derive(Debug, Parser)]
#[command(name = "nlh", version, about)]
pub struct Cli {
    /// Configuration file. Without it: $NLH_CONFIG, then ./nlh.toml if it
    /// exists, else the built-in defaults. $NLH_BIND overrides server.bind.
    #[arg(short, long, global = true, value_name = "FILE")]
    pub config: Option<PathBuf>,
    /// What to do (default: serve).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the server (the default).
    Serve,
    /// Validate the configuration and the secrets in the environment, then exit.
    CheckConfig,
    /// Probe a health endpoint over plain HTTP; exit 0 when it answers 200.
    /// Used by the container HEALTHCHECK.
    Healthcheck {
        /// URL to probe (default: http://<bound IP of $NLH_BIND>:<its port>/healthz, or
        /// 127.0.0.1 for a wildcard bind; port 8080 when $NLH_BIND is unset or unparsable).
        url: Option<String>,
    },
    /// Run a poker agent in one play-chip cash game.
    #[command(after_help = agent::ENV_HELP)]
    Agent(agent::Options),
    /// Render a completed poker hand as SVG, PNG, or MP4 (MP4 requires FFmpeg).
    #[command(visible_alias = "render-hand")]
    Hand(hand_video::Options),
}

fn env(name: &str) -> Option<String> {
    std::env::var(name).ok()
}

fn load(cli: &Cli) -> Result<(Config, Secrets), LoadError> {
    let cfg = Config::load(cli.config.as_deref(), &env)?;
    let secrets = Secrets::load(&env)?;
    secrets.check(&cfg)?;
    Ok((cfg, secrets))
}

/// Entry point used by `main`.
pub fn main() -> ExitCode {
    let cli = Cli::parse();
    match cli.command {
        Some(Command::Agent(options)) => match agent::run(options) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("agent: {e}");
                ExitCode::FAILURE
            }
        },
        Some(Command::Hand(options)) => match hand_video::run(options, cli.config.as_deref()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(e) => {
                eprintln!("hand: {e}");
                ExitCode::FAILURE
            }
        },
        Some(Command::Healthcheck { ref url }) => {
            let url = url
                .clone()
                .unwrap_or_else(|| healthcheck::default_url(env(ENV_BIND).as_deref()));
            match healthcheck::probe(&url) {
                Ok(()) => ExitCode::SUCCESS,
                Err(e) => {
                    eprintln!("healthcheck {url}: {e}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(Command::CheckConfig) => match load(&cli) {
            Ok((cfg, secrets)) => {
                println!(
                    "configuration OK: {} asset(s), {} cash preset(s), {} tournament template(s), payout worker {}, admin API {}",
                    cfg.assets.len(),
                    cfg.lobby.cash.len(),
                    cfg.lobby.tournaments.len(),
                    if secrets.payout_active(&cfg) {
                        "on"
                    } else {
                        "off"
                    },
                    if secrets.admin_token.is_some() {
                        "on"
                    } else {
                        "off"
                    },
                );
                ExitCode::SUCCESS
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
        Some(Command::Serve) | None => match load(&cli) {
            Ok((cfg, secrets)) => {
                app::init_tracing(cfg.server.log_format);
                match app::run(cfg, secrets) {
                    Ok(()) => ExitCode::SUCCESS,
                    Err(e) => {
                        tracing::error!(error = %e, "fatal");
                        eprintln!("error: {e}");
                        ExitCode::FAILURE
                    }
                }
            }
            Err(e) => {
                eprintln!("error: {e}");
                ExitCode::FAILURE
            }
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_the_documented_forms() {
        let cli = Cli::try_parse_from(["nlh"]).expect("bare");
        assert!(cli.command.is_none() && cli.config.is_none());
        let cli = Cli::try_parse_from(["nlh", "--config", "a.toml"]).expect("config only");
        assert_eq!(cli.config.as_deref(), Some(std::path::Path::new("a.toml")));
        let cli = Cli::try_parse_from(["nlh", "serve", "-c", "b.toml"]).expect("serve");
        assert!(matches!(cli.command, Some(Command::Serve)));
        assert_eq!(cli.config.as_deref(), Some(std::path::Path::new("b.toml")));
        let cli =
            Cli::try_parse_from(["nlh", "check-config", "--config", "c.toml"]).expect("check");
        assert!(matches!(cli.command, Some(Command::CheckConfig)));
        let cli = Cli::try_parse_from(["nlh", "healthcheck"]).expect("hc");
        assert!(matches!(
            cli.command,
            Some(Command::Healthcheck { url: None })
        ));
        let cli = Cli::try_parse_from(["nlh", "healthcheck", "http://x:1/y"]).expect("hc url");
        assert!(matches!(
            cli.command,
            Some(Command::Healthcheck { url: Some(ref u) }) if u == "http://x:1/y"
        ));
        assert!(Cli::try_parse_from(["nlh", "bogus"]).is_err());
    }

    #[test]
    fn hand_requires_positional_input_and_named_output() {
        assert!(matches!(
            Cli::try_parse_from([
                "nlh",
                "hand",
                "hand.json",
                "-o",
                "hand.mp4",
                "--mute",
                "--force",
                "--lang",
                "es",
                "--commentary",
                "notes.json",
            ])
            .unwrap()
            .command,
            Some(Command::Hand(_))
        ));
        for subcommand in ["hand", "render-hand"] {
            assert!(matches!(
                Cli::try_parse_from([
                    "nlh",
                    subcommand,
                    "hand.json",
                    "-o",
                    "hand.mp4",
                    "--presentation",
                    "players.json",
                ])
                .unwrap()
                .command,
                Some(Command::Hand(_))
            ));
        }
        for args in [
            vec!["nlh", "hand", "hand.json"],
            vec!["nlh", "hand", "-o", "hand.mp4"],
            vec!["nlh", "hand", "hand.json", "hand.mp4"],
        ] {
            assert!(Cli::try_parse_from(args).is_err());
        }
    }
}
