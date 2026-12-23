//! Command line entry point for serving, operating, and replaying NLH games.

use std::{path::PathBuf, process::ExitCode};

use clap::{
    CommandFactory, Parser, Subcommand,
    builder::styling::{AnsiColor, Styles},
};
use clap_complete::Shell;

use crate::{
    agent, app,
    config::{Config, ENV_BIND, LoadError, Secrets},
    hand_video, healthcheck,
};

const STYLES: Styles = Styles::styled()
    .header(AnsiColor::Yellow.on_default().bold())
    .usage(AnsiColor::Yellow.on_default().bold())
    .literal(AnsiColor::Green.on_default().bold())
    .placeholder(AnsiColor::Cyan.on_default());

const AFTER_HELP: &str = "\
Examples:
  nlh serve --config nlh.toml
  nlh check-config --config nlh.toml
  nlh hand https://poker.example.com/hand/<uuid> -o replay.mp4
  nlh agent --goal \"Play 100 hands at a 9-max table and leave\"
  nlh completions zsh > ~/.zfunc/_nlh

Exit status: 0 success, 1 error, 2 wrong usage; `nlh agent` also has its own.
Documentation: https://nlh-rs.github.io/NLH/";

/// The command line.
#[derive(Debug, Parser)]
#[command(name = "nlh", version, about = "No-limit hold'em: the server, an agent that plays, and hand videos.", after_help = AFTER_HELP, styles = STYLES, max_term_width = 100)]
pub struct Cli {
    /// Configuration file. Without it: $NLH_CONFIG, then ./nlh.toml if it
    /// exists, else the built-in defaults.
    #[arg(short, long, global = true, value_name = "FILE")]
    pub config: Option<PathBuf>,
    /// What to do (default: serve).
    #[command(subcommand)]
    pub command: Option<Command>,
}

/// Subcommands.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run the server (the default). $NLH_BIND overrides server.bind.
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
    /// Play cash games unattended, towards a goal or a limit.
    #[command(after_help = agent::AFTER_HELP)]
    Agent(agent::Options),
    /// Turn a completed hand into a video, or one step of it into a picture.
    #[command(after_help = hand_video::AFTER_HELP)]
    Hand(hand_video::Options),
    /// Print a completion script for your shell.
    Completions {
        /// The shell to complete in.
        shell: Shell,
    },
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
    match run(Cli::parse()) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn run(cli: Cli) -> Result<ExitCode, Box<dyn std::error::Error + Send + Sync>> {
    match cli.command {
        Some(Command::Agent(options)) => {
            let achieved = agent::run(options)?;
            return Ok(if achieved {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(agent::NOT_ACHIEVED)
            });
        }
        Some(Command::Hand(options)) => hand_video::run(options, cli.config.as_deref())?,
        Some(Command::Completions { shell }) => {
            clap_complete::generate(shell, &mut Cli::command(), "nlh", &mut std::io::stdout());
        }
        Some(Command::Healthcheck { ref url }) => {
            let url = url
                .clone()
                .unwrap_or_else(|| healthcheck::default_url(env(ENV_BIND).as_deref()));
            healthcheck::probe(&url).map_err(|e| format!("healthcheck {url}: {e}"))?;
        }
        Some(Command::CheckConfig) => {
            let (cfg, secrets) = load(&cli)?;
            let state = |on| if on { "on" } else { "off" };
            println!(
                "configuration OK: {} asset(s), {} cash preset(s), {} tournament template(s), payout worker {}, admin API {}",
                cfg.assets.len(),
                cfg.lobby.cash.len(),
                cfg.lobby.tournaments.len(),
                state(secrets.payout_active(&cfg)),
                state(secrets.admin_token.is_some()),
            );
        }
        Some(Command::Serve) | None => {
            let (cfg, secrets) = load(&cli)?;
            app::init_tracing(cfg.server.log_format);
            app::run(cfg, secrets).inspect_err(|e| tracing::error!(error = %e, "fatal"))?;
        }
    }
    Ok(ExitCode::SUCCESS)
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
    fn the_command_line_is_consistent_and_completes() {
        Cli::command().debug_assert();
        let mut script = Vec::new();
        clap_complete::generate(Shell::Zsh, &mut Cli::command(), "nlh", &mut script);
        assert!(String::from_utf8(script).unwrap().contains("--goal"));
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
        {
            assert!(matches!(
                Cli::try_parse_from([
                    "nlh",
                    "hand",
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
