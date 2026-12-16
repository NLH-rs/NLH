//! What one peer receives: the forwarded tracks of the other peers in its room
//! and the state of each one's m-line on this peer's connection.
//!
//! The server is the only offerer after the first exchange, so every change
//! goes through a small state machine: a track is queued (`ToOpen`), put into
//! an offer (`Negotiating`), live once the client answered (`Open`) and, when
//! its source leaves, queued for removal (`ToStop`) and removed by a further
//! offer (`NegotiatingStop`). While an offer is pending nothing else is
//! offered; further changes are batched into the next one.
//!
//! Pure bookkeeping (no sockets, no `Rtc`), so it is unit-tested directly.

use str0m::media::{MediaKind, Mid};
use uuid::Uuid;

/// Identifies a peer for the lifetime of the process.
pub(super) type PeerId = u64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    ToOpen,
    Negotiating(Mid),
    Open(Mid),
    ToStop(Mid),
    NegotiatingStop(Mid),
}

#[derive(Debug)]
struct Sub {
    src: PeerId,
    player: Uuid,
    src_mid: Mid,
    kind: MediaKind,
    state: State,
    /// The source left while this track was in an offer.
    gone: bool,
}

/// One change of an offer, as the caller must apply it to its `Rtc`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Change {
    /// Add a send-only m-line of `kind` carrying `player`'s media; returns its mid.
    Add { kind: MediaKind, player: Uuid },
    /// Stop the m-line.
    Stop(Mid),
}

/// A track that became live: `(source peer, mid at the source, kind)`.
pub(super) type Opened = (PeerId, Mid, MediaKind);

/// The tracks a peer receives.
#[derive(Debug, Default)]
pub(super) struct Subs {
    items: Vec<Sub>,
}

impl Subs {
    /// Queues a track of `src` (at most once per source mid).
    pub(super) fn add(&mut self, src: PeerId, player: Uuid, src_mid: Mid, kind: MediaKind) {
        if self
            .items
            .iter()
            .any(|s| s.src == src && s.src_mid == src_mid)
        {
            return;
        }
        self.items.push(Sub {
            src,
            player,
            src_mid,
            kind,
            state: State::ToOpen,
            gone: false,
        });
    }

    /// The source left: queued tracks vanish, live ones are queued for removal
    /// and tracks in a pending offer are removed once it is answered.
    pub(super) fn remove_source(&mut self, src: PeerId) {
        self.items.retain_mut(|s| {
            if s.src != src {
                return true;
            }
            s.gone = true;
            match s.state {
                State::ToOpen => false,
                State::Open(m) => {
                    s.state = State::ToStop(m);
                    true
                }
                State::Negotiating(_) | State::ToStop(_) | State::NegotiatingStop(_) => true,
            }
        });
    }

    /// Whether a new offer would carry changes.
    pub(super) fn needs_offer(&self) -> bool {
        self.items
            .iter()
            .any(|s| matches!(s.state, State::ToOpen | State::ToStop(_)))
    }

    /// Moves every queued change into an offer, asking `apply` to perform it
    /// (it returns the new mid for [`Change::Add`]). Returns whether anything
    /// was planned.
    pub(super) fn plan(&mut self, mut apply: impl FnMut(Change) -> Option<Mid>) -> bool {
        let mut any = false;
        for s in &mut self.items {
            match s.state {
                State::ToOpen => {
                    if let Some(mid) = apply(Change::Add {
                        kind: s.kind,
                        player: s.player,
                    }) {
                        s.state = State::Negotiating(mid);
                        any = true;
                    }
                }
                State::ToStop(mid) => {
                    apply(Change::Stop(mid));
                    s.state = State::NegotiatingStop(mid);
                    any = true;
                }
                _ => {}
            }
        }
        any
    }

