//! Account bootstrap and single-game seating.

use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
};

use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use crate::{
    altcha::{self, Challenge},
    config::ALTCHA_MAX_NUMBER,
};

use super::{
    Options, Result,
    api::{self, Api, Table},
};

#[derive(Deserialize)]
pub(super) struct Account {
    pub(super) id: Uuid,
    pub(super) name: String,
    games: Membership,
}

#[derive(Deserialize)]
struct Membership {
    tables: Vec<Seat>,
}

#[derive(Deserialize)]
struct Seat {
    id: Uuid,
    game: String,
    asset: String,
    leaving: bool,
}

#[derive(Deserialize)]
pub(super) struct Game {
    pub(super) id: String,
    pub(super) asset: String,
    big_blind: u64,
    min_buy_in: u64,
    max_buy_in: u64,
}

#[derive(Deserialize)]
struct Asset {
    id: String,
    kind: String,
}

#[derive(Deserialize)]
struct Token {
    token: String,
}

#[derive(Deserialize, Serialize)]
struct StoredToken {
    base: String,
    token: String,
}

pub(super) fn game_id(value: &str) -> Result<String, &'static str> {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        Ok(value.into())
    } else {
        Err("expected a game ID containing lowercase letters, digits and hyphens")
    }
}

impl Game {
    pub(super) async fn play_game(api: &Api, game: &str) -> Result<Self> {
        let found: Self = api.get(&format!("v1/games/{game}")).await?;
        if found.id != game || found.min_buy_in > found.max_buy_in {
            return Err("server returned invalid game details".into());
        }
        let assets: Vec<Asset> = api.get("v1/assets").await?;
        if !assets
            .iter()
            .any(|a| a.id == found.asset && a.kind == "play")
        {
            return Err("the agent only plays play-chip cash games".into());
        }
        Ok(found)
    }

    pub(super) fn accepts(&self, table: &Table) -> bool {
        table.game == self.id && table.asset == self.asset
    }

    fn buy_in(&self) -> u64 {
        self.big_blind
            .saturating_mul(100)
            .clamp(self.min_buy_in, self.max_buy_in)
    }
}

pub(super) fn credentials(base: &Url, path: Option<&Path>) -> Result<Option<String>> {
    match std::env::var("NLH_TOKEN") {
        Ok(token) if !token.trim().is_empty() => Ok(Some(token)),
        Ok(_) => Err("NLH_TOKEN is empty".into()),
        Err(std::env::VarError::NotPresent) => path
            .map(|path| load_token(path, base))
            .transpose()
            .map(Option::flatten),
        Err(e) => Err(e.into()),
    }
}

pub(super) async fn bootstrap(api: &mut Api, options: &Options) -> Result<Account> {
    if api.token.is_none() {
        let name = options.name.clone().unwrap_or_else(|| {
            let id = Uuid::new_v4().simple().to_string();
            format!("agent-{}", &id[..8])
        });
        let request = api
            .request(Method::POST, "v1/accounts")
            .json(&json!({ "name": name }));
        let request = match api.get::<Challenge>("v1/altcha").await {
            Ok(challenge) => {
                if challenge.algorithm != altcha::ALGORITHM
                    || challenge.maxnumber > ALTCHA_MAX_NUMBER
                    || challenge.salt.len() > 128
                    || challenge.challenge.len() != 64
                    || challenge.signature.len() != 64
                {
                    return Err("server returned an invalid Altcha challenge".into());
                }
                let number = challenge
                    .solve()
                    .ok_or("could not solve the server's Altcha challenge")?;
                request.header(altcha::HEADER, challenge.header_value(number))
            }
            Err(e) if e.status(StatusCode::NOT_FOUND) => request,
            Err(e) => return Err(e.into()),
        };
        let token: Token = api::json(request).await?;
        if let Some(path) = options.token_file.as_deref() {
            save_token(
                path,
                &StoredToken {
                    base: api.base.to_string(),
                    token: token.token.clone(),
                },
            )?;
        }
        api.token = Some(token.token);
    }
    Ok(api.get("v1/me").await?)
}

