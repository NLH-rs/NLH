//! The nlh HTTP client. EVERY call to the server goes through this module, so adapting the
//! simulator to API changes means editing paths / payload shapes here (and the tolerant view
//! parsers in `view.rs`). Each request is classified: any 5xx is recorded as a hard failure.
use super::stats::Stats;
use base64::{Engine as _, engine::general_purpose::STANDARD};
use reqwest::Method;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

#[derive(Clone, Debug)]
pub struct Resp {
    pub status: u16,
    pub body: Value,
    pub text: String,
}

impl Resp {
    pub fn ok(&self) -> bool {
        (200..300).contains(&self.status)
    }
    pub fn client_err(&self) -> bool {
        (400..500).contains(&self.status)
    }
    pub fn code(&self) -> &str {
        self.body.get("error").and_then(Value::as_str).unwrap_or("")
    }
    /// `status error_code` for logs.
    pub fn brief(&self) -> String {
        format!(
            "{} {} {}",
            self.status,
            self.code(),
            self.body
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("")
        )
    }
}

pub enum Body {
    None,
    Json(Value),
    /// Raw bytes with an explicit content type (malformed JSON, oversized bodies, ...).
    Raw(Vec<u8>, &'static str),
}

/// Requests nlh guards with an Altcha proof of work (`[altcha]` in `nlh.toml`).
fn needs_proof(method: &Method, path: &str) -> bool {
    *method == Method::POST && matches!(path, "/v1/accounts" | "/v1/tables" | "/v1/tournaments")
}

/// Solves an Altcha v1 challenge (`sha256(salt + number) == challenge`, `number <= maxnumber`) and
/// returns the value of the `Altcha` header, or `None` if the challenge cannot be solved.
fn solve_altcha(challenge: &Value) -> Option<String> {
    let text = |k: &str| challenge.get(k).and_then(Value::as_str);
    let (salt, wanted) = (text("salt")?, text("challenge")?);
    let max = challenge.get("maxnumber").and_then(Value::as_u64)?;
    let number = (0..=max).find(|n| {
        let mut h = Sha256::new();
        h.update(salt.as_bytes());
        h.update(n.to_string().as_bytes());
        h.finalize()
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect::<String>()
            == wanted
    })?;
    let payload = json!({
        "algorithm": text("algorithm")?,
        "challenge": wanted,
        "number": number,
        "salt": salt,
        "signature": text("signature")?,
    });
    Some(STANDARD.encode(payload.to_string()))
}

/// `outer: inner: root cause` (reqwest's Display alone hides the cause).
fn error_chain(e: &dyn std::error::Error) -> String {
    let mut out = e.to_string();
    let mut src = e.source();
    while let Some(s) = src {
        out.push_str(": ");
        out.push_str(&s.to_string());
        src = s.source();
    }
    out
}

#[derive(Clone)]
pub struct Api {
    http: reqwest::Client,
    base: Arc<Mutex<String>>,
    pub stats: Arc<Stats>,
    pub admin_token: String,
    /// Set while the harness restarts the server: connection errors are then waited out (the
    /// request never reached the server) instead of being recorded as failures.
    pub restarting: Arc<AtomicBool>,
}

impl Api {
    pub fn new(base: &str, admin_token: &str, stats: Arc<Stats>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(30))
            .pool_max_idle_per_host(32)
            .build()
            .expect("http client");
        Self {
            http,
            base: Arc::new(Mutex::new(base.trim_end_matches('/').to_string())),
            stats,
            admin_token: admin_token.to_string(),
            restarting: Arc::new(AtomicBool::new(false)),
        }
    }

    pub fn base(&self) -> String {
        self.base.lock().unwrap().clone()
    }

    /// The published port may change when the container restarts.
    pub fn set_base(&self, base: &str) {
        *self.base.lock().unwrap() = base.trim_end_matches('/').to_string();
    }

    /// One request. Retries on 429 (honouring Retry-After); records every status.
    pub async fn send(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Body,
        label: &str,
    ) -> Resp {
        self.send_inner(method, path, token, body, label, true)
            .await
    }

    /// Like `send`, but a transport error is returned as status 0 without being recorded as a failure.
    pub async fn raw_lenient(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Body,
        label: &str,
    ) -> Resp {
        self.send_inner(method, path, token, body, label, false)
            .await
    }