    /// The offer could not be sent: queue its changes again.
    pub(super) fn rollback(&mut self) {
        for s in &mut self.items {
            match s.state {
                State::Negotiating(_) => s.state = State::ToOpen,
                State::NegotiatingStop(m) => s.state = State::ToStop(m),
                _ => {}
            }
        }
    }

    /// The client answered the pending offer. Returns the tracks that are now live.
    pub(super) fn answered(&mut self) -> Vec<Opened> {
        let mut opened = Vec::new();
        self.items.retain_mut(|s| match s.state {
            State::Negotiating(m) => {
                if s.gone {
                    s.state = State::ToStop(m);
                } else {
                    s.state = State::Open(m);
                    opened.push((s.src, s.src_mid, s.kind));
                }
                true
            }
            State::NegotiatingStop(_) => false,
            _ => true,
        });
        opened
    }

    /// The live mid on this connection that carries `(src, src_mid)`.
    pub(super) fn out_mid(&self, src: PeerId, src_mid: Mid) -> Option<Mid> {
        self.items.iter().find_map(|s| match s.state {
            State::Open(m) if s.src == src && s.src_mid == src_mid => Some(m),
            _ => None,
        })
    }

    /// The source track behind a live mid of this connection.
    pub(super) fn source_of(&self, mid: Mid) -> Option<(PeerId, Mid)> {
        self.items.iter().find_map(|s| match s.state {
            State::Open(m) if m == mid => Some((s.src, s.src_mid)),
            _ => None,
        })
    }

