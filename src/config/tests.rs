use std::{collections::HashSet, fs};

use super::*;

const EXAMPLE: &str = include_str!("../../nlh.example.toml");
const KEY: &str = "0x4c0883a69102937d6231471b5dbb6204fe5129617082792ae468d01a3f362318";

fn example() -> Config {
    Config::from_toml_str(EXAMPLE).expect("example parses")
}

#[test]
fn client_links_keep_path_and_hash_referrals_distinct() {
    let web = "https://play.example.com/profile?123";
    let api = Some("https://api.example.com");
    let link = |routing: WebRouting, api| {
        routing
            .client_link(reqwest::Url::parse(web).unwrap(), api)
            .to_string()
    };
    assert_eq!(
        link(WebRouting::Path, api),
        "https://play.example.com/profile?123&server=https%3A%2F%2Fapi.example.com"
    );
    assert_eq!(
        link(WebRouting::Path, Some("https://play.example.com")),
        web
    );
    assert_eq!(
        link(WebRouting::Hash, api),
        "https://play.example.com/?server=https%3A%2F%2Fapi.example.com#/profile?123"
    );
}

fn keys(cfg: &Config) -> Vec<String> {
    cfg.validate()
        .err()
        .map(|e| e.0.into_iter().map(|c| format!("{c}")).collect())
        .unwrap_or_default()
}

fn has(cfg: &Config, needle: &str) -> bool {
    keys(cfg).iter().any(|k| k.contains(needle))
}

#[test]
fn example_parses_and_validates() {
    let cfg = example();
    cfg.validate().expect("example is valid");
    let kinds: Vec<_> = cfg.assets.iter().map(|a| a.kind).collect();
    assert!(kinds.contains(&AssetKind::Play));
    assert!(kinds.contains(&AssetKind::Native));
    assert!(kinds.contains(&AssetKind::Erc20));
    assert!(!cfg.lobby.cash.is_empty() && !cfg.lobby.tournaments.is_empty());
    assert!(!cfg.chains.is_empty() && cfg.payroof.is_some());
}

#[test]
fn example_offers_every_format_for_every_asset_and_network() {
    let cfg = example();
    // Network of a preset: its asset's chain id, `None` for play chips.
    let network = |asset: &str| cfg.asset(asset).and_then(|a| a.chain);
    let mut networks: Vec<Option<u64>> = cfg.chains.iter().map(|c| Some(c.id)).collect();
    networks.insert(0, None);
    assert_eq!(
        cfg.chains.iter().map(|c| c.id).collect::<Vec<_>>(),
        [1, 8453, 137, 42161, 56]
    );
    for net in networks {
        for seats in [2u8, 6, 9] {
            assert!(
                cfg.lobby
                    .cash
                    .iter()
                    .any(|c| c.seats == seats && network(&c.asset) == net),
                "no {seats}-seat cash preset on network {net:?}"
            );
        }
    }
    // A network having some table of each size is not enough: every listed
    // coin/token needs its own heads-up, 6-max, and full-ring quick-seat game.
    for asset in &cfg.assets {
        for seats in [2u8, 6, 9] {
            assert!(
                cfg.lobby
                    .cash
                    .iter()
                    .any(|c| c.asset == asset.id && c.seats == seats),
                "no {seats}-seat cash preset for {} ({})",
                asset.symbol,
                asset.id,
            );
        }
    }
    let stakes: HashSet<_> = cfg
        .lobby
        .cash
        .iter()
        .map(|c| (c.small_blind, c.big_blind))
        .collect();
    assert!(stakes.len() >= 6, "stakes should vary");

    let ts = &cfg.lobby.tournaments;
    for entrants in [2u32, 6, 9] {
        assert!(ts.iter().any(|t| t.max_entrants == entrants), "{entrants}");
    }
    for entrants in [18u32, 27, 45] {
        assert!(ts.iter().any(|t| t.max_entrants == entrants), "{entrants}");
    }
    assert!(ts.iter().any(|t| {
        cfg.asset(&t.asset)
            .is_some_and(|a| a.kind == AssetKind::Play)
    }));
    let onchain_networks: HashSet<_> = ts.iter().filter_map(|t| network(&t.asset)).collect();
    assert!(onchain_networks.len() >= 4, "{onchain_networks:?}");
    let speeds: HashSet<_> = ts.iter().map(|t| t.level_secs).collect();
    assert!(speeds.len() >= 3);
}

