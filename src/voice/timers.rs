//! When each peer next needs attention, kept ordered so the SFU loop reads the
//! next wake-up from the front instead of asking every peer on every
//! iteration.
//!
//! A peer is rescheduled after each time it is polled (its deadline only
//! changes while it is polled or after an effect that queues it for a poll),
//! so the set holds exactly one entry per peer.

use std::{collections::BTreeSet, time::Instant};

use super::subs::PeerId;

#[derive(Debug, Default)]
pub(super) struct Timers {
    due: BTreeSet<(Instant, PeerId)>,
}

impl Timers {
    /// Moves peer `id` from its `previous` entry to `at`.
    pub(super) fn set(&mut self, id: PeerId, previous: Option<Instant>, at: Instant) {
        if let Some(previous) = previous {
            self.due.remove(&(previous, id));
        }
        self.due.insert((at, id));
    }

    /// Forgets peer `id`, whose entry is at `at`.
    pub(super) fn clear(&mut self, id: PeerId, at: Option<Instant>) {
        if let Some(at) = at {
            self.due.remove(&(at, id));
        }
    }

    /// The earliest deadline.
    pub(super) fn next(&self) -> Option<Instant> {
        self.due.first().map(|(at, _)| *at)
    }

    /// Removes and returns the peers due at `now`.
    pub(super) fn take_due(&mut self, now: Instant, due: &mut Vec<PeerId>) {
        while let Some(&(at, id)) = self.due.first() {
            if at > now {
                break;
            }
            self.due.pop_first();
            due.push(id);
        }
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.due.len()
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn the_front_is_the_earliest_and_rescheduling_replaces() {
        let start = Instant::now();
        let at = |ms| start + Duration::from_millis(ms);
        let mut timers = Timers::default();
        assert_eq!(timers.next(), None);
        timers.set(1, None, at(50));
        timers.set(2, None, at(20));
        timers.set(3, None, at(80));
        assert_eq!(timers.next(), Some(at(20)));
        timers.set(2, Some(at(20)), at(100));
        assert_eq!((timers.next(), timers.len()), (Some(at(50)), 3));

        let mut due = Vec::new();
        timers.take_due(at(60), &mut due);
        assert_eq!(due, [1]);
        timers.clear(3, Some(at(80)));
        assert_eq!((timers.next(), timers.len()), (Some(at(100)), 1));
        due.clear();
        timers.take_due(at(99), &mut due);
        assert!(due.is_empty());
        timers.take_due(at(100), &mut due);
        assert_eq!(due, [2]);
        assert_eq!(timers.next(), None);
    }
}