    /// The source tracks `(source peer, mid at the source)` of the live
    /// tracks of `kind` on this connection.
    pub(super) fn open_sources(&self, kind: MediaKind) -> impl Iterator<Item = (PeerId, Mid)> + '_ {
        self.items.iter().filter_map(move |s| match s.state {
            State::Open(_) if s.kind == kind => Some((s.src, s.src_mid)),
            _ => None,
        })
    }

    /// The live tracks of `src` on this connection.
    pub(super) fn tracks_of(&self, src: PeerId) -> impl Iterator<Item = (Mid, MediaKind)> + '_ {
        self.items.iter().filter_map(move |s| match s.state {
            State::Open(m) if s.src == src => Some((m, s.kind)),
            _ => None,
        })
    }

    #[cfg(test)]
    fn states(&self) -> Vec<State> {
        self.items.iter().map(|s| s.state).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mid(s: &str) -> Mid {
        Mid::from(s)
    }

    /// A fake `Rtc` handing out mids "10", "11", ... and recording the plan.
    struct Fake {
        next: u32,
        log: Vec<Change>,
    }

    impl Fake {
        fn new() -> Self {
            Self {
                next: 10,
                log: Vec::new(),
            }
        }
        fn apply(&mut self, c: Change) -> Option<Mid> {
            self.log.push(c);
            match c {
                Change::Add { .. } => {
                    self.next += 1;
                    Some(mid(&(self.next - 1).to_string()))
                }
                Change::Stop(_) => None,
            }
        }
    }

    fn player(n: u128) -> Uuid {
        Uuid::from_u128(n)
    }

    #[test]
    fn tracks_become_live_only_after_the_answer() {
        let mut s = Subs::default();
        s.add(1, player(1), mid("0"), MediaKind::Audio);
        s.add(1, player(1), mid("1"), MediaKind::Video);
        s.add(1, player(1), mid("1"), MediaKind::Video); // duplicate
        assert!(s.needs_offer());
        let mut f = Fake::new();
        assert!(s.plan(|c| f.apply(c)));
        assert_eq!(f.log.len(), 2);
        assert!(!s.needs_offer());
        assert_eq!(s.tracks_of(1).count(), 0, "not live while negotiating");
        assert_eq!(s.out_mid(1, mid("0")), None);

        let opened = s.answered();
        assert_eq!(opened.len(), 2);
        assert_eq!(s.out_mid(1, mid("0")), Some(mid("10")));
        assert_eq!(s.out_mid(1, mid("1")), Some(mid("11")));
        assert_eq!(s.source_of(mid("11")), Some((1, mid("1"))));
        let tracks: Vec<_> = s.tracks_of(1).collect();
        assert_eq!(
            tracks,
            vec![(mid("10"), MediaKind::Audio), (mid("11"), MediaKind::Video)]
        );
        assert_eq!(s.tracks_of(2).count(), 0);
    }

    #[test]
    fn changes_during_a_pending_offer_are_batched() {
        let mut s = Subs::default();
        s.add(1, player(1), mid("0"), MediaKind::Audio);
        let mut f = Fake::new();
        s.plan(|c| f.apply(c));
        // A second source joins while the first offer is unanswered.
        s.add(2, player(2), mid("0"), MediaKind::Audio);
        assert!(s.needs_offer());
        assert_eq!(s.states()[1], State::ToOpen);
        s.answered();
        assert_eq!(s.states()[1], State::ToOpen, "the answer does not touch it");
        let mut f2 = Fake::new();
        f2.next = 12;
        assert!(s.plan(|c| f2.apply(c)));
        assert_eq!(f2.log.len(), 1, "only the new track is offered");
        s.answered();
        assert_eq!(s.out_mid(2, mid("0")), Some(mid("12")));
    }

    #[test]
    fn a_leaving_source_is_stopped_and_forgotten() {
        let mut s = Subs::default();
        s.add(1, player(1), mid("0"), MediaKind::Audio);
        s.add(2, player(2), mid("0"), MediaKind::Audio);
        let mut f = Fake::new();
        s.plan(|c| f.apply(c));
        s.answered();

        s.remove_source(1);
        assert_eq!(s.out_mid(1, mid("0")), None, "stopped tracks are not live");
        assert_eq!(s.tracks_of(1).count(), 0);
        assert!(s.needs_offer());
        let mut f2 = Fake::new();
        assert!(s.plan(|c| f2.apply(c)));
        assert_eq!(f2.log, vec![Change::Stop(mid("10"))]);
        s.answered();
        assert_eq!(s.states(), vec![State::Open(mid("11"))]);
        assert!(!s.needs_offer());
    }

    #[test]
    fn a_source_leaving_mid_offer_is_stopped_after_the_answer() {
        let mut s = Subs::default();
        s.add(1, player(1), mid("0"), MediaKind::Video);
        let mut f = Fake::new();
        s.plan(|c| f.apply(c));
        s.remove_source(1);
        let opened = s.answered();
        assert!(
            opened.is_empty(),
            "no keyframe for a track that is going away"
        );
        assert_eq!(s.states(), vec![State::ToStop(mid("10"))]);
        assert!(s.needs_offer());
    }

    #[test]
    fn queued_tracks_of_a_leaving_source_vanish_and_rollback_requeues() {
        let mut s = Subs::default();
        s.add(1, player(1), mid("0"), MediaKind::Audio);
        s.remove_source(1);
        assert!(!s.needs_offer());
        s.add(2, player(2), mid("0"), MediaKind::Audio);
        let mut f = Fake::new();
        s.plan(|c| f.apply(c));
        s.rollback();
        assert_eq!(s.states(), vec![State::ToOpen]);
    }

    #[test]
    fn freed_mids_can_be_reused_by_the_next_offer() {
        let mut s = Subs::default();
        s.add(1, player(1), mid("0"), MediaKind::Audio);
        let mut f = Fake::new();
        s.plan(|c| f.apply(c));
        s.answered();
        s.remove_source(1);
        s.plan(|c| f.apply(c));
        s.answered();
        // The same mid number comes back for a new source.
        s.add(3, player(3), mid("0"), MediaKind::Audio);
        let mut reuse = Fake::new();
        s.plan(|c| reuse.apply(c));
        s.answered();
        assert_eq!(s.out_mid(3, mid("0")), Some(mid("10")));
        assert_eq!(s.out_mid(1, mid("0")), None);
    }
}
