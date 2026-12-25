//! What lies on the table: the board, the pot and the bets.

use std::f32::consts::PI;

use crate::poker::MAX_SEATS;

use super::{
    super::table::{INK, PAPER, amount, text},
    AWARD_MS, Beat, FLIP_MS, SQUEEZE_MS, SWEEP_MS,
    camera::Point,
    draw::{Drawn, Lay, Moment, Painter},
    lettering::{Drawing, chip_count, chips, ease, measure, mix, pop, smooth, span},
    set::Place,
};

/// A card takes this long from the dealer to its place.
const FLY_MS: u32 = 300;

impl Painter<'_, '_> {
    pub(super) fn cloth(&mut self, m: &Moment<'_>) -> Drawn {
        if matches!(m.shot.beat, Beat::Intro) {
            return Ok(());
        }
        self.pile(m)?;
        self.board(m)?;
        for i in 0..self.show.set.places.len() {
            self.bet(m, i)?;
        }
        Ok(())
    }

    /// The winning five once the hands are compared.
    pub(super) fn best(&self, m: &Moment<'_>) -> Vec<u8> {
        if !matches!(m.shot.beat, Beat::Award | Beat::Outro) {
            return Vec::new();
        }
        self.show
            .hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .filter_map(|winner| winner.best)
            .flatten()
            .collect()
    }

    fn board(&mut self, m: &Moment<'_>) -> Drawn {
        let shot = m.shot;
        let set = &self.show.set;
        let width = set.stage.board_card as f32;
        let known = match shot.beat {
            Beat::Street(_) => shot.before.board.len(),
            _ => shot.frame.board.len(),
        };
        let best = self.best(m);
        for (i, &card) in shot.frame.board.iter().enumerate() {
            let x = set.board_x(i);
            let mut lay = Lay {
                centre: [x, 0.0, 0.0],
                width,
                up: 0.0,
                turn: 0.0,
                flip: 0.0,
                alpha: 1.0,
            };
            if let Some(new) = i.checked_sub(known) {
                let start = shot.sweep_ms() + new as u32 * 110;
                let fly = ease(span(m.t, start, FLY_MS));
                if fly <= 0.0 {
                    continue;
                }
                let (px, py) = set.pot();
                let turn = shot.turn_ms(new);
                let over = smooth(span(m.t, turn, FLIP_MS));
                let hop = (over * PI).sin();
                lay.centre = [
                    mix(px, x, fly),
                    mix(py - 130.0, 0.0, fly),
                    (1.0 - fly) * 90.0 + hop * 34.0,
                ];
                lay.turn = (1.0 - fly) * 160.0;
                lay.flip = 180.0 * (1.0 - over);
                if shot.squeezed() {
                    // Peeled up and let go twice before it is turned over.
                    let wait = span(m.t, start + FLY_MS, SQUEEZE_MS - FLY_MS);
                    let peel = (wait * PI * 2.0).sin().abs() * (1.0 - over);
                    let lift = smooth(span(m.t, start + FLY_MS, 700))
                        * (1.0 - smooth(span(m.t, turn + FLIP_MS + 150, 300)));
                    lay.flip -= peel * mix(18.0, 46.0, wait);
                    lay.up = lift * 0.5;
                    lay.centre[2] += lift * 26.0;
                    lay.turn += (m.t as f32 / 38.0).sin() * peel * 1.4;
                    lay.width = width * (1.0 + 0.16 * lift);
                }
            }
            let win = best.contains(&card);
            if win {
                let rise = pop(span(m.t, 260 + i as u32 * 90, 320));
                let rise = if matches!(shot.beat, Beat::Award) {
                    rise
                } else {
                    1.0
                };
                lay.centre[2] = 16.0 * rise;
                lay.up = 0.22 * rise;
            } else if !best.is_empty() {
                lay.alpha = 0.34;
            }
            self.card(self.lens, Some(card), win, lay)?;
        }
        if shot.squeezed() {
            let age = m.t.saturating_sub(shot.reveal_ms());
            if m.t >= shot.reveal_ms() {
                self.shockwave([set.board_x(4), 0.0, 0.0], age, PAPER)?;
            }
        }
        Ok(())
    }

    /// A ring that runs outwards over the cloth.
    pub(super) fn shockwave(&mut self, from: Point, age: u32, color: &str) -> Drawn {
        let p = span(age, 0, 620);
        if p >= 1.0 {
            return Ok(());
        }
        let svg = format!(
            r#"<circle r="90" fill="none" stroke="{color}" stroke-width="7"/><circle r="74" fill="none" stroke="{color}" stroke-width="2" opacity=".5"/>"#
        );
        let grow = mix(0.2, 3.4, ease(p));
        let plane = self.lens.plane(from, [grow, 0.0, 0.0], [0.0, grow, 0.0]);
        self.canvas
            .lay(&svg, (200.0, 200.0), plane, 1.5, (1.0 - p) * 0.8)
    }