#[test]
fn example_native_assets_use_their_slip44_coin_type() {
    let cfg = example();
    let caip = |id: &str| cfg.asset(id).and_then(AssetConfig::caip19);
    assert_eq!(caip("eth").as_deref(), Some("eip155:1/slip44:60"));
    assert_eq!(caip("eth-base").as_deref(), Some("eip155:8453/slip44:60"));
    assert_eq!(caip("pol").as_deref(), Some("eip155:137/slip44:966"));
    assert_eq!(caip("bnb").as_deref(), Some("eip155:56/slip44:714"));
    assert_eq!(
        caip("usdt").as_deref(),
        Some("eip155:1/erc20:0xdac17f958d2ee523a2206206994597c13d831ec7")
    );
    assert_eq!(
        caip("usdc-pol").as_deref(),
        Some("eip155:137/erc20:0x3c499c542cef5e3811e1192ce70d8cc03d5c3359")
    );
    for c in &cfg.chains {
        assert!(c.explorer_url.is_some(), "{} has an explorer", c.id);
    }
}

#[test]
fn slip44_is_only_for_native_assets() {
    let mut cfg = example();
    let erc20 = cfg
        .assets
        .iter()
        .position(|a| a.kind == AssetKind::Erc20)
        .expect("erc20");
    cfg.assets[erc20].slip44 = Some(60);
    assert!(has(
        &cfg,
        &format!("assets[{erc20}].slip44: only allowed for kind \"native\"")
    ));

    let mut cfg = example();
    cfg.assets[0].slip44 = Some(60);
    assert!(has(&cfg, "assets[0].slip44: not allowed for kind \"play\""));

    let cfg = Config::from_toml_str(
        "payroof={origin=\"http://payroof\"}\n[[chains]]\nid=137\nrpc_url=\"http://node\"\n\
         [[assets]]\nid=\"pol\"\nkind=\"native\"\nchain=137\nsymbol=\"POL\"\ndecimals=18\nunit=1\nslip44=966\n",
    )
    .expect("parse");
    cfg.validate().expect("valid");
    assert_eq!(
        cfg.assets[0].caip19().as_deref(),
        Some("eip155:137/slip44:966")
    );
    let eth = Config::from_toml_str(
        "payroof={origin=\"http://payroof\"}\n[[chains]]\nid=1\nrpc_url=\"http://node\"\n\
         [[assets]]\nid=\"eth\"\nkind=\"native\"\nchain=1\nsymbol=\"ETH\"\ndecimals=18\nunit=1\n",
    )
    .expect("parse");
    assert_eq!(
        eth.assets[0].caip19().as_deref(),
        Some("eip155:1/slip44:60")
    );
}

#[test]
fn explorer_url_is_a_plain_https_origin() {
    for good in ["https://etherscan.io", "https://explorer.example.com:8443"] {
        let mut cfg = example();
        cfg.chains[0].explorer_url = Some(good.into());
        cfg.validate().unwrap_or_else(|e| panic!("{good}: {e}"));
    }
    for bad in [
        "https://etherscan.io/",
        "https://etherscan.io/tx",
        "http://etherscan.io",
        "etherscan.io",
        "https://",
        "",
    ] {
        let mut cfg = example();
        cfg.chains[0].explorer_url = Some(bad.into());
        assert!(has(&cfg, "chains[0].explorer_url"), "{bad:?}");
    }
}