fn load_token(path: &Path, base: &Url) -> Result<Option<String>> {
    let file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read token file: {e}").into()),
    };
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > 16 * 1024 {
        return Err("token file must be a small regular file".into());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if metadata.permissions().mode() & 0o077 != 0 {
            return Err("token file must be private (chmod 600)".into());
        }
    }
    let saved: StoredToken =
        serde_json::from_reader(file.take(16 * 1024)).map_err(|_| "invalid token file JSON")?;
    if saved.base != base.as_str() {
        return Err(
            "token file belongs to a different room URL; use another token file or NLH_TOKEN"
                .into(),
        );
    }
    if saved.token.trim().is_empty() {
        return Err("token file contains an empty token".into());
    }
    Ok(Some(saved.token))
}

fn save_token(path: &Path, token: &StoredToken) -> Result<()> {
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut file = opts
        .open(path)
        .map_err(|e| format!("cannot create token file: {e}"))?;
    file.write_all(&serde_json::to_vec(token)?)?;
    file.sync_all()?;
    Ok(())
}

async fn existing(api: &Api, game: &Game, account: &Account) -> Result<Option<Table>> {
    let mut matching = account
        .games
        .tables
        .iter()
        .filter(|s| s.game == game.id && s.asset == game.asset);
    let Some(seat) = matching.next() else {
        return Ok(None);
    };
    if matching.next().is_some() {
        return Err(
            "account has multiple seats in this game; leave the extras before running the agent"
                .into(),
        );
    }
    if seat.leaving {
        return Err("seat is already leaving; wait for the hand to finish".into());
    }
    match api.table(seat.id).await {
        Ok(table) if table.table.you.is_some() => Ok(Some(table)),
        Ok(_) => Ok(None),
        Err(e) if e.status(StatusCode::NOT_FOUND) => Ok(None),
        Err(e) => Err(e.into()),
    }
}

pub(super) async fn seat(api: &Api, game: &Game, options: &Options, me: &Account) -> Result<Table> {
    let table = if let Some(table) = existing(api, game, me).await? {
        table
    } else {
        let buy_in = options.buy_in.unwrap_or_else(|| game.buy_in());
        let post = |buy_in| async move {
            api.post(
                "v1/tables/seat",
                &json!({"game": game.id, "buy_in": buy_in}),
            )
            .await
        };
        let result = match post(buy_in).await {
            Err(e) if options.buy_in.is_none() => match e.buy_in_range() {
                Some((min, max)) if !(min..=max).contains(&buy_in) => {
                    post(buy_in.clamp(min, max)).await
                }
                _ => Err(e),
            },
            other => other,
        };
        match result {
            Ok(table) => table,
            // Also reconcile an ambiguous POST timeout before considering another seat.
            Err(e) if e.is("already_seated") || e.transient() => {
                existing(api, game, &api.get("v1/me").await?)
                    .await?
                    .ok_or(e)?
            }
            Err(e) => return Err(e.into()),
        }
    };
    if !game.accepts(&table) || super::own_seat(&table, me.id).is_none() {
        return Err("server did not return a seat in the requested play-chip game".into());
    }
    Ok(table)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn private_token_file_round_trips_without_overwriting() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("token.json");
        let base = api::base_url("https://example.test/room").unwrap();
        let canonical = api::base_url("https://EXAMPLE.test:443/room/").unwrap();
        assert!(load_token(&path, &base).unwrap().is_none());
        save_token(
            &path,
            &StoredToken {
                base: base.to_string(),
                token: "example".into(),
            },
        )
        .unwrap();
        assert!(
            save_token(
                &path,
                &StoredToken {
                    base: base.to_string(),
                    token: "different".into()
                }
            )
            .is_err()
        );
        assert_eq!(
            load_token(&path, &canonical).unwrap().as_deref(),
            Some("example")
        );
        for url in [
            "https://other.test/room",
            "http://example.test/room",
            "https://example.test/different",
        ] {
            assert!(load_token(&path, &api::base_url(url).unwrap()).is_err());
        }
    }

    #[test]
    fn game_ids_cannot_change_request_path() {
        assert!(game_id("play-5-10").is_ok());
        for bad in ["", "../money", "play?x=1", "//other-host"] {
            assert!(game_id(bad).is_err());
        }
    }
}
