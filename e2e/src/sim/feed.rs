//! Where a player's table views come from: polling REST (the default) or pushed WebSocket
//! frames (`--ws-fraction` of the players). WebSocket bots wait for `update` frames instead of
//! polling, drop and re-establish their connection at random, and cross-check the push stream
//! against REST whenever it goes quiet.
use super::{
    Ctx, Player,
    api::Resp,
    play::{self, Loc},
    util::u64_at,
    ws::{Wait, WsBot},
};
use rand::{Rng, RngExt};
use serde_json::Value;
use std::{collections::HashMap, sync::Arc, time::Duration};

pub struct Feed {
    bot: Option<Arc<WsBot>>,
    /// Anonymous second connection on the same topics: must never see hole cards.
    spectator: Option<Arc<WsBot>>,
    topics: Vec<String>,
    seen: HashMap<String, u64>,
}

pub fn topic_of(loc: &Loc) -> String {
    match loc {
        Loc::Cash(t) => format!("table:{t}"),
        Loc::Tourn(t, n) => format!("tournament:{t}:table:{n}"),
    }
}

impl Feed {
    /// Polling feed.
    pub fn rest() -> Self {
        Self {
            bot: None,
            spectator: None,
            topics: Vec::new(),
            seen: HashMap::new(),
        }
    }

    /// A feed on `topics`: WebSocket when the player is a bot, REST polling otherwise.
    pub async fn open(ctx: &Ctx, p: &Player, rng: &mut impl Rng, topics: Vec<String>) -> Self {
        let Some(bot) = p.ws.clone() else {
            return Self::rest();
        };
        bot.ensure(ctx, Some(&p.token), rng).await;
        for t in &topics {
            bot.sub(t).await;
        }
        let spectator = if rng.random_bool(0.12) {
            let s = WsBot::new(
                &format!("{}/spectator", p.name),
                true,
                ctx.stats.clone(),
                ctx.rake.clone(),
            );
            for t in &topics {
                s.sub(t).await;
            }
            if s.connect(ctx, None, rng).await {
                ctx.stats.count("ws.spectators");
                Some(s)
            } else {
                None
            }
        } else {
            None
        };
        Self {
            bot: Some(bot),
            spectator,
            topics,
            seen: HashMap::new(),
        }
    }

    pub fn is_ws(&self) -> bool {
        self.bot.is_some()
    }

    pub async fn add(&mut self, topic: String) {
        if let Some(b) = &self.bot {
            b.sub(&topic).await;
        }
        if let Some(s) = &self.spectator {
            s.sub(&topic).await;
        }
        self.topics.push(topic);
    }

    pub async fn remove(&mut self, topic: &str) {
        if let Some(b) = &self.bot {
            b.unsub(topic).await;
        }
        if let Some(s) = &self.spectator {
            s.unsub(topic).await;
        }
        self.topics.retain(|t| t != topic);
        self.seen.remove(topic);
    }

    pub async fn close(&mut self) {
        for t in std::mem::take(&mut self.topics) {
            if let Some(b) = &self.bot {
                b.unsub(&t).await;
            }
        }
        if let Some(s) = self.spectator.take() {
            s.disconnect(true).await;
        }
    }

    /// REST feeds sleep like the old polling loop; WebSocket feeds already blocked in `wait`.
    pub async fn pause(&self, rng: &mut impl Rng) {
        if self.bot.is_none() {
            tokio::time::sleep(play::poll_delay(rng)).await;
        }
    }

    /// Latest pushed state of `topic`.
    pub fn data(&self, topic: &str) -> Option<Value> {
        self.bot.as_ref()?.latest(topic).filter(|s| !s.gone)?.data
    }

    /// Waits for the next frame on any of the topics (or `timeout`), reconnecting and randomly
    /// dropping the connection on the way.
    pub async fn wait(
        &mut self,
        ctx: &Ctx,
        p: &Player,
        rng: &mut impl Rng,
        timeout: Duration,
    ) -> Wait {
        let Some(bot) = self.bot.clone() else {
            return Wait::Timeout;
        };
        if rng.random_bool(0.012) {
            let clean = rng.random_bool(0.5);
            ctx.stats.count(if clean {
                "ws.drop.clean"
            } else {
                "ws.drop.abrupt"
            });
            bot.disconnect(clean).await;
            tokio::time::sleep(Duration::from_millis(rng.random_range(0..1500))).await;
        }
        if !bot.ensure(ctx, Some(&p.token), rng).await {
            tokio::time::sleep(play::poll_delay(rng)).await;
            return Wait::Closed;
        }
        bot.wait_new(&self.topics, &mut self.seen, timeout).await
    }

    /// The view of the table at `loc` (`TableDetail` JSON in a response shell).
    pub async fn table_view(
        &mut self,
        ctx: &Ctx,
        p: &Player,
        rng: &mut impl Rng,
        loc: &Loc,
        max_wait: Duration,
    ) -> Resp {
        if self.bot.is_none() {
            return play::fetch(ctx, p, loc).await;
        }
        let topic = topic_of(loc);
        let w = self.wait(ctx, p, rng, max_wait).await;
        let bot = self.bot.clone().expect("checked above");
        let cached = bot.latest(&topic);
        if let Some(st) = &cached {
            if st.gone {
                return Resp {
                    status: 404,
                    body: Value::Null,
                    text: "gone (pushed not_found)".into(),
                };
            }
            if w == Wait::Updated
                && let Some(data) = &st.data
            {
                ctx.stats.count("ws.view.pushed");
                return Resp {
                    status: 200,
                    body: data.clone(),
                    text: String::new(),
                };
            }
        }
        // Quiet (or reconnecting): ask REST, and cross-check it against the push stream.
        let epoch = bot.epoch();
        let r = play::fetch(ctx, p, loc).await;
        ctx.stats.count("ws.view.rest_fallback");
        if w == Wait::Timeout
            && r.ok()
            && matches!(loc, Loc::Cash(_))
            && let Some(st) = cached
            && let Some(data) = st.data
        {
            let rev = u64_at(&r.body, &["revision"]).unwrap_or(0);
            if rev > st.revision && bot.alive() && bot.epoch() == epoch {
                // REST moved on while the socket was silent: the push must follow promptly.
                let w2 = bot
                    .wait_new(
                        std::slice::from_ref(&topic),
                        &mut self.seen,
                        Duration::from_secs(3),
                    )
                    .await;
                match w2 {
                    Wait::Updated => ctx.stats.count("ws.late_push"),
                    Wait::Closed => {}
                    Wait::Timeout => {
                        let now = bot.latest(&topic).map_or(0, |s| s.revision);
                        if bot.alive() && bot.epoch() == epoch && now < rev {
                            ctx.stats.fail(
                                "ws_missed_update",
                                format!(
                                    "{} {}: REST at revision {rev}, last push {} 3s ago-ish, none followed",
                                    p.name,
                                    loc.label(),
                                    st.revision
                                ),
                            );
                        }
                    }
                }
            } else if rev == st.revision && r.body != data {
                ctx.stats.fail(
                    "ws_rest_mismatch",
                    format!(
                        "{} {}: same revision {rev}, pushed state differs from REST",
                        p.name,
                        loc.label()
                    ),
                );
            } else {
                ctx.stats.count("ws.quiet_consistent");
            }
        }
        if w != Wait::Timeout {
            tokio::time::sleep(play::poll_delay(rng)).await;
        }
        r
    }
}
