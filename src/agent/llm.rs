//! OpenAI-compatible chat completions that keep trying while the caller has
//! time. Provider content never reaches the logs.
//!
//! No output limit is sent: a reasoning model spends the same allowance on its
//! thoughts and its answer, so a small one ends in an empty reply. Time is the
//! only budget, and the caller sets it.

use std::{
    sync::{
        Arc,
        atomic::{AtomicU8, AtomicU64, Ordering::Relaxed},
    },
    time::Duration,
};

use reqwest::{StatusCode, Url, header::RETRY_AFTER};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::{Value, json};
use tokio::time::{Instant, sleep, timeout_at};

use crate::poker::rng;

use super::{Result, api::base_url};

/// How many wrong answers in a row are corrected before giving up.
const MAX_CORRECTIONS: u32 = 3;
/// First pause before a transient failure is tried again.
const RETRY_MS: u64 = 250;
const MAX_RETRY_MS: u64 = 4_000;

/// Why a question went unanswered.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Failure {
    /// Time ran out, whatever went wrong before.
    Timeout,
    /// The provider refuses this key, model or request; asking again is
    /// pointless until the operator changes something.
    Refused(StatusCode),
    /// It kept answering with something unusable.
    Invalid,
}

impl Failure {
    pub(super) fn name(self) -> &'static str {
        match self {
            Self::Timeout => "timeout",
            Self::Refused(_) => "provider_refused",
            Self::Invalid => "invalid_decision",
        }
    }
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Timeout => f.write_str("the model did not answer in time"),
            Self::Refused(status) => write!(
                f,
                "the model provider answered HTTP {status}; check OPENAI_API_KEY, OPENAI_MODEL and the account's credit"
            ),
            Self::Invalid => f.write_str("the model gave no usable answer"),
        }
    }
}

impl std::error::Error for Failure {}

/// What to ask: the instructions, the data and the shape of the answer.
pub(super) struct Question<'a> {
    pub(super) system: &'a str,
    pub(super) data: &'a Value,
    pub(super) name: &'static str,
    pub(super) schema: Value,
}

/// Cheap to clone; clones share what was learnt about the provider and the
/// token count.
#[derive(Clone)]
pub(super) struct Llm {
    client: reqwest::Client,
    url: Url,
    key: Arc<str>,
    model: Arc<str>,
    shared: Arc<Shared>,
}

#[derive(Default)]
struct Shared {
    /// 0: JSON schema, 1: JSON object, 2: plain text.
    format: AtomicU8,
    prompt_tokens: AtomicU64,
    completion_tokens: AtomicU64,
    retries: AtomicU64,
}

/// Tokens the provider counted, over all clones.
#[derive(Clone, Copy, Debug, Default, Deserialize, serde::Serialize)]
pub(super) struct Usage {
    #[serde(default)]
    pub(super) prompt_tokens: u64,
    #[serde(default)]
    pub(super) completion_tokens: u64,
}

#[derive(Deserialize)]
struct Reply {
    #[serde(default)]
    choices: Vec<Choice>,
    usage: Option<Usage>,
}

#[derive(Deserialize)]
struct Choice {
    message: Message,
}

#[derive(Deserialize)]
struct Message {
    content: Option<String>,
}

enum Sent {
    Answer(Option<String>),
    /// Worth another try, after this long at least.
    Again(Duration),
    /// The request was rephrased for this provider; send it at once.
    Rephrased,
    Refused(StatusCode),
}

