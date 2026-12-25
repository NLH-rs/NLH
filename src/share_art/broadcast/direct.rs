//! The director: what the camera does in every shot.

use crate::poker::engine::LoggedKind;

use super::{
    AWARD_MS, Beat, CLOSE_UP_MS, Shot,
    camera::{Jolt, Key, Pace, Path, Pose},
    forced,
    set::{Place, Set},
};

const LEAN: f32 = 3.6;
const TRAVEL: f32 = 5.0;
const RUSH: f32 = 9.0;
/// Creeps in while the viewer reads or waits.
const CREEP: f32 = 0.9;

pub(super) fn path(shots: &[Shot<'_>], set: &Set<'_>, winners: &[usize]) -> Path {
    let director = Director { set, winners };
    let mut keys = Vec::new();
    let mut jolts = Vec::new();
    for shot in shots {
        let mut take = Take {
            start: shot.start_ms,
            keys: &mut keys,
            jolts: &mut jolts,
        };
        director.shoot(shot, &mut take);
    }
    let duration = shots.last().map_or(0, Shot::end_ms);
    Path::new(&keys, jolts, duration)
}

/// The keys of one shot, timed from its start.
struct Take<'t> {
    start: u32,
    keys: &'t mut Vec<Key>,
    jolts: &'t mut Vec<Jolt>,
}

impl Take<'_> {
    fn cut(&mut self, pose: Pose) {
        self.keys.push(Key {
            at_ms: self.start,
            pose,
            pace: Pace::Cut,
        });
    }

    fn glide(&mut self, at_ms: u32, pose: Pose, speed: f32) {
        self.keys.push(Key {
            at_ms: self.start + at_ms,
            pose,
            pace: Pace::Glide(speed),
        });
    }

    fn jolt(&mut self, at_ms: u32, force: f32) {
        self.jolts.push(Jolt {
            at_ms: self.start + at_ms,
            force,
        });
    }
}

struct Director<'d, 'a> {
    set: &'d Set<'a>,
    /// Seats that got a part of the pot.
    winners: &'d [usize],
}