#[test]
fn lobby_is_validated_against_the_engine_and_capacity() {
    let mut cfg = example();
    cfg.lobby.cash[0].big_blind = cfg.lobby.cash[0].small_blind;
    assert!(has(&cfg, "lobby.cash[0].big_blind"), "{:?}", keys(&cfg));

    let mut cfg = example();
    cfg.lobby.cash[0].max_buy_in = MAX_CHIPS;
    assert!(has(&cfg, "lobby.cash[0]: "), "{:?}", keys(&cfg));

    let mut cfg = example();
    cfg.lobby.cash[0].min_open = u32::try_from(cfg.games.max_tables).unwrap_or(0) + 1;
    assert!(has(&cfg, "lobby.cash: the sum of min_open"));

    let mut cfg = example();
    cfg.lobby.tournaments[0].blinds = vec![[10, 10]];
    assert!(has(&cfg, "lobby.tournaments[0]"), "{:?}", keys(&cfg));

    let mut cfg = example();
    cfg.games.idle_table_secs = 0;
    cfg.games.finished_retention_secs = 0;
    cfg.games.max_games_per_account = 0;
    cfg.fair_play.max_cash_tables = 0;
    for key in [
        "games.idle_table_secs",
        "games.finished_retention_secs",
        "games.max_games_per_account",
        "fair_play.max_cash_tables",
    ] {
        assert!(has(&cfg, key), "{key}");
    }
}

#[test]
fn example_documents_every_key() {
    // Every key of the default (fully populated) serialization must appear
    // in the example file, commented or not.
    for key in [
        "bind",
        "request_timeout_secs",
        "max_body_bytes",
        "max_inflight",
        "max_turn_waiters",
        "max_tcp_connections_per_ip",
        "requests_per_minute",
        "signups_per_minute",
        "signups_per_hour",
        "expensive_per_minute",
        "share_enabled",
        "share_per_minute",
        "max_share_jobs",
        "auth_failures_per_minute",
        "escalate_after",
        "max_escalation",
        "escalation_window_secs",
        "max_connections_per_ip",
        "max_tickets_per_account",
        "max_ops_per_minute",
        "lobby_min_interval_ms",
        "log_format",
        "path",
        "busy_timeout_ms",
        "max_accounts",
        "inviter_bps",
        "friend_bps",
        "max_name_bytes",
        "max_tables",
        "max_tournaments",
        "turn_timeout_secs",
        "hand_delay_ms",
        "showdown_delay_ms",
        "showdown_pot_delay_ms",
        "max_missed_turns",
        "tick_ms",
        "idle_table_secs",
        "finished_retention_secs",
        "max_games_per_account",
        "max_cash_tables",
        "rathole_secs",
        "one_address_per_table",
        "rpc_url",
        "confirmations",
        "rpc_timeout_secs",
        "explorer_url",
        "slip44",
        "origin",
        "project",
        "timeout_secs",
        "webhook_tolerance_secs",
        "enabled",
        "poll_interval_ms",
        "max_fee_per_gas_gwei",
        "priority_fee_gwei",
        "native_gas_limit",
        "erc20_gas_limit",
        "max_pending",
        "playthrough_bps",
        "new_address_delay_secs",
        "starting_balance",
        "symbol",
        "decimals",
        "unit",
        "contract",
        "min_withdrawal",
        "max_withdrawal",
        "withdrawal_fee",
        "small_blind",
        "big_blind",
        "min_buy_in",
        "max_buy_in",
        "min_open",
        "seats",
        "entry_fee",
        "min_entrants",
        "max_entrants",
        "starting_stack",
        "level_secs",
        "blinds",
        "payouts_bps",
        "start",
        "bps",
        "cap_big_blinds",
        "no_flop_no_drop",
        "rake_bps",
        "rake_cap_big_blinds",
        "fee_bps",
        "inactivity_timeout_secs",
        "fee",
        "max_connections",
        "max_subscriptions",
        "ping_interval_secs",
        "max_missed_pongs",
        "ticket_ttl_secs",
        "max_message_bytes",
        "max_notes",
        "max_note_bytes",
        "udp_bind",
        "tcp",
        "public_addr",
        "real_money",
        "max_agent_keys",
        "public_url",
        "web_url",
        "access_token_secs",
        "refresh_token_days",
        "request_secs",
        "max_clients",
        "registration",
        "max_number",
        "expires_secs",
        "reveal_after_secs",
        "reveal_hole_cards",
    ] {
        assert!(EXAMPLE.contains(key), "example misses {key}");
    }
}

