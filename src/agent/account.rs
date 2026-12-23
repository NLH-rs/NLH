//! Account bootstrap and single-game seating.

use std::{
    fs,
    io::{self, Read, Write},
    path::Path,
    time::Duration,
};

use reqwest::{Method, StatusCode, Url};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep};
use uuid::Uuid;

use crate::{
    altcha::{self, Challenge},
    config::ALTCHA_MAX_NUMBER,
    poker::rng,
};

use super::{
    Options, Result,
    api::{self, Api, Table},
};

/// How long a read waits for a room that restarts or is briefly out of reach.
const PATIENCE: Duration = Duration::from_secs(300);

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

/// A cash game: tables with the same stakes, seats and buy-in range.
#[derive(Clone, Debug, Deserialize)]
pub(super) struct Game {
    pub(super) id: String,
    pub(super) asset: String,
    #[serde(default)]
    seats: usize,
    #[serde(default)]
    small_blind: u64,
    pub(super) big_blind: u64,
    pub(super) min_buy_in: u64,
    max_buy_in: u64,
    #[serde(default)]
    symbol: String,
    #[serde(default)]
    pub(super) real_money: bool,
    #[serde(default)]
    players: u64,
    /// Units of the currency in one chip.
    #[serde(default = "one")]
    chip_value: f64,
}

fn one() -> f64 {
    1.0
}

#[derive(Deserialize)]
struct Asset {
    id: String,
    kind: String,
    #[serde(default)]
    symbol: String,
    decimals: Option<i32>,
    unit: Option<String>,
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
    /// The games in the lobby: play chips only unless `real_money`.
    pub(super) async fn list(api: &Api, real_money: bool) -> Result<Vec<Self>> {
        let games: Vec<Self> = patient(async || api.get("v1/games").await).await?;
        let assets: Vec<Asset> = patient(async || api.get("v1/assets").await).await?;
        Ok(games
            .into_iter()
            .filter_map(|game| game.priced(&assets, real_money).ok())
            .collect())
    }

    pub(super) async fn find(api: &Api, id: &str, real_money: bool) -> Result<Self> {
        let found: Self = patient(async || api.get(&format!("v1/games/{id}")).await)
            .await
            .map_err(|err| {
                if err.status(StatusCode::NOT_FOUND) {
                    format!("this room has no game {id}; see GET /v1/games")
                } else {
                    format!("cannot read game {id}: {err}")
                }
            })?;
        if found.id != id {
            return Err("server returned invalid game details".into());
        }
        let assets: Vec<Asset> = patient(async || api.get("v1/assets").await).await?;
        found.priced(&assets, real_money)
    }

    /// Trusts the asset list, not the game, on what is real money.
    fn priced(mut self, assets: &[Asset], real_money: bool) -> Result<Self> {
        let asset = assets
            .iter()
            .find(|asset| asset.id == self.asset)
            .ok_or("server returned a game with an unknown asset")?;
        if self.min_buy_in > self.max_buy_in || self.big_blind == 0 {
            return Err("server returned invalid game details".into());
        }
        self.real_money = asset.kind != "play";
        if self.real_money {
            if !real_money {
                return Err("the agent plays play-chip games only without --real-money".into());
            }
            let unit = asset.unit.as_deref().and_then(|unit| unit.parse().ok());
            let (Some(unit), Some(decimals)) = (unit, asset.decimals) else {
                return Err("server did not say what a chip of this game is worth".into());
            };
            let unit: f64 = unit;
            self.chip_value = unit / 10_f64.powi(decimals);
            if !self.chip_value.is_finite() || self.chip_value <= 0.0 {
                return Err("server did not say what a chip of this game is worth".into());
            }
            self.symbol.clone_from(&asset.symbol);
        }
        Ok(self)
    }