impl<'a> Director<'_, 'a> {
    fn shoot(&self, shot: &Shot<'_>, take: &mut Take<'_>) {
        let wide = self.wide();
        match shot.beat {
            Beat::Intro => {
                take.cut(Pose {
                    zoom: wide.zoom * 1.5,
                    pitch: 58.0,
                    yaw: -26.0,
                    ..wide
                });
                let end = Pose { yaw: 14.0, ..wide };
                take.glide(0, end, CREEP);
            }
            Beat::Deal => {
                // Dives from the ceiling.
                take.cut(Pose {
                    zoom: wide.zoom * 0.72,
                    pitch: 4.0,
                    yaw: 16.0,
                    ..wide
                });
                take.glide(0, wide, 2.6);
            }
            Beat::Think(seat) => {
                let Some(place) = self.set.place(seat) else {
                    return;
                };
                if shot.duration_ms < CLOSE_UP_MS {
                    take.glide(0, self.lean(place), LEAN);
                } else {
                    let close = self.close(place);
                    take.glide(0, close, TRAVEL);
                    take.glide(CLOSE_UP_MS, close.closer(1.14), CREEP);
                }
            }
            Beat::Action(action) => {
                let Some(place) = self.set.place(action.seat) else {
                    return;
                };
                if shot.shove().is_some() {
                    let bet = self.follow(place);
                    take.glide(0, bet.closer(1.2), RUSH);
                    take.glide(700, bet, CREEP * 2.0);
                    take.jolt(90, 11.0);
                } else if matches!(
                    action.kind,
                    LoggedKind::Bet | LoggedKind::Raise | LoggedKind::Call
                ) {
                    take.glide(0, self.follow(place), TRAVEL);
                } else if !forced(action.kind) {
                    take.glide(0, self.lean(place), LEAN);
                }
            }
            Beat::Street(_) => self.street(shot, take),
            Beat::AllIn => {
                // Circles the table low while the cards are turned up.
                let low = Pose {
                    pitch: wide.pitch + 14.0,
                    zoom: wide.zoom * 1.06,
                    ..wide
                };
                take.glide(0, Pose { yaw: -14.0, ..low }, RUSH);
                take.glide(350, Pose { yaw: 20.0, ..low }, 1.4);
                take.jolt(120, 14.0);
            }
            Beat::Award => self.award(shot, take),
            Beat::Note(caption) => {
                let Some(place) = self.set.place(caption.seat) else {
                    return;
                };
                let speaker = self.speaker(place);
                take.glide(0, speaker, RUSH);
                take.glide(700, speaker.closer(1.08), CREEP);
            }
            Beat::Outro => {
                take.cut(Pose { yaw: -18.0, ..wide });
                let above = Pose {
                    zoom: wide.zoom * 0.8,
                    pitch: 16.0,
                    yaw: 10.0,
                    ..wide
                };
                take.glide(0, above, CREEP);
            }
        }
    }

    fn street(&self, shot: &Shot<'_>, take: &mut Take<'_>) {
        let board = self.board();
        if shot.squeezed() {
            let deal = shot.sweep_ms();
            let turn = shot.turn_ms(0);
            let river = Pose {
                at: (self.set.board_x(4) * 0.72, -4.0),
                pitch: 36.0,
                yaw: 9.0,
                roll: 2.0,
                ..board
            };
            take.glide(0, board, TRAVEL);
            take.glide(deal + 350, river.closer(1.45), 1.3);
            take.glide(turn + 250, board, TRAVEL);
            take.jolt(shot.reveal_ms(), 12.0);
        } else {
            take.glide(0, board, TRAVEL * 1.2);
            take.glide(shot.reveal_ms(), board.closer(1.05), CREEP);
        }
    }

    fn award(&self, shot: &Shot<'_>, take: &mut Take<'_>) {
        let one = match self.winners {
            &[seat] => self.set.place(seat),
            _ => None,
        };
        let hero = one.map_or_else(|| self.wide().closer(1.08), |place| self.hero(place));
        // Without a showdown there are no cards on the board to read first.
        let read = if shot.frame.board.is_empty() || !shown(self.set) {
            0
        } else {
            take.glide(0, self.board().closer(1.08), TRAVEL);
            AWARD_MS - 100
        };
        take.glide(read, hero, 3.4);
        take.glide(AWARD_MS + 1500, hero.closer(0.82), CREEP);
    }

    fn wide(&self) -> Pose {
        let portrait = self.set.portrait();
        Pose {
            at: (0.0, 0.0),
            frame: (0.0, if portrait { -22.0 } else { -12.0 }),
            zoom: if portrait { 0.94 } else { 0.97 },
            pitch: if portrait { 30.0 } else { 38.0 },
            yaw: 0.0,
            roll: 0.0,
        }
    }

    /// The angle that shows a seat from the middle of the table.
    fn turn(&self, place: &Place<'a>, degrees: f32) -> f32 {
        -place.x / self.set.stage.cloth().0 * degrees
    }

    /// The whole table, with a nod to one seat.
    fn lean(&self, place: &Place<'a>) -> Pose {
        let wide = self.wide();
        Pose {
            at: (place.x * 0.2, place.y * 0.2),
            zoom: wide.zoom * 1.16,
            yaw: self.turn(place, 6.0),
            ..wide
        }
    }

    /// The zoom at which a player is this much larger than in the drawing.
    fn size(&self, landscape: f32, portrait: f32) -> f32 {
        let size = if self.set.portrait() {
            portrait
        } else {
            landscape
        };
        size / self.set.zoom
    }

    fn close(&self, place: &Place<'a>) -> Pose {
        let turn = self.turn(place, 13.0);
        Pose {
            at: (place.x, place.y),
            frame: (0.0, if self.set.portrait() { -60.0 } else { -34.0 }),
            zoom: self.size(2.35, 2.5),
            pitch: 45.0,
            yaw: turn,
            roll: turn * 0.12,
        }
    }

    /// The player and the chips on their way in.
    fn follow(&self, place: &Place<'a>) -> Pose {
        let bet = self.set.bet(place);
        Pose {
            at: ((place.x + bet.0) / 2.0, (place.y + bet.1) / 2.0),
            zoom: self.size(1.8, 1.9),
            pitch: 40.0,
            ..self.close(place)
        }
    }

    /// The player to one side, with room for the words.
    fn speaker(&self, place: &Place<'a>) -> Pose {
        Pose {
            frame: if self.set.portrait() {
                (0.0, 210.0)
            } else {
                (-170.0, 118.0)
            },
            ..self.close(place)
        }
    }

    fn hero(&self, place: &Place<'a>) -> Pose {
        Pose {
            zoom: self.size(2.2, 2.4),
            pitch: 48.0,
            ..self.close(place)
        }
    }

    fn board(&self) -> Pose {
        let portrait = self.set.portrait();
        Pose {
            at: (0.0, 0.0),
            frame: (0.0, if portrait { -110.0 } else { -46.0 }),
            zoom: if portrait { 1.72 } else { 1.95 },
            pitch: 24.0,
            yaw: 0.0,
            roll: 0.0,
        }
    }
}

fn shown(set: &Set<'_>) -> bool {
    set.places.iter().any(|place| place.seat.shown)
}