#[test]
fn withdrawals_section_defaults_and_validation() {
    let cfg = example();
    assert_eq!(cfg.withdrawals, WithdrawalsConfig::default());
    assert_eq!(cfg.withdrawals.playthrough_bps, 10_000);
    assert_eq!(cfg.withdrawals.delay_secs, 600);
    assert_eq!(cfg.withdrawals.new_address_delay_secs, 86_400);

    let mut cfg = example();
    cfg.withdrawals = WithdrawalsConfig::off();
    assert!(!has(&cfg, "withdrawals"), "zeros disable every safeguard");
    cfg.withdrawals.playthrough_bps = 10_000;
    cfg.withdrawals.delay_secs = MAX_WITHDRAWAL_DELAY_SECS;
    cfg.withdrawals.new_address_delay_secs = MAX_WITHDRAWAL_DELAY_SECS;
    assert!(!has(&cfg, "withdrawals"), "the limits themselves are fine");
    cfg.withdrawals.playthrough_bps = 10_001;
    cfg.withdrawals.delay_secs += 1;
    cfg.withdrawals.new_address_delay_secs += 1;
    for key in [
        "withdrawals.playthrough_bps",
        "withdrawals.delay_secs",
        "withdrawals.new_address_delay_secs",
    ] {
        assert!(has(&cfg, key), "{key}");
    }
    let parsed = Config::from_toml_str("[withdrawals]\nplaythrough_bps = 2500\n")
        .expect("partial section parses");
    assert_eq!(
        parsed.withdrawals,
        WithdrawalsConfig {
            playthrough_bps: 2500,
            ..WithdrawalsConfig::default()
        }
    );
    assert!(Config::from_toml_str("[withdrawals]\nplaythrough = 1\n").is_err());
}

#[test]
fn revenue_and_websocket_sections_are_validated() {
    let cfg = example();
    assert_eq!(cfg.rake, RakeConfig::default());
    assert_eq!(cfg.referrals, ReferralsConfig::default());
    assert_eq!(cfg.tournaments, TournamentsConfig::default());
    assert_eq!(cfg.websocket, WebsocketConfig::default());

    let mut cfg = example();
    cfg.referrals.friend_bps = 9500;
    assert!(!has(&cfg, "referrals"));
    cfg.referrals.friend_bps += 1;
    assert!(has(&cfg, "referrals"));
    cfg.rake.bps = 10_001;
    cfg.tournaments.fee_bps = 10_001;
    cfg.lobby.cash[0].rake_bps = Some(10_001);
    for key in ["rake.bps", "tournaments.fee_bps", "lobby.cash[0].rake_bps"] {
        assert!(has(&cfg, key), "{key}: {:?}", keys(&cfg));
    }

    let mut cfg = example();
    cfg.lobby.cash[0].rake_cap_big_blinds = Some(u64::MAX);
    assert!(has(&cfg, "lobby.cash[0]"), "{:?}", keys(&cfg));

    let mut cfg = example();
    cfg.websocket.max_connections = 0;
    cfg.websocket.max_subscriptions = 0;
    cfg.websocket.ping_interval_secs = 0;
    cfg.websocket.max_missed_pongs = 0;
    cfg.websocket.ticket_ttl_secs = 0;
    cfg.websocket.max_message_bytes = 0;
    for key in [
        "websocket.max_connections",
        "websocket.max_subscriptions",
        "websocket.ping_interval_secs",
        "websocket.max_missed_pongs",
        "websocket.ticket_ttl_secs",
        "websocket.max_message_bytes",
    ] {
        assert!(has(&cfg, key), "{key}");
    }

    let mut cfg = example();
    cfg.lobby.tournaments[0].fee = MAX_CHIPS;
    assert!(has(&cfg, "lobby.tournaments[0].fee"), "{:?}", keys(&cfg));
}

#[test]
fn rake_policy_applies_defaults_and_overrides() {
    let rake = RakeConfig {
        bps: 500,
        cap_big_blinds: 3,
        no_flop_no_drop: true,
    };
    let default = rake.policy(10, None, None).expect("policy");
    assert_eq!(
        (default.bps, default.cap, default.no_flop_no_drop),
        (500, 30, true)
    );
    let custom = rake.policy(10, Some(250), Some(0)).expect("policy");
    assert_eq!((custom.bps, custom.cap), (250, 0), "0 means uncapped");
    assert!(rake.policy(u64::MAX, None, None).is_err(), "cap overflows");
    assert!(rake.policy(10, Some(10_001), None).is_err());
}