    /// For the planner.
    pub(super) fn describe(&self) -> Value {
        let mut game = json!({
            "id": self.id, "seats": self.seats, "blinds": [self.small_blind, self.big_blind],
            "buy_in_chips": [self.min_buy_in, self.max_buy_in],
            "currency": if self.real_money { &*self.symbol } else { "play chips" },
            "real_money": self.real_money, "players_seated": self.players,
        });
        if self.real_money {
            game["buy_in_currency"] =
                json!([self.min_buy_in, self.max_buy_in].map(|chips| self.worth(chips.into())));
        }
        game
    }

    pub(super) fn chip_value(&self) -> f64 {
        self.chip_value
    }

    /// `chips` in the game's currency.
    pub(super) fn worth(&self, chips: i128) -> f64 {
        chips as f64 * self.chip_value
    }

    /// `chips` for people: with the currency if there is one.
    pub(super) fn money(&self, chips: i128) -> String {
        if self.real_money {
            format!("{chips} chips ({} {})", self.worth(chips), self.symbol)
        } else {
            format!("{chips} chips")
        }
    }

    pub(super) fn accepts(&self, table: &Table) -> bool {
        table.game == self.id && table.asset == self.asset
    }

    /// A hundred big blinds, if the game allows it.
    pub(super) fn buy_in(&self) -> u64 {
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
    Ok(patient(async || api.get("v1/me").await).await?)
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

/// Repeats a read that fails for a passing reason, such as the room's
/// restart, for up to [`PATIENCE`].
pub(super) async fn patient<T>(
    mut attempt: impl AsyncFnMut() -> Result<T, api::Error>,
) -> Result<T, api::Error> {
    let until = Instant::now() + PATIENCE;
    let mut pause = 500;
    loop {
        match attempt().await {
            Err(err) if err.transient() && Instant::now() < until => {
                sleep(Duration::from_millis(
                    (pause / 2 + rng::below(pause)) as u64,
                ))
                .await;
                pause = (pause * 2).min(15_000);
            }
            result => return result,
        }
    }
}

/// Where to sit: any table of the game, or this one.
#[derive(Clone, Copy)]
pub(super) struct Target<'a> {
    pub(super) game: &'a Game,
    pub(super) table: Option<Uuid>,
}

impl Target<'_> {
    async fn existing(self, api: &Api, account: &Account) -> Result<Option<Table>> {
        let mut matching = account.games.tables.iter().filter(|s| {
            s.game == self.game.id
                && s.asset == self.game.asset
                && self.table.is_none_or(|table| table == s.id)
        });
        let Some(seat) = matching.next() else {
            return Ok(None);
        };
        if matching.next().is_some() {
            return Err(
                "account has multiple seats in this game; leave the extras or name one with --table"
                    .into(),
            );
        }
        if seat.leaving {
            return Err("seat is already leaving; wait for the hand to finish".into());
        }
        match patient(async || api.table(seat.id).await).await {
            Ok(table) if table.table.you.is_some() => Ok(Some(table)),
            Ok(_) => Ok(None),
            Err(e) if e.status(StatusCode::NOT_FOUND) => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    async fn post(self, api: &Api, buy_in: u64) -> Result<Table, api::Error> {
        match self.table {
            Some(id) => {
                api.post(
                    &format!("v1/tables/{id}/join"),
                    &json!({ "buy_in": buy_in }),
                )
                .await
            }
            None => {
                api.post(
                    "v1/tables/seat",
                    &json!({"game": self.game.id, "buy_in": buy_in}),
                )
                .await
            }
        }
    }
}

/// A seat, or why there is none.
pub(super) enum Seated {
    /// `true` if it was already taken before.
    At(Box<Table>, bool),
    /// The cheapest buy-in exceeds the budget.
    TooExpensive(u64),
    /// Nobody can sit there now.
    Full,
}

/// Sits down, or resumes the seat the account already has. `wanted` is an
/// explicit buy-in; `budget` is the most a buy-in may cost.
pub(super) async fn seat(
    api: &Api,
    target: Target<'_>,
    wanted: Option<u64>,
    budget: Option<u64>,
    me: &Account,
) -> Result<Seated> {
    let game = target.game;
    let me = Account::read(api, me).await?;
    let checked = |table: Table, resumed| {
        if !game.accepts(&table) || super::own_seat(&table, me.id).is_none() {
            return Err("server did not return a seat in the requested game".into());
        }
        Ok(Seated::At(Box::new(table), resumed))
    };
    if let Some(table) = target.existing(api, &me).await? {
        return checked(table, true);
    }
    let budget = budget.unwrap_or(u64::MAX);
    if game.min_buy_in > budget {
        return Ok(Seated::TooExpensive(game.min_buy_in));
    }
    let buy_in = wanted.unwrap_or_else(|| game.buy_in()).min(budget);
    let mut result = target.post(api, buy_in).await;
    if let Err(e) = &result
        && let Some((min, max)) = e.buy_in_range()
        && wanted.is_none()
        && !(min..=max).contains(&buy_in)
    {
        // The room wants back at least what this account just left with.
        if min > budget {
            return Ok(Seated::TooExpensive(min));
        }
        result = target.post(api, buy_in.clamp(min, max)).await;
    }
    match result {
        Ok(table) => checked(table, false),
        Err(e) if e.is("table_full") || e.is("seat_taken") => Ok(Seated::Full),
        // The request may have arrived although its answer did not.
        Err(e) if e.is("already_seated") || e.transient() => {
            let me = Account::read(api, &me).await?;
            match target.existing(api, &me).await? {
                Some(table) => checked(table, false),
                None => Err(e.into()),
            }
        }
        Err(e) => Err(e.into()),
    }
}

/// The table where `player` sits, among the occupied ones.
pub(super) async fn table_with(
    api: &Api,
    player: Uuid,
    game: Option<&str>,
) -> Result<Option<Table>> {
    #[derive(Deserialize)]
    struct Page {
        items: Vec<Item>,
        next: Option<Uuid>,
    }
    #[derive(Deserialize)]
    struct Item {
        id: Uuid,
    }
    let mut path = "v1/tables/discover?limit=100".to_owned();
    loop {
        let page: Page = patient(async || api.get(&path).await).await?;
        for item in page.items {
            match patient(async || api.table(item.id).await).await {
                Ok(table)
                    if game.is_none_or(|game| table.game == game)
                        && table
                            .table
                            .seats
                            .iter()
                            .flatten()
                            .any(|seat| seat.player == player && !seat.leaving) =>
                {
                    return Ok(Some(table));
                }
                Ok(_) => {}
                Err(e) if e.status(StatusCode::NOT_FOUND) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let Some(next) = page.next else {
            return Ok(None);
        };
        path = format!("v1/tables/discover?limit=100&after={next}");
    }
}

/// The account called `name`, compared without case.
pub(super) async fn player(api: &Api, name: &str) -> Result<(Uuid, String)> {
    #[derive(Deserialize)]
    struct Profile {
        id: Uuid,
        name: String,
    }
    let mut url = api.base.join("v1/players/")?;
    url.path_segments_mut()
        .map_err(|()| "invalid room URL")?
        .pop_if_empty()
        .push(name);
    match patient(async || api::json::<Profile>(api.client.get(url.clone())).await).await {
        Ok(profile) => Ok((profile.id, profile.name)),
        Err(e) if e.status(StatusCode::NOT_FOUND) => {
            Err(format!("this room has no player called {name:?}").into())
        }
        Err(e) => Err(e.into()),
    }
}

impl Account {
    /// The account as it is now.
    async fn read(api: &Api, known: &Self) -> Result<Self> {
        let me: Self = patient(async || api.get("v1/me").await).await?;
        if me.id != known.id {
            return Err("the credentials now belong to another account".into());
        }
        Ok(me)
    }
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
            "http://localhost/room",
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
