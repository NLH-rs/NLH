//! Rake observations from table views (REST and WebSocket): every finished hand a player gets to
//! see is checked arithmetically against the table's rake policy and recorded once, so that the
//! sum can be compared with the admin revenue at the end of the run.
use super::{
    stats::Stats,
    util::{list, str_at, u64_at},
};
use serde_json::Value;
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    sync::Mutex,
};

#[derive(Default)]
struct Inner {
    /// (table, hand number) -> (asset, pot, rake)
    hands: HashMap<(String, u64), (String, u64, u64)>,
    /// Tables whose configured policy was checked.
    policies: HashSet<String>,
    /// Hands (tables) seen with an inconsistent repeat observation.
    max_rake_in_bb: f64,
}

#[derive(Default)]
pub struct RakeBook {
    inner: Mutex<Inner>,
}

#[derive(Default, Clone, Debug)]
pub struct AssetRake {
    pub hands: u64,
    pub raked_hands: u64,
    pub rake: u128,
    pub pot: u128,
}

/// The engine's rake formula (`Rake::compute` in src/poker/engine.rs).
pub fn expected_rake(pot: u64, bps: u64, cap: u64, no_flop_no_drop: bool, flop_dealt: bool) -> u64 {
    if bps == 0 || (no_flop_no_drop && !flop_dealt) {
        return 0;
    }
    let share = (u128::from(pot) * u128::from(bps) / 10_000).min(u128::from(pot)) as u64;
    if cap == 0 { share } else { share.min(cap) }
}

/// Policy the e2e config gives a table: (bps, cap in big blinds), by lobby preset.
fn expected_policy(lobby: Option<&str>) -> Option<(u64, u64)> {
    match lobby {
        None => Some((500, 3)), // user-created tables: [rake]
        Some("ETH 1/2") => Some((300, 2)),
        Some("TUSD 5/10") => Some((500, 3)),
        Some("PLAY 10/20") => Some((0, 3)),
        Some(_) => None,
    }
}

impl RakeBook {
    /// Checks a cash table view (`GET /v1/tables/{id}` or its WebSocket twin).
    pub fn observe_cash(&self, stats: &Stats, label: &str, body: &Value) {
        let (Some(id), Some(asset), Some(table)) = (
            str_at(body, &["id"]),
            str_at(body, &["asset"]),
            body.get("table").filter(|t| t.is_object()),
        ) else {
            return;
        };
        let cfg = &table["config"];
        let rake = &cfg["rake"];
        let (Some(bps), Some(cap)) = (u64_at(rake, &["bps"]), u64_at(rake, &["cap"])) else {
            stats.fail(
                "rake_shape",
                format!(
                    "{label}: table config lacks rake {{bps, cap}}: {:.200}",
                    cfg
                ),
            );
            return;
        };
        let nfnd = rake["no_flop_no_drop"].as_bool().unwrap_or(false);
        let bb = u64_at(cfg, &["big_blind"]).unwrap_or(0);
        let mut inner = self.inner.lock().unwrap();
        if inner.policies.insert(id.to_string()) {
            let lobby = body.get("lobby").and_then(Value::as_str);
            match expected_policy(lobby) {
                Some((ebps, ecap_bb)) => {
                    if bps != ebps || (ebps > 0 && cap != ecap_bb * bb) || !nfnd {
                        stats.fail(
                            "rake_config",
                            format!(
                                "{label} ({lobby:?}, bb {bb}): rake {{bps {bps}, cap {cap}, nfnd {nfnd}}}, expected bps {ebps} cap {} nfnd true",
                                ecap_bb * bb
                            ),
                        );
                    }
                }
                None => stats.count("rake.unknown_preset"),
            }
            stats.count(&format!("rake.tables.{asset}"));
        }
        let Some(hand) = table.get("hand").filter(|h| h["finished"] == true) else {
            return;
        };
        let players = list(&hand["players"]);
        let pot: u64 = players
            .iter()
            .map(|p| u64_at(p, &["committed"]).unwrap_or(0))
            .sum();
        let hand_rake = u64_at(hand, &["rake"]).unwrap_or(0);
        let flop = hand["board"].as_array().is_some_and(|b| !b.is_empty());
        let want = expected_rake(pot, bps, cap, nfnd, flop);
        let payouts: u64 = list(&hand["payouts"])
            .iter()
            .map(|v| v.as_u64().unwrap_or(0))
            .sum();
        let pots = list(&hand["pots"]);
        let pots_rake: u64 = pots.iter().map(|p| u64_at(p, &["rake"]).unwrap_or(0)).sum();
        let pots_amount: u64 = pots
            .iter()
            .map(|p| u64_at(p, &["amount"]).unwrap_or(0))
            .sum();
        let mut problems = Vec::new();
        if hand_rake != want {
            problems.push(format!(
                "rake {hand_rake} != policy {want} (pot {pot}, bps {bps}, cap {cap}, flop {flop})"
            ));
        }
        if cap > 0 && hand_rake > cap {
            problems.push(format!("rake {hand_rake} above the cap {cap}"));
        }
        if payouts + hand_rake != pot {
            problems.push(format!("payouts {payouts} + rake {hand_rake} != pot {pot}"));
        }
        if pots_rake != hand_rake || pots_amount + pots_rake != pot {
            problems.push(format!(
                "pots: amount {pots_amount} + rake {pots_rake} vs pot {pot} / rake {hand_rake}"
            ));
        }
        if !problems.is_empty() {
            stats.fail("rake_hand", format!("{label}: {}", problems.join("; ")));
        }
        let key = (id.to_string(), u64_at(table, &["hand_number"]).unwrap_or(0));
        match inner.hands.get(&key) {
            Some((_, p, r)) if (*p, *r) != (pot, hand_rake) => stats.fail(
                "rake_hand",
                format!(
                    "{label}: hand {} observed twice with different results",
                    key.1
                ),
            ),
            Some(_) => {}
            None => {
                inner.hands.insert(key, (asset.to_string(), pot, hand_rake));
                if bb > 0 {
                    let r = hand_rake as f64 / bb as f64;
                    if r > inner.max_rake_in_bb {
                        inner.max_rake_in_bb = r;
                    }
                }
            }
        }
    }

