//! Change notifications for the WebSocket API.
//!
//! The [`Hub`] is a registry of who listens to which [`Topic`]. Writers (the
//! game runtime after a commit, the store after a transaction touched an
//! account) call [`Hub::publish`]; that only inserts the topic into the
//! listeners' *dirty sets* and wakes them. There is no queue and no channel
//! capacity, so a slow or stuck listener can neither block the publisher nor
//! make memory grow: its dirty set holds each topic at most once, and when it
//! finally wakes it renders the latest state of every dirty topic (updates are
//! coalesced by construction).

use std::{
    collections::{BTreeMap, BTreeSet},
    fmt,
    str::FromStr,
    sync::{
        Arc, Mutex, MutexGuard, PoisonError,
        atomic::{AtomicU64, Ordering},
    },
};

use tokio::sync::Notify;
use uuid::Uuid;

/// Something a client can subscribe to.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Topic {
    /// Lists of tables and tournaments.
    Lobby,
    /// One cash table.
    Table(Uuid),
    /// One tournament overview.
    Tournament(Uuid),
    /// One table of a tournament.
    TournamentTable(Uuid, u32),
    /// The balances, deposits and withdrawals of one account.
    Account(Uuid),
}

/// Why a topic string could not be parsed.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "unknown topic {0:?}; expected lobby, account, table:<uuid>, tournament:<uuid> or tournament:<uuid>:table:<n>"
)]
pub struct TopicError(String);

impl FromStr for Topic {
    type Err = TopicError;

    /// Parses `lobby`, `table:<uuid>`, `tournament:<uuid>`,
    /// `tournament:<uuid>:table:<n>`. The `account` topic has no argument on
    /// the wire (it always means the caller's own account), so it is resolved
    /// by the connection and not parsed here.
    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let bad = || TopicError(s.chars().take(64).collect());
        let parts: Vec<&str> = s.split(':').collect();
        match parts.as_slice() {
            ["lobby"] => Ok(Self::Lobby),
            ["table", id] => Ok(Self::Table(id.parse().map_err(|_| bad())?)),
            ["tournament", id] => Ok(Self::Tournament(id.parse().map_err(|_| bad())?)),
            ["tournament", id, "table", n] => Ok(Self::TournamentTable(
                id.parse().map_err(|_| bad())?,
                n.parse().map_err(|_| bad())?,
            )),
            _ => Err(bad()),
        }
    }
}

impl fmt::Display for Topic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Lobby => f.write_str("lobby"),
            Self::Table(id) => write!(f, "table:{id}"),
            Self::Tournament(id) => write!(f, "tournament:{id}"),
            Self::TournamentTable(id, n) => write!(f, "tournament:{id}:table:{n}"),
            Self::Account(_) => f.write_str("account"),
        }
    }
}

/// One listener: a dirty set plus a wake-up. Shared between the [`Hub`] and
/// the task that owns the connection.
#[derive(Debug, Default)]
pub struct Subscriber {
    dirty: Mutex<BTreeSet<Topic>>,
    wake: Notify,
}

impl Subscriber {
    /// A fresh listener with nothing dirty.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn dirty(&self) -> MutexGuard<'_, BTreeSet<Topic>> {
        // The set holds plain data, so a poisoned lock is still consistent.
        self.dirty.lock().unwrap_or_else(PoisonError::into_inner)
    }

    fn mark(&self, topic: &Topic) {
        self.dirty().insert(topic.clone());
        // notify_one stores a permit, so a wake-up that arrives while the
        // owner is busy rendering is not lost.
        self.wake.notify_one();
    }

    /// Marks `topic` dirty by hand (used to resend a snapshot).
    pub fn mark_dirty(&self, topic: &Topic) {
        self.mark(topic);
    }

    /// Takes the dirty topics, leaving the set empty.
    pub fn take_dirty(&self) -> BTreeSet<Topic> {
        std::mem::take(&mut *self.dirty())
    }

    /// Resolves when something may have become dirty.
    pub async fn woken(&self) {
        self.wake.notified().await;
    }
}