impl Llm {
    pub(super) fn from_env() -> Result<Self> {
        let required = |name| {
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty())
                .ok_or_else(|| {
                    format!(
                        "{name} is not set; set it, or use --policy rules to play without a model"
                    )
                })
        };
        Self::new(
            base_url(&required("OPENAI_BASE_URL")?)?,
            required("OPENAI_API_KEY")?,
            required("OPENAI_MODEL")?,
        )
    }

    pub(super) fn new(base: Url, key: String, model: String) -> Result<Self> {
        Ok(Self {
            // Every request carries its own deadline; this only bounds a leak.
            client: crate::http::build_client(Duration::from_secs(300))?,
            url: base.join("chat/completions")?,
            key: key.into(),
            model: model.into(),
            shared: Arc::default(),
        })
    }

    pub(super) fn usage(&self) -> Usage {
        Usage {
            prompt_tokens: self.shared.prompt_tokens.load(Relaxed),
            completion_tokens: self.shared.completion_tokens.load(Relaxed),
        }
    }

    pub(super) fn retries(&self) -> u64 {
        self.shared.retries.load(Relaxed)
    }

    /// Asks until `accept` takes an answer or `deadline` passes. Lost
    /// connections, rate limits and outages are tried again; a wrong answer is
    /// sent back with what is wrong with it.
    pub(super) async fn ask<T: DeserializeOwned, R>(
        &self,
        question: &Question<'_>,
        deadline: Instant,
        accept: impl Fn(T) -> Result<R, String>,
    ) -> Result<R, Failure> {
        let mut messages = vec![
            json!({"role": "system", "content": question.system}),
            json!({"role": "user", "content": question.data.to_string()}),
        ];
        let mut pause = RETRY_MS;
        let mut wrong = 0;
        loop {
            let sent = timeout_at(deadline, self.send(question, &messages))
                .await
                .map_err(|_| Failure::Timeout)?;
            match sent {
                Sent::Answer(content) => {
                    let content = content.unwrap_or_default();
                    let problem = match parse_object(&content) {
                        Some(answer) => match accept(answer) {
                            Ok(accepted) => return Ok(accepted),
                            Err(problem) => problem,
                        },
                        None if content.trim().is_empty() => "The reply was empty.".into(),
                        None => "The reply was not one JSON object of the requested shape.".into(),
                    };
                    wrong += 1;
                    if wrong > MAX_CORRECTIONS {
                        return Err(Failure::Invalid);
                    }
                    messages.truncate(2);
                    if !content.trim().is_empty() {
                        messages.push(json!({"role": "assistant", "content": content}));
                    }
                    messages.push(json!({
                        "role": "user",
                        "content": format!("{problem} Reply again with only the corrected JSON object."),
                    }));
                }
                Sent::Rephrased => continue,
                Sent::Refused(status) => return Err(Failure::Refused(status)),
                Sent::Again(at_least) => {
                    let wait = at_least.max(Duration::from_millis(
                        pause / 2 + rng::below(pause as usize) as u64,
                    ));
                    if Instant::now() + wait >= deadline {
                        return Err(Failure::Timeout);
                    }
                    sleep(wait).await;
                    pause = (pause * 2).min(MAX_RETRY_MS);
                }
            }
            self.shared.retries.fetch_add(1, Relaxed);
        }
    }

    /// Like [`ask`](Self::ask), but a request that is still unanswered halfway
    /// to the deadline gets company, and the first usable answer wins: slow
    /// replies are mostly bad luck with one connection or replica.
    pub(super) async fn ask_urgently<T: DeserializeOwned, R>(
        &self,
        question: &Question<'_>,
        deadline: Instant,
        accept: impl Fn(T) -> Result<R, String>,
    ) -> Result<R, Failure> {
        let now = Instant::now();
        let half = now + deadline.saturating_duration_since(now) / 2;
        let first = self.ask(question, deadline, &accept);
        tokio::pin!(first);
        if let Ok(answer) = timeout_at(half, &mut first).await {
            return answer;
        }
        let second = self.ask(question, deadline, &accept);
        tokio::pin!(second);
        // A failure of one still leaves the other its time.
        tokio::select! {
            answer = &mut first => match answer {
                Ok(answer) => Ok(answer),
                Err(_) => second.await,
            },
            answer = &mut second => match answer {
                Ok(answer) => Ok(answer),
                Err(_) => first.await,
            },
        }
    }

    async fn send(&self, question: &Question<'_>, messages: &[Value]) -> Sent {
        let mut body = json!({"model": &*self.model, "messages": messages});
        let format = self.shared.format.load(Relaxed);
        match format {
            0 => {
                body["response_format"] = json!({
                    "type": "json_schema",
                    "json_schema": {"name": question.name, "strict": true, "schema": question.schema}
                });
            }
            1 => body["response_format"] = json!({"type": "json_object"}),
            _ => {}
        }
        let request = self
            .client
            .post(self.url.clone())
            .bearer_auth(&self.key)
            .json(&body);
        let Ok(response) = request.send().await else {
            return Sent::Again(Duration::ZERO);
        };
        let status = response.status();
        if status.is_success() {
            let Ok(reply) = response.json::<Reply>().await else {
                return Sent::Again(Duration::ZERO);
            };
            if let Some(usage) = reply.usage {
                let shared = &self.shared;
                shared.prompt_tokens.fetch_add(usage.prompt_tokens, Relaxed);
                shared
                    .completion_tokens
                    .fetch_add(usage.completion_tokens, Relaxed);
            }
            let content = reply.choices.into_iter().next();
            return Sent::Answer(content.and_then(|choice| choice.message.content));
        }
        if matches!(
            status,
            StatusCode::REQUEST_TIMEOUT | StatusCode::CONFLICT | StatusCode::TOO_MANY_REQUESTS
        ) || status.is_server_error()
        {
            let seconds = response
                .headers()
                .get(RETRY_AFTER)
                .and_then(|value| value.to_str().ok()?.trim().parse().ok())
                .unwrap_or(0);
            return Sent::Again(Duration::from_secs(seconds));
        }
        // Support for structured output ranges from schemas to none at all.
        if matches!(
            status,
            StatusCode::BAD_REQUEST | StatusCode::NOT_FOUND | StatusCode::UNPROCESSABLE_ENTITY
        ) && format < 2
        {
            let error = response.text().await.unwrap_or_default();
            let error = error.to_ascii_lowercase();
            if ["response_format", "json", "schema"]
                .iter()
                .any(|word| error.contains(word))
            {
                self.shared.format.fetch_max(format + 1, Relaxed);
                return Sent::Rephrased;
            }
        }
        Sent::Refused(status)
    }
}