#[test]
fn the_tournament_fee_is_a_rounded_down_share_of_the_entry_fee() {
    let t = TournamentsConfig::default();
    assert_eq!(
        (t.fee_for(100), t.fee_for(55), t.fee_for(9), t.fee_for(0)),
        (10, 5, 0, 0)
    );
    assert_eq!(t.fee_for(u64::MAX), u64::MAX / 10);
    let with_fee = |fee_bps| TournamentsConfig {
        fee_bps,
        ..TournamentsConfig::default()
    };
    assert_eq!(with_fee(0).fee_for(100), 0);
    assert_eq!(with_fee(10_000).fee_for(77), 77);
}

#[test]
fn blind_schedules_of_templates_use_the_engine_validator() {
    for blinds in [
        vec![[10, 20], [10, 20]],
        vec![[10, 20], [5, 40]],
        vec![[10, 10]],
        vec![[0, 10]],
    ] {
        let mut cfg = example();
        cfg.lobby.tournaments[0].blinds = blinds.clone();
        assert!(
            has(&cfg, "lobby.tournaments[0].blinds["),
            "{blinds:?}: {:?}",
            keys(&cfg)
        );
    }
    let mut cfg = example();
    cfg.lobby.tournaments[0].blinds = vec![];
    assert!(has(&cfg, "lobby.tournaments[0].blinds"), "{:?}", keys(&cfg));
}

#[test]
fn defaults_are_valid() {
    Config::default().validate().expect("default config valid");
    assert_eq!(Config::from_toml_str("").expect("empty"), Config::default());
}

#[test]
fn a_room_without_lobby_opens_one_play_table() {
    let cfg = Config::default();
    assert_eq!(cfg.lobby.cash.len(), 1);
    assert_eq!(
        crate::games::ids::slug(&cfg.lobby.cash[0].name),
        "play-6-max-5-10"
    );
    assert_eq!(cfg.server.cors_origins, OFFICIAL_CLIENT_ORIGINS);
    // Any [lobby] table, even an empty one, opts out.
    let empty = Config::from_toml_str("[lobby]").expect("parse");
    assert!(empty.lobby.cash.is_empty());
    empty.validate().expect("valid");
}

#[test]
fn unknown_keys_rejected() {
    assert!(Config::from_toml_str("[server]\nbogus = 1").is_err());
    assert!(Config::from_toml_str("bogus = 1").is_err());
    assert!(
        Config::from_toml_str("[[assets]]\nid=\"a\"\nkind=\"play\"\nsymbol=\"A\"\nx=1").is_err()
    );
}

#[test]
fn errors_name_the_key() {
    let mut cfg = example();
    let i = cfg
        .assets
        .iter()
        .position(|a| a.kind == AssetKind::Native)
        .expect("native");
    cfg.assets[i].unit = Some(UnitValue::Str("0".into()));
    assert!(keys(&cfg).contains(&format!("assets[{i}].unit: must be a positive integer")));
    cfg.assets[i].unit = Some(UnitValue::Str("1e12".into()));
    assert!(has(&cfg, &format!("assets[{i}].unit")));
}

#[test]
fn unit_accepts_int_and_big_string() {
    let cfg = Config::from_toml_str(
        "payroof={origin=\"http://payroof\"}\n[[chains]]\nid=1\nrpc_url=\"http://node\"\n\
         [[assets]]\nid=\"eth\"\nkind=\"native\"\nchain=1\nsymbol=\"ETH\"\ndecimals=18\nunit=\"1000000000000\"\n\
         [[assets]]\nid=\"b\"\nkind=\"native\"\nchain=1\nsymbol=\"B\"\ndecimals=0\nunit=5\n",
    )
    .expect("parse");
    assert_eq!(cfg.assets[0].unit_value(), 1_000_000_000_000);
    assert_eq!(cfg.assets[1].unit_value(), 5);
    assert!(has(&cfg, "only one native asset"));
}

#[test]
fn onchain_assets_need_chain_and_payroof() {
    let mut cfg = example();
    cfg.chains.clear();
    cfg.payroof = None;
    assert!(has(&cfg, "chains: at least one"));
    assert!(has(&cfg, "chain: unknown chain 1"));
    assert!(has(&cfg, "payroof: section is required"));
}