    /// Tournaments take no rake.
    pub fn observe_tournament_table(&self, stats: &Stats, label: &str, body: &Value) {
        let rake = body
            .get("table")
            .and_then(|t| t.get("hand"))
            .and_then(|h| u64_at(h, &["rake"]))
            .unwrap_or(0);
        if rake != 0 {
            stats.fail(
                "rake_tournament",
                format!("{label}: a tournament hand was raked ({rake})"),
            );
        }
    }

    pub fn per_asset(&self) -> BTreeMap<String, AssetRake> {
        let inner = self.inner.lock().unwrap();
        let mut out: BTreeMap<String, AssetRake> = BTreeMap::new();
        for (asset, pot, rake) in inner.hands.values() {
            let e = out.entry(asset.clone()).or_default();
            e.hands += 1;
            e.raked_hands += u64::from(*rake > 0);
            e.rake += u128::from(*rake);
            e.pot += u128::from(*pot);
        }
        out
    }

    pub fn max_rake_in_bb(&self) -> f64 {
        self.inner.lock().unwrap().max_rake_in_bb
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn formula_matches_the_engine() {
        assert_eq!(expected_rake(200, 500, 0, true, true), 10);
        assert_eq!(expected_rake(200, 500, 6, true, true), 6);
        assert_eq!(expected_rake(200, 500, 0, true, false), 0);
        assert_eq!(expected_rake(200, 500, 0, false, false), 10);
        assert_eq!(expected_rake(19, 500, 0, true, true), 0);
        assert_eq!(expected_rake(200, 0, 0, true, true), 0);
    }

    fn view(rake: u64) -> Value {
        json!({"id": "t1", "asset": "eth", "lobby": "ETH 1/2", "table": {
            "hand_number": 4,
            "config": {"big_blind": 2, "rake": {"bps": 300, "cap": 4, "no_flop_no_drop": true}},
            "hand": {"finished": true, "board": [1,2,3,4,5], "rake": rake,
                "players": [{"committed": 100}, {"committed": 100}],
                "payouts": [200 - rake, 0], "pots": [{"amount": 200 - rake, "rake": rake}]}}})
    }

    #[test]
    fn checks_a_finished_hand_once() {
        let book = RakeBook::default();
        let stats = Stats::default();
        book.observe_cash(&stats, "t", &view(4));
        book.observe_cash(&stats, "t", &view(4));
        assert_eq!(stats.failed(), 0);
        let a = &book.per_asset()["eth"];
        assert_eq!((a.hands, a.raked_hands, a.rake), (1, 1, 4));
        // 3% of 200 = 6, capped at 4: a rake of 5 is wrong.
        book.observe_cash(&stats, "t", &view(5));
        assert!(stats.failed() > 0);
    }
}