fn parse_object<T: DeserializeOwned>(content: &str) -> Option<T> {
    serde_json::from_str(content).ok().or_else(|| {
        let object = content.get(content.find('{')?..=content.rfind('}')?)?;
        serde_json::from_str(object).ok()
    })
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::AtomicUsize;

    use super::*;
    use crate::testutil;

    #[test]
    fn accepts_wrapped_json_but_not_two_decisions() {
        assert_eq!(
            parse_object::<Value>("```json\n{\"action\":\"check\"}\n```"),
            Some(json!({"action": "check"}))
        );
        assert_eq!(
            parse_object::<Value>("{\"action\":\"check\"} {\"action\":\"fold\"}"),
            None
        );
    }

    /// Answers the n-th request with the n-th reply and repeats the last.
    async fn provider(
        replies: Vec<(u16, String)>,
    ) -> (Llm, Arc<std::sync::Mutex<Vec<testutil::Req>>>) {
        let next = AtomicUsize::new(0);
        let (url, log) = testutil::serve(move |_| {
            let i = next.fetch_add(1, Relaxed).min(replies.len() - 1);
            replies[i].clone()
        })
        .await;
        let llm = Llm::new(base_url(&url).unwrap(), "key".into(), "model".into()).unwrap();
        (llm, log)
    }

    fn content(text: &str) -> (u16, String) {
        let reply = json!({
            "choices": [{"message": {"content": text}, "finish_reason": "stop"}],
            "usage": {"prompt_tokens": 10, "completion_tokens": 5}
        });
        (200, reply.to_string())
    }

    async fn number(llm: &Llm, limit: Duration) -> Result<u64, Failure> {
        let question = Question {
            system: "Pick a number.",
            data: &json!({}),
            name: "number",
            schema: json!({"type": "object"}),
        };
        llm.ask(&question, Instant::now() + limit, |answer: Value| {
            answer["n"].as_u64().ok_or_else(|| "n is missing.".into())
        })
        .await
    }

    #[tokio::test]
    async fn outages_and_wrong_answers_are_overcome_within_the_time() {
        let (llm, log) = provider(vec![
            (503, "{}".into()),
            (429, "{}".into()),
            content(""),
            content("{\"m\":1}"),
            content("{\"n\":7}"),
        ])
        .await;
        assert_eq!(number(&llm, Duration::from_secs(10)).await, Ok(7));
        assert_eq!(llm.usage().completion_tokens, 15);
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 5);
        assert!(!log[0].body.contains("max_"), "no output limit is sent");
        assert!(
            log[4].body.contains("n is missing."),
            "it learns what was wrong"
        );
    }

    #[tokio::test]
    async fn an_unsupported_answer_format_is_dropped_for_good() {
        let refusal = r#"{"error":{"message":"response_format is not supported"}}"#;
        let (llm, log) = provider(vec![
            (400, refusal.into()),
            (400, refusal.into()),
            content("{\"n\":1}"),
        ])
        .await;
        for _ in 0..2 {
            assert_eq!(number(&llm, Duration::from_secs(5)).await, Ok(1));
        }
        let log = log.lock().unwrap();
        assert_eq!(log.len(), 4);
        assert!(!log[3].body.contains("response_format"));
    }

    #[tokio::test]
    async fn a_rejected_key_and_a_dead_provider_fail_for_what_they_are() {
        let (llm, log) = provider(vec![(401, "{}".into())]).await;
        assert_eq!(
            number(&llm, Duration::from_secs(5)).await,
            Err(Failure::Refused(StatusCode::UNAUTHORIZED))
        );
        assert_eq!(log.lock().unwrap().len(), 1, "it does not hammer");
        let (llm, _) = provider(vec![(503, "{}".into())]).await;
        assert_eq!(
            number(&llm, Duration::from_millis(400)).await,
            Err(Failure::Timeout)
        );
    }
}