#[test]
fn chains_are_explicit_and_unique() {
    let mut cfg = example();
    let i = cfg
        .assets
        .iter()
        .position(AssetConfig::is_onchain)
        .expect("onchain");
    cfg.assets[i].chain = None;
    assert!(has(&cfg, &format!("assets[{i}].chain: is required")));

    let mut cfg = example();
    let dup = cfg.chains[0].clone();
    cfg.chains.push(dup);
    assert!(has(&cfg, "chains[5].id: duplicate chain id"));

    let mut cfg = example();
    let mut optimism = cfg.chains[0].clone();
    optimism.id = 10;
    optimism.priority_fee_gwei = Some(Gwei::parse_decimal("0.001").expect("gwei"));
    cfg.chains.push(optimism);
    let last = cfg.chains.len() - 1;
    // The same token and a second native coin are fine on another chain.
    for id in ["eth", "usdt"] {
        let mut a = cfg.asset(id).expect("asset").clone();
        a.id = format!("{id}-op");
        a.chain = Some(10);
        cfg.assets.push(a);
    }
    cfg.validate().expect("another chain is valid");
    assert_eq!(cfg.chains[last].priority_fee(&cfg.payout), 1_000_000);
    assert_eq!(cfg.chains[0].priority_fee(&cfg.payout), 1_000_000_000);

    let mut cfg = example();
    cfg.chains[0].priority_fee_gwei = Some(Gwei::whole(600));
    assert!(has(&cfg, "chains[0].priority_fee_gwei"));
}

#[test]
fn gwei_amounts() {
    let parse = |t: &str| {
        toml::from_str::<std::collections::HashMap<String, Gwei>>(&format!("g = {t}"))
            .map(|m| m["g"].wei())
    };
    assert_eq!(parse("2").expect("int"), 2_000_000_000);
    assert_eq!(parse("0.05").expect("float"), 50_000_000);
    assert_eq!(parse("\"0.000000001\"").expect("string"), 1);
    assert!(parse("\"0.0000000001\"").is_err(), "more than 9 decimals");
    assert!(parse("-1.0").is_err());
    assert!(parse("\"1e3\"").is_err());
    assert_eq!(Gwei(1_500_000).to_string(), "0.0015");
    assert_eq!(Gwei::whole(3).to_string(), "3");
}

#[test]
fn asset_rules() {
    let mut cfg = example();
    cfg.assets[0].id = "Bad_Id".into();
    assert!(has(&cfg, "assets[0].id"));
    let mut cfg = example();
    let dup = cfg.assets[0].clone();
    cfg.assets.push(dup);
    assert!(has(&cfg, "duplicate asset id"));
    let mut cfg = example();
    let u = cfg
        .assets
        .iter()
        .position(|a| a.kind == AssetKind::Erc20)
        .expect("erc20");
    cfg.assets[u].contract = Some("0x123".into());
    assert!(has(&cfg, &format!("assets[{u}].contract")));
    cfg.assets[u].min_withdrawal = cfg.assets[u].max_withdrawal + 1;
    assert!(has(
        &cfg,
        &format!("assets[{u}].min_withdrawal: must not exceed")
    ));
}

#[test]
fn contracts_are_lowercased() {
    let cfg = example();
    let a = cfg
        .assets
        .iter()
        .find(|a| a.kind == AssetKind::Erc20)
        .expect("erc20");
    let c = a.contract.as_deref().expect("contract");
    assert_eq!(c, c.to_lowercase());
    assert!(a.caip19().expect("caip").contains("/erc20:0x"));
}