    async fn send_inner(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Body,
        label: &str,
        strict: bool,
    ) -> Resp {
        let mut attempt = 0;
        let mut stale_retried = false;
        let started = Instant::now();
        // One proof serves every retry: a request refused by the rate limit
        // never reaches the check that spends it.
        let proof = if needs_proof(&method, path) {
            self.proof().await
        } else {
            None
        };
        loop {
            let used_base = self.base();
            let mut rb = self
                .http
                .request(method.clone(), format!("{used_base}{path}"));
            if let Some(t) = token {
                rb = rb.bearer_auth(t);
            }
            if let Some(proof) = &proof {
                rb = rb.header("altcha", proof);
            }
            rb = match &body {
                Body::None => rb,
                Body::Json(v) => rb.json(v),
                Body::Raw(b, ct) => rb.header("content-type", *ct).body(b.clone()),
            };
            let out = match rb.send().await {
                Ok(r) => {
                    let status = r.status().as_u16();
                    let retry = r
                        .headers()
                        .get("retry-after")
                        .and_then(|v| v.to_str().ok())
                        .and_then(|s| s.parse::<u64>().ok());
                    let text = r.text().await.unwrap_or_default();
                    let body = serde_json::from_str(&text).unwrap_or(Value::Null);
                    (Resp { status, body, text }, retry)
                }
                Err(e) => {
                    // The server moved to another published port while this attempt was in flight
                    // (a connection error to the old address says nothing about the new one).
                    if e.is_connect() && self.base() != used_base {
                        self.stats.count("restart.connect_retries");
                        continue;
                    }
                    // During a restart a refused connection means the request was never sent, and reads are
                    // safe to repeat: wait for the server to come back.
                    if self.restarting.load(Ordering::Relaxed)
                        && (e.is_connect() || method == Method::GET)
                        && started.elapsed() < Duration::from_secs(180)
                    {
                        self.stats.count("restart.connect_retries");
                        tokio::time::sleep(Duration::from_millis(500)).await;
                        continue;
                    }
                    // A pooled keep-alive connection the server closed at the same moment
                    // ("connection closed before message completed"): reads are idempotent,
                    // so a GET is repeated once on a fresh connection.
                    if method == Method::GET && !stale_retried && e.is_request() {
                        stale_retried = true;
                        self.stats.count("http.stale_connection_retried");
                        continue;
                    }
                    if self.restarting.load(Ordering::Relaxed) {
                        self.stats.count("restart.transport_errors");
                    } else if strict {
                        self.stats
                            .fail("transport", format!("{method} {path}: {}", error_chain(&e)));
                    }
                    return Resp {
                        status: 0,
                        body: Value::Null,
                        text: e.to_string(),
                    };
                }
            };
            let (resp, retry) = out;
            self.stats.status(label, resp.status);
            if resp.status == 429 && attempt < 5 {
                attempt += 1;
                self.stats.count("http_429_retried");
                tokio::time::sleep(Duration::from_secs(retry.unwrap_or(1).min(5))).await;
                continue;
            }
            if resp.status >= 500 {
                let t: String = resp.text.chars().take(200).collect();
                self.stats.fail(
                    "http_5xx",
                    format!("{method} {path} -> {} {t}", resp.status),
                );
            }
            return resp;
        }
    }

    /// A solved challenge from `GET /v1/altcha`; `None` when the server has
    /// the proof of work switched off (404) or answers unusably.
    async fn proof(&self) -> Option<String> {
        let resp = self
            .http
            .get(format!("{}/v1/altcha", self.base()))
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let challenge: Value = resp.json().await.ok()?;
        tokio::task::spawn_blocking(move || solve_altcha(&challenge))
            .await
            .ok()?
    }

    async fn j(
        &self,
        m: Method,
        path: &str,
        tok: Option<&str>,
        v: Option<Value>,
        label: &str,
    ) -> Resp {
        self.send(m, path, tok, v.map_or(Body::None, Body::Json), label)
            .await
    }

    // ---- public ----
    pub async fn healthz(&self) -> Resp {
        self.j(Method::GET, "/healthz", None, None, "healthz").await
    }
    pub async fn readyz(&self) -> Resp {
        self.j(Method::GET, "/readyz", None, None, "readyz").await
    }
    pub async fn assets(&self) -> Resp {
        self.j(Method::GET, "/v1/assets", None, None, "assets")
            .await
    }
    pub async fn create_account(&self, name: &str) -> Resp {
        self.j(
            Method::POST,
            "/v1/accounts",
            None,
            Some(json!({"name": name})),
            "create_account",
        )
        .await
    }