    /// The pot as a heap of chips.
    fn pile(&mut self, m: &Moment<'_>) -> Drawn {
        let shot = m.shot;
        // What this street's bets add lies in front of the players until the
        // next one.
        let pot = |frame: &super::Frame<'_>| {
            let bets: u64 = frame.seats.iter().flatten().map(|seat| seat.bet).sum();
            frame.pot.saturating_sub(bets)
        };
        let arrived = span(m.t, SWEEP_MS, 1) >= 1.0;
        let value = match shot.beat {
            Beat::Outro => return Ok(()),
            Beat::Award if m.t >= AWARD_MS => return Ok(()),
            Beat::Award if arrived => self.show.hand.summary.pot,
            Beat::Street(_) | Beat::AllIn if arrived => pot(&shot.frame),
            _ => pot(&shot.before),
        };
        if value == 0 {
            return Ok(());
        }
        let blind = self.show.hand.summary.big_blind;
        let count = chip_count(value, blind).min(14);
        let columns = [count * 2 / 3, count, count / 2];
        let columns: Vec<u32> = columns.into_iter().filter(|&count| count > 0).collect();
        let bump = match shot.beat {
            Beat::Street(_) if shot.sweep_ms() > 0 => {
                1.0 + 0.2 * (span(m.t, SWEEP_MS, 260) * PI).sin()
            }
            _ => 1.0,
        };
        let (x, y) = self.show.set.pot();
        let (_, place) = self.standing([x, y, 0.0]);
        let color = self.show.style.chip;
        self.draw(&chips(&columns, color), place.scale(bump))
    }

    /// Chips in front of a seat, on their way there or to the pot.
    fn bet(&mut self, m: &Moment<'_>, index: usize) -> Drawn {
        let shot = m.shot;
        let place = &self.show.set.places[index];
        let (Some(now), Some(before)) = (
            shot.frame.seats[place.seat.seat],
            shot.before.seats[place.seat.seat],
        ) else {
            return Ok(());
        };
        let (now, before) = (now.bet, before.bet);
        let spot = self.show.set.bet(place);
        let from = (place.x, place.y);
        let (value, [x, y, z], alpha) = match shot.beat {
            Beat::Action(_) if now != before => {
                let p = ease(span(m.t, 60, 420));
                let from = if before == 0 { from } else { spot };
                let hop = (p * PI).sin() * if before == 0 { 46.0 } else { 26.0 };
                (
                    now,
                    [mix(from.0, spot.0, p), mix(from.1, spot.1, p), hop],
                    1.0,
                )
            }
            Beat::Street(_) | Beat::AllIn | Beat::Award if before > 0 && now == 0 => {
                let p = span(m.t, 0, SWEEP_MS);
                let (q, pot) = (p * p, self.show.set.pot());
                let to = [mix(spot.0, pot.0, q), mix(spot.1, pot.1, q), 0.0];
                (before, to, 4.0 - 4.0 * p)
            }
            _ => (now, [spot.0, spot.1, 0.0], 1.0),
        };
        if value == 0 || alpha <= 0.0 {
            return Ok(());
        }
        let zoom = self.show.set.zoom;
        let (_, at) = self.standing([x, y, z]);
        let count = chip_count(value, self.show.hand.summary.big_blind).min(9);
        self.draw(
            &chips(&[count], self.show.style.chip),
            at.scale(zoom).alpha(alpha),
        )?;
        let (_, at) = self.standing([x, y + 22.0 * zoom, 0.0]);
        self.draw(&price(&amount(value)), at.scale(zoom).alpha(alpha))
    }

    /// The pot on its way to those who won it, chip by chip.
    pub(super) fn flying_chips(&mut self, m: &Moment<'_>) -> Drawn {
        if !matches!(m.shot.beat, Beat::Award) || m.t < AWARD_MS {
            return Ok(());
        }
        let show = self.show;
        let chip = chips(&[1], show.style.chip);
        let (px, py) = show.set.pot();
        for &(seat, _) in &self.winners() {
            let Some(&Place { x, y, .. }) = show.set.place(seat) else {
                continue;
            };
            for i in 0..18_u32 {
                let p = span(m.t, AWARD_MS + i * 42, 620);
                if p <= 0.0 || p >= 1.0 {
                    continue;
                }
                let q = smooth(p);
                let bow = (p * PI).sin();
                let side = (i as f32 * 0.618_034).fract() - 0.5;
                let (_, place) = self.standing([
                    mix(px, x, q) + bow * side * 90.0,
                    mix(py, y, q),
                    bow * (70.0 + 60.0 * (i % 3) as f32) + 10.0,
                ]);
                self.draw(&chip, place.scale(1.1).turn(side * p * 240.0))?;
            }
        }
        Ok(())
    }

    /// Seats and what they won, the most first.
    pub(super) fn winners(&self) -> Vec<(usize, u64)> {
        let mut winners: Vec<_> = (0..MAX_SEATS)
            .map(|seat| (seat, self.show.won(seat)))
            .filter(|&(_, won)| won > 0)
            .collect();
        winners.sort_by_key(|&(_, won)| std::cmp::Reverse(won));
        winners
    }
}

fn price(label: &str) -> Drawing {
    let width = measure(label, 17) + 20.0;
    let mut svg = format!(
        r##"<rect x="{}" y="-13" width="{width}" height="26" rx="13" fill="{INK}" opacity=".88"/>"##,
        -width / 2.0
    );
    text(&mut svg, 0, 6, 17, PAPER, "middle", label);
    Drawing {
        svg,
        size: (width + 2.0, 28.0),
    }
}