#[test]
fn lobby_rules() {
    let mut cfg = example();
    cfg.lobby.cash[0].asset = "nope".into();
    assert!(has(&cfg, "lobby.cash[0].asset: unknown asset"));
    let mut cfg = example();
    cfg.lobby.cash[0].min_buy_in = cfg.lobby.cash[0].max_buy_in + 1;
    assert!(has(&cfg, "lobby.cash[0].min_buy_in"));
    let mut cfg = example();
    cfg.lobby.tournaments[0].payouts_bps = vec![5000, 4000];
    assert!(has(&cfg, "payouts_bps: must sum to 10000"));
    let mut cfg = example();
    cfg.lobby.tournaments[0].blinds = vec![[10, 20], [10, 20]];
    assert!(has(&cfg, "lobby.tournaments[0].blinds[1]"));
    let mut cfg = example();
    cfg.lobby.tournaments[0].min_entrants = cfg.lobby.tournaments[0].max_entrants + 1;
    assert!(has(&cfg, "min_entrants"));
}

#[test]
fn preset_names_must_give_distinct_game_ids() {
    let mut cfg = example();
    let mut dup = cfg.lobby.cash[0].clone();
    dup.name = cfg.lobby.cash[0].name.to_uppercase().replace(' ', "  ");
    cfg.lobby.cash.push(dup);
    assert!(
        has(&cfg, "already taken by another preset"),
        "{:?}",
        keys(&cfg)
    );
    let mut cfg = example();
    cfg.lobby.cash[0].name = "!!!".into();
    assert!(has(&cfg, "must contain a letter or digit"));
    let mut cfg = example();
    cfg.lobby.cash[0].name = "Play 1/2 6max 40-200".into();
    assert!(has(&cfg, "looks like the id of a user-created game"));
    let cfg = example();
    assert!(cfg.validate().is_ok());
}

#[test]
fn altcha_and_history_sections_are_validated() {
    let cfg = example();
    assert_eq!(cfg.altcha, AltchaConfig::default());
    assert_eq!(cfg.history, HistoryConfig::default());
    assert!(cfg.altcha.enabled && cfg.history.reveal_hole_cards);
    let mut cfg = example();
    cfg.altcha.max_number = ALTCHA_MIN_NUMBER - 1;
    cfg.altcha.expires_secs = 0;
    cfg.altcha.max_pending = 0;
    cfg.history.reveal_after_secs = MIN_REVEAL_AFTER_SECS - 1;
    cfg.accounts.max_notes = 0;
    cfg.accounts.max_note_bytes = 0;
    for key in [
        "altcha.max_number",
        "altcha.expires_secs",
        "altcha.max_pending",
        "history.reveal_after_secs",
        "accounts.max_notes",
        "accounts.max_note_bytes",
    ] {
        assert!(has(&cfg, key), "{key}");
    }
    cfg.altcha.max_number = ALTCHA_MAX_NUMBER + 1;
    assert!(has(&cfg, "altcha.max_number"));
    assert!(Config::from_toml_str("[altcha]\nbogus = 1").is_err());
    assert!(Config::from_toml_str("[history]\nbogus = 1").is_err());
    assert!(Config::from_toml_str("[voice]\nbogus = 1").is_err());
}

#[test]
fn the_altcha_key_needs_enough_bytes() {
    let env =
        |value: &'static str| move |k: &str| (k == ENV_ALTCHA_HMAC_KEY).then(|| value.to_string());
    let err = Secrets::load(&env("short")).expect_err("short key");
    assert!(err.to_string().contains("NLH_ALTCHA_HMAC_KEY"));
    let long = "k".repeat(ALTCHA_KEY_MIN_BYTES);
    let s = Secrets::load(&|k: &str| (k == ENV_ALTCHA_HMAC_KEY).then(|| long.clone()))
        .expect("long key");
    assert_eq!(
        s.altcha_hmac_key.as_ref().map(Secret::expose),
        Some(long.as_str())
    );
    assert!(
        Secrets::load(&|_: &str| None)
            .expect("none")
            .altcha_hmac_key
            .is_none()
    );
}

#[test]
fn load_applies_env_bind_and_file() {
    let dir = tempfile::tempdir().expect("dir");
    let p = dir.path().join("c.toml");
    fs::write(&p, "[server]\nbind = \"127.0.0.1:9\"\n").expect("write");
    let env = |k: &str| (k == ENV_BIND).then(|| "0.0.0.0:80".to_string());
    let cfg = Config::load(Some(&p), &env).expect("load");
    assert_eq!(cfg.server.bind, "0.0.0.0:80");
    let bad = |k: &str| (k == ENV_BIND).then(|| "nonsense".to_string());
    let err = Config::load(Some(&p), &bad).expect_err("invalid");
    assert!(err.to_string().contains("server.bind"));
}

