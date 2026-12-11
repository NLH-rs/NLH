//! The SFU's lookup tables, so that the cost of a packet or an event depends on
//! the size of the room involved and not on the number of peers.
//!
//! * `source address -> peer`: the peer that accepted packets from an address
//!   takes the next ones from it directly. Only an address nobody was seen to
//!   use (the first STUN check of a connection, a new ICE pair) falls back to
//!   asking every peer.
//! * `room -> peers`: media and roster changes touch the members of one room.
//! * `peer id -> peer`.
//!
//! All three hold indices into the SFU's `peers` vector, which only changes by
//! appending ([`Directory::admit`]) and by sweeping dead peers, after which
//! the SFU calls [`Directory::rebuild`]. The per-peer address lists are
//! bounded, so a peer cannot grow the table by probing from many ports.

use std::{collections::HashMap, net::SocketAddr};

use str0m::net::Protocol;

use super::subs::PeerId;
use crate::games::VoiceRoom;

/// Addresses remembered per peer (a connection normally uses one; a few more
/// cover candidate pairs and a path change). The oldest is forgotten first.
pub(super) const MAX_ADDRS_PER_PEER: usize = 8;

/// Where a packet came from: UDP and TCP port spaces are separate.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub(super) struct Origin {
    tcp: bool,
    addr: SocketAddr,
}

impl Origin {
    pub(super) fn new(proto: Protocol, addr: SocketAddr) -> Self {
        Self {
            tcp: proto == Protocol::Tcp,
            addr,
        }
    }
}

/// What the SFU needs to know about a peer to index it.
pub(super) struct Entry<'a> {
    pub id: PeerId,
    pub room: VoiceRoom,
    pub sources: &'a [Origin],
}

#[derive(Debug, Default)]
pub(super) struct Directory {
    ids: HashMap<PeerId, usize>,
    sources: HashMap<Origin, usize>,
    rooms: HashMap<VoiceRoom, Vec<usize>>,
}

impl Directory {
    /// Indexes the peer just appended at `index`.
    pub(super) fn admit(&mut self, index: usize, id: PeerId, room: VoiceRoom) {
        self.ids.insert(id, index);
        self.rooms.entry(room).or_default().push(index);
    }