/// Registry of listeners per topic. See the [module documentation](self).
#[derive(Debug, Default)]
pub struct Hub {
    listeners: Mutex<BTreeMap<Topic, Vec<Arc<Subscriber>>>>,
    seq: AtomicU64,
}

impl Hub {
    fn listeners(&self) -> MutexGuard<'_, BTreeMap<Topic, Vec<Arc<Subscriber>>>> {
        self.listeners
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    /// Starts delivering `topic` changes to `subscriber` (idempotent).
    pub fn subscribe(&self, subscriber: &Arc<Subscriber>, topic: Topic) {
        let mut map = self.listeners();
        let list = map.entry(topic).or_default();
        if !list.iter().any(|s| Arc::ptr_eq(s, subscriber)) {
            list.push(Arc::clone(subscriber));
        }
    }

    /// Stops delivering `topic` to `subscriber`.
    pub fn unsubscribe(&self, subscriber: &Arc<Subscriber>, topic: &Topic) {
        let mut map = self.listeners();
        if let Some(list) = map.get_mut(topic) {
            list.retain(|s| !Arc::ptr_eq(s, subscriber));
            if list.is_empty() {
                map.remove(topic);
            }
        }
    }

    /// Removes `subscriber` from every topic (connection closed).
    pub fn remove(&self, subscriber: &Arc<Subscriber>) {
        let mut map = self.listeners();
        map.retain(|_, list| {
            list.retain(|s| !Arc::ptr_eq(s, subscriber));
            !list.is_empty()
        });
    }

    /// Announces that `topic` changed. Never blocks beyond a short mutex.
    pub fn publish(&self, topic: &Topic) {
        self.seq.fetch_add(1, Ordering::Relaxed);
        if let Some(list) = self.listeners().get(topic) {
            for subscriber in list {
                subscriber.mark(topic);
            }
        }
    }

    /// Monotonic change counter: the revision of topics that have no revision
    /// of their own (the lobby and accounts).
    pub fn seq(&self) -> u64 {
        self.seq.load(Ordering::Relaxed)
    }

    /// Number of topics somebody listens to (diagnostics and tests).
    pub fn topics(&self) -> usize {
        self.listeners().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn topics_round_trip() {
        let id = Uuid::from_u128(7);
        for topic in [
            Topic::Lobby,
            Topic::Table(id),
            Topic::Tournament(id),
            Topic::TournamentTable(id, 3),
        ] {
            assert_eq!(topic.to_string().parse::<Topic>(), Ok(topic));
        }
        for bad in [
            "",
            "account",
            "table",
            "table:x",
            "tournament:x",
            "lobby:1",
            "table:00000000-0000-0000-0000-000000000007:x",
            "tournament:00000000-0000-0000-0000-000000000007:table:-1",
            "tournament:00000000-0000-0000-0000-000000000007:table",
        ] {
            assert!(bad.parse::<Topic>().is_err(), "{bad:?}");
        }
    }

    #[test]
    fn publish_marks_only_subscribers_and_coalesces() {
        let hub = Hub::default();
        let (a, b) = (Subscriber::new(), Subscriber::new());
        hub.subscribe(&a, Topic::Lobby);
        hub.subscribe(&a, Topic::Lobby);
        hub.subscribe(&b, Topic::Table(Uuid::nil()));
        for _ in 0..1000 {
            hub.publish(&Topic::Lobby);
        }
        assert_eq!(a.take_dirty(), BTreeSet::from([Topic::Lobby]));
        assert!(b.take_dirty().is_empty());
        assert_eq!(hub.seq(), 1000);
        hub.unsubscribe(&a, &Topic::Lobby);
        hub.remove(&b);
        assert_eq!(hub.topics(), 0);
        hub.publish(&Topic::Lobby);
        assert!(a.take_dirty().is_empty());
    }
}