    // ---- account ----
    pub async fn me(&self, t: &str) -> Resp {
        self.j(Method::GET, "/v1/me", Some(t), None, "me").await
    }
    pub async fn rotate_token(&self, t: &str) -> Resp {
        self.j(Method::POST, "/v1/me/token", Some(t), None, "rotate_token")
            .await
    }
    pub async fn set_payout(&self, t: &str, address: Option<&str>, auto: bool) -> Resp {
        self.j(
            Method::PUT,
            "/v1/me/payout",
            Some(t),
            Some(json!({"address": address, "auto_withdraw": auto})),
            "set_payout",
        )
        .await
    }
    pub async fn deposit_address(&self, t: &str) -> Resp {
        self.j(
            Method::GET,
            "/v1/deposit-address",
            Some(t),
            None,
            "deposit_address",
        )
        .await
    }
    pub async fn deposits(&self, t: &str) -> Resp {
        self.j(
            Method::GET,
            "/v1/deposits?limit=200",
            Some(t),
            None,
            "deposits",
        )
        .await
    }

    // ---- withdrawals ----
    pub async fn withdraw(&self, t: &str, body: Value) -> Resp {
        self.j(
            Method::POST,
            "/v1/withdrawals",
            Some(t),
            Some(body),
            "withdraw",
        )
        .await
    }
    pub async fn withdrawals(&self, t: &str) -> Resp {
        self.j(
            Method::GET,
            "/v1/withdrawals?limit=200",
            Some(t),
            None,
            "withdrawals",
        )
        .await
    }
    pub async fn withdrawal(&self, t: &str, id: &str) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/withdrawals/{id}"),
            Some(t),
            None,
            "withdrawal",
        )
        .await
    }
    pub async fn cancel_withdrawal(&self, t: &str, id: &str) -> Resp {
        self.j(
            Method::DELETE,
            &format!("/v1/withdrawals/{id}"),
            Some(t),
            None,
            "cancel_withdrawal",
        )
        .await
    }

    // ---- cash tables ----
    pub async fn tables(&self, t: &str) -> Resp {
        self.j(Method::GET, "/v1/tables?limit=200", Some(t), None, "tables")
            .await
    }
    pub async fn create_table(&self, t: &str, body: Value) -> Resp {
        self.j(
            Method::POST,
            "/v1/tables",
            Some(t),
            Some(body),
            "create_table",
        )
        .await
    }
    pub async fn quick_seat(&self, t: &str, body: Value) -> Resp {
        self.j(
            Method::POST,
            "/v1/tables/seat",
            Some(t),
            Some(body),
            "quick_seat",
        )
        .await
    }
    pub async fn table(&self, t: &str, id: &str) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/tables/{id}"),
            Some(t),
            None,
            "table_view",
        )
        .await
    }
    pub async fn join(&self, t: &str, id: &str, buy_in: u64, seat: Option<u64>) -> Resp {
        let mut b = json!({"buy_in": buy_in});
        if let Some(s) = seat {
            b["seat"] = json!(s);
        }
        self.j(
            Method::POST,
            &format!("/v1/tables/{id}/join"),
            Some(t),
            Some(b),
            "join",
        )
        .await
    }
    pub async fn rebuy(&self, t: &str, id: &str, chips: Value) -> Resp {
        self.j(
            Method::POST,
            &format!("/v1/tables/{id}/rebuy"),
            Some(t),
            Some(json!({"chips": chips})),
            "rebuy",
        )
        .await
    }
    pub async fn leave(&self, t: &str, id: &str) -> Resp {
        self.j(
            Method::POST,
            &format!("/v1/tables/{id}/leave"),
            Some(t),
            None,
            "leave",
        )
        .await
    }
    pub async fn act(&self, t: &str, id: &str, revision: u64, action: Value) -> Resp {
        self.j(
            Method::POST,
            &format!("/v1/tables/{id}/actions"),
            Some(t),
            Some(json!({"revision": revision, "action": action})),
            "table_action",
        )
        .await
    }
    pub async fn delete_table(&self, t: &str, id: &str) -> Resp {
        self.j(
            Method::DELETE,
            &format!("/v1/tables/{id}"),
            Some(t),
            None,
            "delete_table",
        )
        .await
    }

    // ---- tournaments ----
    pub async fn tournaments(&self, t: &str) -> Resp {
        self.j(
            Method::GET,
            "/v1/tournaments?limit=200",
            Some(t),
            None,
            "tournaments",
        )
        .await
    }
    pub async fn create_tournament(&self, t: &str, body: Value) -> Resp {
        self.j(
            Method::POST,
            "/v1/tournaments",
            Some(t),
            Some(body),
            "create_tournament",
        )
        .await
    }
    pub async fn tournament(&self, t: &str, id: &str) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/tournaments/{id}"),
            Some(t),
            None,
            "tournament_view",
        )
        .await
    }
    pub async fn tournament_op(&self, t: &str, id: &str, op: &str) -> Resp {
        self.j(
            Method::POST,
            &format!("/v1/tournaments/{id}/{op}"),
            Some(t),
            None,
            &format!("tournament_{op}"),
        )
        .await
    }
    pub async fn tournament_table(&self, t: &str, id: &str, table: u64) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/tournaments/{id}/tables/{table}"),
            Some(t),
            None,
            "tournament_table_view",
        )
        .await
    }
    pub async fn tournament_act(
        &self,
        t: &str,
        id: &str,
        table: u64,
        revision: u64,
        action: Value,
    ) -> Resp {
        self.j(
            Method::POST,
            &format!("/v1/tournaments/{id}/tables/{table}/actions"),
            Some(t),
            Some(json!({"revision": revision, "action": action})),
            "tournament_action",
        )
        .await
    }

    // ---- admin ----
    pub async fn treasury(&self) -> Resp {
        self.j(
            Method::GET,
            "/v1/admin/treasury",
            Some(&self.admin_token.clone()),
            None,
            "admin_treasury",
        )
        .await
    }
    pub async fn admin_withdrawals(&self, status: &str) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/admin/withdrawals?status={status}&limit=200"),
            Some(&self.admin_token.clone()),
            None,
            "admin_withdrawals",
        )
        .await
    }

    pub async fn admin_revenue(&self, query: &str) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/admin/revenue{query}"),
            Some(&self.admin_token.clone()),
            None,
            "admin_revenue",
        )
        .await
    }
    pub async fn admin_deposits(&self, status: &str) -> Resp {
        self.j(
            Method::GET,
            &format!("/v1/admin/deposits?status={status}&limit=200"),
            Some(&self.admin_token.clone()),
            None,
            "admin_deposits",
        )
        .await
    }
    pub async fn ws_ticket(&self, t: &str) -> Resp {
        self.j(Method::POST, "/v1/ws/ticket", Some(t), None, "ws_ticket")
            .await
    }

    /// Escape hatch for the fuzzer: arbitrary method/path/auth/body.
    pub async fn raw(
        &self,
        method: Method,
        path: &str,
        token: Option<&str>,
        body: Body,
        label: &str,
    ) -> Resp {
        self.send(method, path, token, body, label).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solves_a_v1_challenge_and_builds_the_header() {
        let salt = "00ff?expires=1767225900&";
        let mut hash = Sha256::new();
        hash.update(salt.as_bytes());
        hash.update(b"137");
        let challenge = json!({
            "algorithm": "SHA-256",
            "challenge": hash.finalize().iter().map(|b| format!("{b:02x}")).collect::<String>(),
            "maxnumber": 1000,
            "salt": salt,
            "signature": "ab",
        });
        let header = solve_altcha(&challenge).expect("solvable");
        let payload: Value = serde_json::from_slice(&STANDARD.decode(header).unwrap()).unwrap();
        assert_eq!(payload["number"], 137);
        assert_eq!(payload["salt"], salt);
        assert_eq!(payload["signature"], "ab");
        // A challenge whose number lies beyond maxnumber has no solution.
        assert!(solve_altcha(&json!({"maxnumber": 10, "salt": salt, "challenge": challenge["challenge"], "algorithm": "SHA-256", "signature": "ab"})).is_none());
    }

    #[test]
    fn only_the_guarded_endpoints_carry_a_proof() {
        assert!(needs_proof(&Method::POST, "/v1/accounts"));
        assert!(needs_proof(&Method::POST, "/v1/tables"));
        assert!(needs_proof(&Method::POST, "/v1/tournaments"));
        assert!(!needs_proof(&Method::POST, "/v1/tables/seat"));
        assert!(!needs_proof(&Method::GET, "/v1/tables"));
    }
}