#[test]
fn load_applies_env_voice_public_addr() {
    let dir = tempfile::tempdir().expect("dir");
    let p = dir.path().join("c.toml");
    fs::write(&p, "").expect("write");
    assert!(
        !Config::load(Some(&p), &|_| None)
            .expect("load")
            .voice
            .is_on()
    );
    let env = |k: &str| (k == ENV_VOICE_PUBLIC_ADDR).then(|| "203.0.113.7:3478".to_string());
    let cfg = Config::load(Some(&p), &env).expect("load");
    assert!(cfg.voice.is_on());
    assert_eq!(
        cfg.voice.public_addr,
        Some("203.0.113.7:3478".parse().expect("addr"))
    );
    fs::write(&p, "[voice]\nenabled = false\n").expect("write");
    assert!(!Config::load(Some(&p), &env).expect("load").voice.is_on());
    let bad = |k: &str| (k == ENV_VOICE_PUBLIC_ADDR).then(|| "voice.example.com".to_string());
    let err = Config::load(Some(&p), &bad).expect_err("invalid");
    assert!(err.to_string().contains(ENV_VOICE_PUBLIC_ADDR));
}

#[test]
fn secret_debug_is_redacted() {
    let s = Secret::new("hunter2");
    assert!(!format!("{s:?}").contains("hunter2"));
    assert!(s.matches("hunter2") && !s.matches("hunter3"));
    let all = Secrets {
        admin_token: Some(s),
        ..Secrets::default()
    };
    assert!(!format!("{all:?}").contains("hunter2"));
}

#[test]
fn secrets_from_env_and_file() {
    const ADMIN: &str = "admin-token-that-is-long-enough-32b";
    let dir = tempfile::tempdir().expect("dir");
    let f = dir.path().join("key");
    fs::write(&f, format!("{KEY}\n")).expect("write");
    let fpath = f.to_string_lossy().to_string();
    let whsec = format!("whsec_{}", "A".repeat(43));
    let env = |k: &str| match k {
        "NLH_PAYOUT_PRIVATE_KEY_FILE" => Some(fpath.clone()),
        "NLH_PAYROOF_WEBHOOK_SECRET" => Some(whsec.clone()),
        "NLH_ADMIN_TOKEN" => Some(format!("  {ADMIN} \n")),
        _ => None,
    };
    let s = Secrets::load(&env).expect("load");
    assert_eq!(s.payout_private_key.as_ref().map(Secret::expose), Some(KEY));
    assert_eq!(s.admin_token.as_ref().map(Secret::expose), Some(ADMIN));
    let short = |k: &str| (k == "NLH_ADMIN_TOKEN").then(|| "tok".to_string());
    assert!(Secrets::load(&short).is_err(), "short admin token");
    assert!(s.payroof_token.is_none());
    let cfg = example();
    let errs = s.check(&cfg).expect_err("token missing");
    assert!(errs.to_string().contains("NLH_PAYROOF_TOKEN"));
    assert!(s.payout_active(&cfg));
}

#[test]
fn secret_errors() {
    let both =
        |k: &str| matches!(k, "NLH_ADMIN_TOKEN" | "NLH_ADMIN_TOKEN_FILE").then(|| "x".to_string());
    assert!(Secrets::load(&both).is_err());
    let empty = |k: &str| (k == "NLH_ADMIN_TOKEN").then(|| "  ".to_string());
    assert!(Secrets::load(&empty).is_err());
    let badhook = |k: &str| (k == "NLH_PAYROOF_WEBHOOK_SECRET").then(|| "whsec_short".to_string());
    let e = Secrets::load(&badhook).expect_err("bad webhook secret");
    assert!(!e.to_string().contains("whsec_short"));
    let badkey = |k: &str| (k == "NLH_PAYOUT_PRIVATE_KEY").then(|| "0x12".to_string());
    assert!(Secrets::load(&badkey).is_err());
    let missing = |k: &str| (k == "NLH_ADMIN_TOKEN_FILE").then(|| "/nonexistent/x".to_string());
    assert!(Secrets::load(&missing).is_err());
}