    /// Rebuilds everything from the current peers (after a sweep shifted indices).
    pub(super) fn rebuild<'a>(&mut self, peers: impl Iterator<Item = Entry<'a>>) {
        self.ids.clear();
        self.sources.clear();
        self.rooms.clear();
        for (index, peer) in peers.enumerate() {
            self.admit(index, peer.id, peer.room);
            for source in peer.sources {
                self.sources.insert(*source, index);
            }
        }
    }

    /// The index of peer `id`.
    pub(super) fn index_of(&self, id: PeerId) -> Option<usize> {
        self.ids.get(&id).copied()
    }

    /// The indices of the peers in `room`.
    pub(super) fn members(&self, room: VoiceRoom) -> &[usize] {
        self.rooms.get(&room).map_or(&[], Vec::as_slice)
    }

    /// Finds the peer that takes a packet from `source`: the peer last seen
    /// using the address if it accepts the packet, otherwise the first of
    /// `len` peers that does. The flag says whether the scan was needed (then
    /// the caller should [`learn`](Self::learn) the address).
    pub(super) fn find(
        &self,
        source: Origin,
        len: usize,
        mut accepts: impl FnMut(usize) -> bool,
    ) -> Option<(usize, bool)> {
        if let Some(&index) = self.sources.get(&source)
            && accepts(index)
        {
            return Some((index, false));
        }
        (0..len).find(|&index| accepts(index)).map(|i| (i, true))
    }

    /// Remembers that peer `index` takes packets from `source`. `known` is the
    /// peer's own address list, oldest first, kept to at most
    /// [`MAX_ADDRS_PER_PEER`] entries.
    pub(super) fn learn(&mut self, index: usize, source: Origin, known: &mut Vec<Origin>) {
        self.sources.insert(source, index);
        known.retain(|s| *s != source);
        known.push(source);
        if known.len() > MAX_ADDRS_PER_PEER {
            let old = known.remove(0);
            if self.sources.get(&old) == Some(&index) {
                self.sources.remove(&old);
            }
        }
    }

    /// Number of remembered addresses (tests and diagnostics).
    #[cfg(test)]
    pub(super) fn addresses(&self) -> usize {
        self.sources.len()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use uuid::Uuid;

    use super::*;

    fn room(n: u128) -> VoiceRoom {
        VoiceRoom::Cash(Uuid::from_u128(n))
    }

    fn addr(port: u16) -> Origin {
        Origin::new(Protocol::Udp, SocketAddr::from(([127, 0, 0, 1], port)))
    }

    /// `peers` peers, nine per room, each with one remembered address.
    fn populated(peers: usize) -> (Directory, Vec<Vec<Origin>>) {
        let mut dir = Directory::default();
        let mut known = Vec::new();
        for i in 0..peers {
            dir.admit(i, i as u64 + 1, room((i / 9) as u128));
            let mut mine = Vec::new();
            dir.learn(i, addr(10_000 + i as u16), &mut mine);
            known.push(mine);
        }
        (dir, known)
    }

    #[test]
    fn a_known_source_costs_one_check_however_many_peers_there_are() {
        for peers in [10usize, 1_000, 5_000] {
            let (dir, _) = populated(peers);
            let asked = Cell::new(0usize);
            let target = peers - 1;
            let found = dir.find(addr(10_000 + target as u16), peers, |i| {
                asked.set(asked.get() + 1);
                i == target
            });
            assert_eq!(found, Some((target, false)));
            assert_eq!(asked.get(), 1, "{peers} peers");
        }
    }

    #[test]
    fn an_unknown_source_scans_and_is_then_learned() {
        let (mut dir, mut known) = populated(50);
        let source = addr(40_000);
        let asked = Cell::new(0usize);
        let found = dir.find(source, 50, |i| {
            asked.set(asked.get() + 1);
            i == 30
        });
        assert_eq!(found, Some((30, true)));
        assert_eq!(asked.get(), 31, "the scan stops at the first taker");
        dir.learn(30, source, &mut known[30]);
        asked.set(0);
        assert_eq!(
            dir.find(source, 50, |i| {
                asked.set(asked.get() + 1);
                i == 30
            }),
            Some((30, false))
        );
        assert_eq!(asked.get(), 1);
    }

    #[test]
    fn an_address_whose_peer_declines_falls_back_to_the_scan() {
        let (dir, _) = populated(20);
        // The address is mapped to peer 3, which no longer takes it.
        let found = dir.find(addr(10_003), 20, |i| i == 7);
        assert_eq!(found, Some((7, true)));
        assert_eq!(dir.find(addr(10_003), 20, |_| false), None);
    }

    #[test]
    fn rooms_list_only_their_members_and_survive_a_rebuild() {
        let (mut dir, known) = populated(30);
        assert_eq!(dir.members(room(0)), &(0..9).collect::<Vec<_>>());
        assert_eq!(dir.members(room(3)), &[27, 28, 29]);
        assert!(dir.members(room(99)).is_empty());
        // Peers 0..9 (room 0) are swept: the others shift down by nine.
        let rooms: Vec<VoiceRoom> = (9..30).map(|i| room((i / 9) as u128)).collect();
        dir.rebuild(
            rooms
                .iter()
                .zip(&known[9..])
                .enumerate()
                .map(|(i, (room, sources))| Entry {
                    id: i as u64 + 10,
                    room: *room,
                    sources,
                }),
        );
        assert!(dir.members(room(0)).is_empty());
        assert_eq!(dir.members(room(1)), &(0..9).collect::<Vec<_>>());
        assert_eq!(dir.index_of(10), Some(0));
        assert_eq!(dir.index_of(1), None);
        assert_eq!(dir.addresses(), 21);
        let found = dir.find(addr(10_000 + 12), 21, |i| i == 3);
        assert_eq!(found, Some((3, false)));
    }

    #[test]
    fn a_peer_cannot_grow_the_table_by_probing_from_many_ports() {
        let mut dir = Directory::default();
        dir.admit(0, 1, room(0));
        let mut known = Vec::new();
        for port in 0..1_000u16 {
            dir.learn(0, addr(20_000 + port), &mut known);
        }
        assert_eq!(known.len(), MAX_ADDRS_PER_PEER);
        assert_eq!(dir.addresses(), MAX_ADDRS_PER_PEER);
        // The newest addresses are the ones kept.
        assert_eq!(known.last(), Some(&addr(20_999)));
        assert_eq!(dir.find(addr(20_999), 1, |_| true), Some((0, false)));
        assert_eq!(dir.find(addr(20_000), 1, |_| false), None);
    }

    #[test]
    fn udp_and_tcp_ports_are_different_sources() {
        let a = SocketAddr::from(([127, 0, 0, 1], 5000));
        assert_ne!(Origin::new(Protocol::Udp, a), Origin::new(Protocol::Tcp, a));
    }

    /// Cost of finding the receiving peer for a known address as the number of
    /// peers grows. Run with
    /// `cargo test --release --lib directory_benchmark -- --ignored --nocapture`.
    #[test]
    #[ignore = "benchmark; run explicitly"]
    fn directory_benchmark() {
        for peers in [10usize, 100, 1_000, 10_000] {
            let (dir, _) = populated(peers);
            let rounds = 200_000u32;
            let started = std::time::Instant::now();
            for n in 0..rounds {
                let target = (n as usize * 7919) % peers;
                let found = dir.find(addr(10_000 + target as u16), peers, |i| i == target);
                assert_eq!(found, Some((target, false)));
            }
            let hit = started.elapsed() / rounds;
            // What every packet cost before: asking peers in order.
            let started = std::time::Instant::now();
            for n in 0..rounds {
                let target = (n as usize * 7919) % peers;
                let found = (0..peers).find(|&i| std::hint::black_box(i) == target);
                assert_eq!(found, Some(target));
            }
            let scan = started.elapsed() / rounds;
            println!("{peers:>6} peers: lookup {hit:?}, scan with a free check {scan:?}");
        }
    }
}
