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
    /// A new turn began for one player at any of their seats. Internal: used
    /// by long polls (`GET /v1/me/turns`, MCP `wait_for_turn`), not
    /// subscribable over the WebSocket API.
    Turn(Uuid),
}

/// Why a topic string could not be parsed.
#[derive(Debug, thiserror::Error, PartialEq, Eq)]
#[error(
    "unknown topic {0:?}; expected lobby, table:<uuid>, tournament:<uuid> or tournament:<uuid>:table:<n>"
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
            Self::Turn(_) => f.write_str("turn"),
        }
    }
}

/// One listener: a dirty set plus a wake-up. Shared between the [`Hub`] and
/// the task that owns the connection.
#[derive(Debug, Default)]
pub struct Subscriber {
    dirty: Mutex<BTreeSet<Topic>>,
    /// Topics the hub delivers to this listener; kept by the hub so that a
    /// closing connection leaves without a scan of every topic.
    registered: Mutex<BTreeSet<Topic>>,
    wake: Notify,
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // The sets hold plain data, so a poisoned lock is still consistent.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Subscriber {
    /// A fresh listener with nothing dirty.
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    fn mark(&self, topic: &Topic) {
        locked(&self.dirty).insert(topic.clone());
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
        std::mem::take(&mut *locked(&self.dirty))
    }

    /// Resolves when something may have become dirty.
    pub async fn woken(&self) {
        self.wake.notified().await;
    }
}

/// The listeners of one topic.
#[derive(Debug)]
struct Listeners {
    subscribers: Vec<Arc<Subscriber>>,
    /// Changes whenever the topic is published and never repeats for a topic
    /// that changed: it is the hub's change counter at the time (see
    /// [`Hub::epoch`]).
    epoch: u64,
}

/// Registry of listeners per topic. See the [module documentation](self).
#[derive(Debug, Default)]
pub struct Hub {
    listeners: Mutex<BTreeMap<Topic, Listeners>>,
    seq: AtomicU64,
}

impl Hub {
    fn listeners(&self) -> MutexGuard<'_, BTreeMap<Topic, Listeners>> {
        locked(&self.listeners)
    }

    /// Starts delivering `topic` changes to `subscriber` (idempotent).
    pub fn subscribe(&self, subscriber: &Arc<Subscriber>, topic: Topic) {
        let mut map = self.listeners();
        let epoch = self.seq();
        let entry = map.entry(topic.clone()).or_insert_with(|| Listeners {
            subscribers: Vec::new(),
            epoch,
        });
        if !entry.subscribers.iter().any(|s| Arc::ptr_eq(s, subscriber)) {
            entry.subscribers.push(Arc::clone(subscriber));
            locked(&subscriber.registered).insert(topic);
        }
    }

    /// Stops delivering `topic` to `subscriber`.
    pub fn unsubscribe(&self, subscriber: &Arc<Subscriber>, topic: &Topic) {
        let mut map = self.listeners();
        Self::detach(&mut map, subscriber, topic);
    }

    fn detach(map: &mut BTreeMap<Topic, Listeners>, subscriber: &Arc<Subscriber>, topic: &Topic) {
        locked(&subscriber.registered).remove(topic);
        if let Some(entry) = map.get_mut(topic) {
            entry.subscribers.retain(|s| !Arc::ptr_eq(s, subscriber));
            if entry.subscribers.is_empty() {
                map.remove(topic);
            }
        }
    }

    /// Removes `subscriber` from every topic (connection closed); the work is
    /// proportional to its own topics, not to all topics of the hub.
    pub fn remove(&self, subscriber: &Arc<Subscriber>) {
        let topics = std::mem::take(&mut *locked(&subscriber.registered));
        let mut map = self.listeners();
        for topic in &topics {
            Self::detach(&mut map, subscriber, topic);
        }
    }

    /// Announces that `topic` changed. Never blocks beyond a short mutex.
    pub fn publish(&self, topic: &Topic) {
        let epoch = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        if let Some(entry) = self.listeners().get_mut(topic) {
            entry.epoch = epoch;
            for subscriber in &entry.subscribers {
                subscriber.mark(topic);
            }
        }
    }

    /// Consent changes can alter any live seat view without changing its
    /// game revision. Invalidate only subscribed table topics; renderers
    /// suppress unchanged data. This is off the game-action hot path.
    pub(crate) fn publish_live_tables(&self) {
        let mut map = self.listeners();
        let epoch = self.seq.fetch_add(1, Ordering::Relaxed) + 1;
        for (topic, entry) in map.iter_mut() {
            if matches!(topic, Topic::Table(_) | Topic::TournamentTable(..)) {
                entry.epoch = epoch;
                for subscriber in &entry.subscribers {
                    subscriber.mark(topic);
                }
            }
        }
    }

    /// A value that differs between any two states of `topic` separated by a
    /// [`Hub::publish`] of it, or `None` while nobody listens. Listeners that
    /// share a rendering of the topic can keep it exactly as long as the epoch
    /// they read *before* rendering is still current.
    pub fn epoch(&self, topic: &Topic) -> Option<u64> {
        self.listeners().get(topic).map(|entry| entry.epoch)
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

    #[test]
    fn epochs_change_with_every_publish_and_never_repeat_across_lifetimes() {
        let hub = Hub::default();
        let a = Subscriber::new();
        let topic = Topic::Table(Uuid::nil());
        assert_eq!(hub.epoch(&topic), None, "nobody listens");
        hub.subscribe(&a, topic.clone());
        let first = hub.epoch(&topic).expect("listened to");
        assert_eq!(hub.epoch(&topic), Some(first), "stable without a change");
        hub.publish(&Topic::Lobby);
        assert_eq!(hub.epoch(&topic), Some(first), "other topics do not matter");
        hub.publish(&topic);
        let second = hub.epoch(&topic).expect("listened to");
        assert_ne!(second, first);

        // A change while nobody listens is still told by the next epoch.
        hub.remove(&a);
        hub.publish(&topic);
        hub.subscribe(&a, topic.clone());
        assert_ne!(hub.epoch(&topic), Some(second));
    }

    #[test]
    fn leaving_touches_only_the_topics_of_the_listener() {
        let hub = Hub::default();
        let (a, b) = (Subscriber::new(), Subscriber::new());
        let table = Topic::Table(Uuid::from_u128(1));
        hub.subscribe(&a, Topic::Lobby);
        hub.subscribe(&a, table.clone());
        hub.subscribe(&b, table.clone());
        hub.remove(&a);
        assert_eq!(hub.topics(), 1, "b still listens to the table");
        hub.publish(&table);
        assert!(a.take_dirty().is_empty());
        assert_eq!(b.take_dirty(), BTreeSet::from([table.clone()]));
        hub.unsubscribe(&b, &table);
        hub.unsubscribe(&b, &table);
        assert_eq!(hub.topics(), 0);
    }
}
