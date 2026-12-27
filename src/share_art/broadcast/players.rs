//! The players around the table: faces, cards, stacks and their chances.

use std::f32::consts::{PI, TAU};

use crate::{
    config::Avatars,
    history::DetailSeat,
    poker::{MAX_SEATS, engine::LoggedKind},
};

use super::{
    super::{
        art::{escape, short},
        avatar,
        table::{INK, PAPER, WIN, amount, name, text},
    },
    AWARD_MS, Beat, CLOSE_UP_MS, Shot,
    camera::{add, times},
    canvas::{At, at},
    draw::{Drawn, Lay, Moment, Painter},
    lettering::{count, ease, fitted, mix, percent, pop, smooth, span},
};

pub(super) const RED: &str = "#d6142e";
const HOLE_CARD: f32 = 50.0;
const PLATE: (f32, f32) = (176.0, 52.0);
/// Offsets from a seat's centre.
const PLATE_Y: f32 = 34.0;
const FACE: (f32, f32) = (-50.0, -22.0);
const FACE_R: f32 = 34.0;
const HOLE_X: [f32; 2] = [14.0, 55.0];
const HOLE_Y: f32 = -27.0;
/// Players only notice a swing of the odds this large.
const SWING: f32 = 0.08;

/// A point `(dx, dy)` from the centre of a seat, turned and sized with it.
#[derive(Clone, Copy)]
struct Near {
    x: f32,
    y: f32,
    zoom: f32,
    roll: f32,
}

impl Near {
    fn at(self, dx: f32, dy: f32) -> At {
        let (sin, cos) = self.roll.to_radians().sin_cos();
        at(
            self.x + (dx * cos - dy * sin) * self.zoom,
            self.y + (dx * sin + dy * cos) * self.zoom,
        )
        .scale(self.zoom)
        .turn(self.roll)
    }
}

/// A seat at one moment.
struct Seen {
    index: usize,
    near: Near,
    /// How much of the attention it has, up to 1.
    focus: f32,
    dim: f32,
    winner: bool,
    /// How far this shot's change of the stack has come.
    moved: f32,
}

impl Painter<'_, '_> {
    /// Draws the seats, the farthest first.
    pub(super) fn seats(&mut self, m: &Moment<'_>) -> Drawn {
        let places = &self.show.set.places;
        let mut order: Vec<_> = (0..places.len())
            .map(|i| {
                let place = &places[i];
                (i, self.lens.project([place.x, place.y, 0.0]).y)
            })
            .collect();
        order.sort_by(|a, b| a.1.total_cmp(&b.1));
        for (index, _) in order {
            self.seat(m, index)?;
        }
        Ok(())
    }

    fn focus(&self, shot: &Shot<'_>, seat: usize) -> f32 {
        let has = match shot.beat {
            Beat::Think(actor) => actor == seat,
            Beat::Action(action) => action.seat == seat,
            Beat::Note(caption) => caption.seat == seat,
            Beat::Award | Beat::Outro => self.show.won(seat) > 0,
            _ => false,
        };
        f32::from(u8::from(has))
    }

    fn seat(&mut self, m: &Moment<'_>, index: usize) -> Drawn {
        let show = self.show;
        let place = &show.set.places[index];
        let seat = place.seat;
        let shot = m.shot;
        let (Some(now), Some(before)) = (shot.frame.seats[seat.seat], shot.before.seats[seat.seat])
        else {
            return Ok(());
        };
        let focus = m.blend(|shot| self.focus(shot, seat.seat), 280);
        let spot = self.lens.project([place.x, place.y, 0.0]);
        let done = matches!(shot.beat, Beat::Award | Beat::Outro);
        let won = show.won(seat.seat);
        let winner = done && won > 0;
        let moved = match shot.beat {
            Beat::Action(_) => ease(span(m.t, 0, 420)),
            Beat::Award if winner => ease(span(m.t, AWARD_MS + 700, 900)),
            Beat::Award => 0.0,
            _ => 1.0,
        };
        let loser = done && won == 0;
        let dim = match (now.folded, now.folded && !before.folded) {
            (true, true) => mix(1.0, 0.42, moved),
            (true, false) => 0.42,
            _ if loser => 0.6,
            _ => 1.0,
        };
        let seen = Seen {
            index,
            near: Near {
                x: spot.x,
                y: spot.y,
                zoom: show.set.zoom * spot.scale * (1.0 + 0.08 * focus),
                roll: self.lens.roll,
            },
            focus,
            dim,
            winner,
            moved,
        };
        let near = seen.near;
        if winner {
            self.sunburst(m, near)?;
        }
        self.hole_cards(m, &seen)?;
        self.face(m, &seen, seat)?;
        self.plate(&seen, seat, count(before.stack, now.stack, moved))?;
        if show.hand.button == seat.seat {
            let mut svg =
                format!(r##"<circle r="11" fill="{PAPER}" stroke="{INK}" stroke-width="2"/>"##);
            text(&mut svg, 0, 5, 14, INK, "middle", "D");
            self.canvas
                .stamp(&svg, (26.0, 26.0), near.at(-82.0, -48.0))?;
        }
        self.chance(m, seat.seat, near)?;

        let badge = if winner {
            let p = match shot.beat {
                Beat::Award => span(m.t, AWARD_MS + 700, 320),
                _ => 1.0,
            };
            Some((format!("+{}", amount(won)), WIN, p))
        } else {
            now.last.map(|kind| {
                let fresh = matches!(shot.beat, Beat::Action(action) if action.seat == seat.seat);
                let p = if fresh { span(m.t, 40, 280) } else { 1.0 };
                let kind = called(kind, now.all_in);
                (show.lang.action(kind).to_owned(), action_fill(kind), p)
            })
        };
        if let Some((label, fill, p)) = badge
            && !matches!(shot.beat, Beat::Intro)
            && p > 0.0
        {
            // Over the chin, and never over the name below it.
            let (size, y) = if winner { (20, -2.0) } else { (15, 1.0) };
            let place = near.at(FACE.0, y).scale(pop(p)).alpha(dim.max(0.75));
            self.pill(&label, size, fill, 92.0, place)?;
        }
        if winner && matches!(shot.beat, Beat::Award) {
            let blinds = won / show.hand.summary.big_blind.max(1);
            self.confetti(near, m.t, blinds.clamp(24, 130) as u32)?;
        }
        Ok(())
    }

    fn hole_cards(&mut self, m: &Moment<'_>, seen: &Seen) -> Drawn {
        let show = self.show;
        let place = &show.set.places[seen.index];
        let seat = place.seat;
        let shot = m.shot;
        if matches!(shot.beat, Beat::Intro) {
            return Ok(());
        }
        let state = |frame: &super::Frame<'_>| frame.seats[seat.seat].is_some_and(|s| s.folded);
        let folded = state(&shot.frame);
        let folding = folded && !state(&shot.before);
        let best = self.best(m);
        let seats = show.set.places.len() as u32;
        let zoom = show.set.zoom * (1.0 + 0.08 * seen.focus);
        let ground = [place.x, place.y, 0.0];
        for (i, dx) in HOLE_X.into_iter().enumerate() {
            let value = seat.cards.map(|cards| cards[i]);
            let lean = i as f32 * 2.0 - 1.0;
            let hand = add(
                ground,
                add(
                    times(self.lens.right(), dx * zoom),
                    times(self.lens.down(), HOLE_Y * zoom),
                ),
            );
            // Held cards breathe a little, each hand in its own rhythm.
            let breath = (m.now as f32 / 1900.0 * TAU + place.x).sin();
            let mut lay = Lay {
                centre: hand,
                width: HOLE_CARD * zoom,
                up: 1.0,
                turn: lean * (4.0 + breath * 0.8),
                flip: if value.is_some() { breath * 5.0 } else { 180.0 },
                alpha: if folded { seen.dim } else { 1.0 },
            };
            let win = value.is_some_and(|card| best.contains(&card)) && show.won(seat.seat) > 0;
            match shot.beat {
                Beat::Deal => {
                    let start = 250 + (i as u32 * seats + seen.index as u32) * (900 / (2 * seats));
                    let fly = ease(span(m.t, start, 420));
                    if fly <= 0.0 {
                        continue;
                    }
                    let (px, py) = show.set.pot();
                    let rise = smooth(span(m.t, start + 260, 300));
                    let turn = smooth(span(m.t, 1300 + seen.index as u32 * 45, 380));
                    let from = [px, py, 70.0];
                    lay.centre = std::array::from_fn(|axis| mix(from[axis], hand[axis], fly));
                    lay.centre[2] += (fly * PI).sin() * 60.0;
                    lay.up = rise;
                    lay.turn = mix(lean * 420.0, lay.turn, fly);
                    if value.is_some() {
                        lay.flip = mix(180.0, lay.flip, turn);
                    }
                }
                // Cards nobody saw go to the muck; known ones stay to be read.
                _ if value.is_none() && folding => {
                    let away = ease(span(m.t, 0, 420));
                    let muck = [place.x * 0.4, place.y * 0.4, 0.0];
                    lay.centre = std::array::from_fn(|axis| mix(hand[axis], muck[axis], away));
                    lay.up = 1.0 - away;
                    lay.turn += away * 200.0 * lean;
                    lay.alpha = 1.0 - away * away;
                }
                _ if value.is_none() && folded => continue,
                _ if folding => {
                    // Thrown down, but left readable.
                    let drop = (span(m.t, 0, 420) * PI).sin();
                    lay.turn += drop * 14.0 * lean;
                    lay.centre = add(lay.centre, times(self.lens.down(), drop * 16.0 * zoom));
                }
                _ if win => {
                    let rise = match shot.beat {
                        Beat::Award => pop(span(m.t, 200 + i as u32 * 90, 340)),
                        _ => 1.0,
                    };
                    lay.centre = add(lay.centre, times(self.lens.down(), -9.0 * rise * zoom));
                }
                _ if !best.is_empty() && !folded => lay.alpha = 0.55,
                _ => {}
            }
            self.card(self.lens, value, win, lay)?;
        }
        Ok(())
    }

    /// The portrait: it breathes, waits, talks and celebrates.
    fn face(&mut self, m: &Moment<'_>, seen: &Seen, seat: &DetailSeat) -> Drawn {
        let show = self.show;
        let (near, focus) = (seen.near, seen.focus);
        let accent = escape(show.style.accent);
        let breath = (m.now as f32 / 2300.0 * TAU + seat.seat as f32).sin();
        let (mut hop, mut turn, mut grow) = (breath * 0.8, 0.0, 1.0 + 0.1 * focus);
        match m.shot.beat {
            Beat::Note(caption) if caption.seat == seat.seat => {
                let voice = self.voice(m, caption.text);
                self.sound_waves(m, near, voice, &accent)?;
                let syllable = (m.t as f32 / 105.0).sin().abs();
                grow += 0.06 * syllable * voice;
                hop -= 2.5 * syllable * voice;
                turn = 4.0 * (m.t as f32 / 260.0).sin() * voice;
            }
            Beat::Award if seen.winner && m.t > AWARD_MS + 600 => {
                let age = (m.t - AWARD_MS - 600) as f32 / 1000.0;
                hop -= 15.0 * (age * 7.0).sin().abs() * (-0.8 * age).exp();
                turn = 7.0 * (age * 7.0).sin() * (-0.8 * age).exp();
            }
            _ if m.shot.shove() == Some(seat.seat) => {
                turn = 5.0 * (m.t as f32 / 34.0).sin() * (1.0 - span(m.t, 0, 500));
            }
            _ => {}
        }
        let place = near.at(FACE.0, FACE.1 + hop).turn(turn).scale(grow);
        if focus > 0.0 {
            let color = if seen.winner { WIN } else { accent.as_str() };
            let light = format!(
                r##"<radialGradient id="halo"><stop offset=".5" stop-color="{color}" stop-opacity=".75"/><stop offset="1" stop-color="{color}" stop-opacity="0"/></radialGradient><circle r="58" fill="url(#halo)"/>"##
            );
            let beat = 0.72 + 0.28 * (m.now as f32 / 700.0 * TAU).sin();
            self.canvas
                .glow(&light, (118.0, 118.0), place.alpha(focus * beat))?;
        }
        let ring = match (seen.winner, focus > 0.5) {
            (true, _) => WIN,
            (_, true) => &accent,
            _ => "#8b7d76",
        };
        // The outline of a portrait, grown from its 60 units to the size of a face.
        let shape = show.style.avatar_shape;
        let uploaded = show.players[seat.seat].avatar;
        let outline = shape.outline(seat.agent_only && uploaded.is_none());
        // The corners of a square stay inside the clock around the face.
        let radius = if shape == Avatars::Circle {
            FACE_R
        } else {
            FACE_R - 5.0
        };
        let grow = radius / 30.0;
        let face = format!(r#"<path d="{outline}" transform="scale({grow}) translate(-32 -32)""#);
        let mut svg = format!(
            r##"<g transform="translate(0 3)">{face} fill="{INK}" opacity=".5"/></g>{face} fill="{PAPER}"/>"##
        );
        if let Some(uri) = uploaded {
            let uri = escape(uri);
            svg.push_str(&format!(
                r##"<clipPath id="face"><path d="{outline}" transform="scale({grow}) translate(-32 -32)"/></clipPath><image x="-32" y="-32" width="64" height="64" preserveAspectRatio="xMidYMid meet" xlink:href="{uri}" clip-path="url(#face)"/>"##
            ));
        } else {
            svg.push_str(&format!(
                r#"<g transform="scale({grow}) translate(-32 -32)">"#
            ));
            avatar::draw(
                &mut svg,
                &seat.player.to_string(),
                seat.agent_only,
                show.style.avatars,
                show.style.avatar_shape,
            );
            svg.push_str("</g>");
        }
        svg.push_str(&format!(
            r#"{face} fill="none" stroke="{ring}" stroke-width="{}"/>"#,
            4.0 / grow
        ));
        self.canvas
            .stamp(&svg, (78.0, 80.0), place.alpha(seen.dim))?;
        if matches!(m.shot.beat, Beat::Think(actor) if actor == seat.seat)
            && m.shot.duration_ms >= CLOSE_UP_MS
        {
            self.clock(m, place)?;
        }
        Ok(())
    }

    /// The time to decide runs out around the portrait.
    fn clock(&mut self, m: &Moment<'_>, place: At) -> Drawn {
        // Whole steps, so that the drawings can be used again.
        let steps = (m.left() * 48 / m.shot.duration_ms.max(1)).clamp(1, 47);
        // The gap opens clockwise from twelve o'clock, as on the seats of the clients.
        let (sin, cos) = ((48 - steps) as f32 / 48.0 * TAU).sin_cos();
        let r = FACE_R + 7.0;
        let color = if steps < 16 { RED } else { PAPER };
        let svg = format!(
            r#"<path d="M{:.2} {:.2}A{r} {r} 0 {} 1 0 -{r}" fill="none" stroke="{color}" stroke-width="5" stroke-linecap="round"/>"#,
            sin * r,
            -cos * r,
            u8::from(steps > 24),
        );
        let show = smooth(span(m.t, 250, 250));
        self.canvas.stamp(&svg, (96.0, 96.0), place.alpha(show))
    }

    /// Rings that leave the head of whoever speaks.
    fn sound_waves(&mut self, m: &Moment<'_>, near: Near, voice: f32, color: &str) -> Drawn {
        let svg =
            format!(r#"<circle r="{FACE_R}" fill="none" stroke="{color}" stroke-width="3.5"/>"#);
        for i in 0..3 {
            let p = ((m.t + i * 300) % 900) as f32 / 900.0;
            let place = near
                .at(FACE.0, FACE.1)
                .scale(1.1 + 0.85 * p)
                .alpha((1.0 - p) * 0.8 * voice);
            self.canvas.stamp(&svg, (78.0, 78.0), place)?;
        }
        Ok(())
    }

    fn plate(&mut self, seen: &Seen, seat: &DetailSeat, stack: u64) -> Drawn {
        let show = self.show;
        let (outline, border) = match (seen.winner, seen.focus > 0.5) {
            (true, _) => (WIN.to_owned(), 3),
            (_, true) => (escape(show.style.accent), 3),
            _ => ("#736763".to_owned(), 1),
        };
        let (w, h) = PLATE;
        let mut svg = format!(
            r##"<rect x="{0}" y="{1}" width="{w}" height="{h}" rx="12" fill="{INK}" opacity=".5" transform="translate(0 4)"/><rect x="{0}" y="{1}" width="{w}" height="{h}" rx="12" fill="url(#plate)" stroke="{outline}" stroke-width="{border}"/>"##,
            -w / 2.0,
            -h / 2.0
        );
        let label = short(name(seat, show.players), 18);
        let odds = show.odds[0][seat.seat].is_some();
        let size = fitted(&label, 15, if odds { 98.0 } else { 156.0 });
        text(&mut svg, -78, -5, size, PAPER, "start", &label);
        let place = seen.near.at(0.0, PLATE_Y).alpha(seen.dim);
        self.canvas.stamp(&svg, (w + 8.0, h + 12.0), place)?;
        let mut svg = String::new();
        let label = amount(stack);
        let pulse = if seen.moved > 0.0 && seen.moved < 1.0 {
            1.0 + 0.14 * (seen.moved * PI).sin()
        } else {
            1.0
        };
        text(&mut svg, -49, 7, 20, PAPER, "start", &label);
        let place = seen.near.at(-29.0, PLATE_Y + 12.0);
        self.canvas
            .stamp(&svg, (102.0, 26.0), place.scale(pulse).alpha(seen.dim))
    }

    /// The chance to win now, on its way from what it was.
    pub(super) fn share(&self, m: &Moment<'_>, seat: usize) -> Option<f32> {
        if matches!(m.shot.beat, Beat::Outro | Beat::Award) {
            return None;
        }
        let p = ease(span(m.t, m.shot.reveal_ms(), 600));
        let odds = |frame: &super::Frame<'_>| self.show.odds[frame.index][seat];
        match (odds(&m.shot.before), odds(&m.shot.frame)) {
            (Some(from), Some(to)) => Some(mix(from, to, p)),
            (None, Some(to)) => Some(to),
            _ => None,
        }
    }

    pub(super) fn favourite(&self, m: &Moment<'_>) -> f32 {
        (0..MAX_SEATS)
            .filter_map(|seat| self.share(m, seat))
            .fold(0.0, f32::max)
    }

    /// The change a new card made, for as long as it is news.
    pub(super) fn swing(&self, m: &Moment<'_>, seat: usize) -> Option<(f32, f32)> {
        if !matches!(m.shot.beat, Beat::Street(_)) {
            return None;
        }
        let p = span(m.t, m.shot.reveal_ms(), 420);
        let odds = |frame: &super::Frame<'_>| self.show.odds[frame.index][seat];
        let change = odds(&m.shot.frame)? - odds(&m.shot.before)?;
        (p > 0.0 && change.abs() >= SWING).then_some((change, p))
    }

    /// The chance to win: a figure on the plate and a bar along its foot.
    fn chance(&mut self, m: &Moment<'_>, seat: usize, near: Near) -> Drawn {
        let Some(share) = self
            .share(m, seat)
            .filter(|_| !matches!(m.shot.beat, Beat::Intro))
        else {
            return Ok(());
        };
        let shown = match m.shot.beat {
            Beat::Deal => ease(span(m.t, m.shot.reveal_ms(), 420)),
            _ => 1.0,
        };
        let leads = share >= self.favourite(m);
        let fill = if leads { WIN } else { "#3b383d" };
        let ink = if leads { INK } else { PAPER };
        let mut svg =
            format!(r#"<rect x="-29" y="-20" width="58" height="40" rx="8" fill="{fill}"/>"#);
        let label = percent(share);
        text(
            &mut svg,
            0,
            7,
            fitted(&label, 21, 52.0),
            ink,
            "middle",
            &label,
        );
        let place = near
            .at(53.0, PLATE_Y)
            .scale(0.6 + 0.4 * pop(shown))
            .alpha(shown);
        self.canvas.stamp(&svg, (60.0, 42.0), place)?;
        let width = PLATE.0 - 24.0;
        let bar = |fill: &str| {
            format!(
                r#"<rect x="{}" y="-2" width="{width}" height="4" rx="2" fill="{fill}"/>"#,
                -width / 2.0
            )
        };
        let foot = PLATE_Y + PLATE.1 / 2.0 + 7.0;
        let size = (width + 2.0, 6.0);
        self.canvas
            .stamp(&bar(INK), size, near.at(0.0, foot).alpha(0.7 * shown))?;
        let left = -width / 2.0 * (1.0 - share);
        let color = if leads { WIN } else { PAPER };
        self.canvas.stamp(
            &bar(color),
            size,
            near.at(left, foot).narrow(share).alpha(shown),
        )
    }

    /// Rays that turn behind the winner.
    fn sunburst(&mut self, m: &Moment<'_>, near: Near) -> Drawn {
        let p = match m.shot.beat {
            Beat::Award => ease(span(m.t, AWARD_MS + 500, 700)),
            _ => 1.0,
        };
        let color = escape(self.show.style.accent);
        self.rays(
            near.at(0.0, 0.0).scale(0.36 * p).alpha(0.75 * p),
            m.now,
            &color,
        )
    }

    pub(super) fn rays(&mut self, place: At, now: u32, color: &str) -> Drawn {
        let mut svg = format!(
            r##"<radialGradient id="rays" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="640"><stop stop-color="{color}" stop-opacity=".9"/><stop offset="1" stop-color="{color}" stop-opacity="0"/></radialGradient><path fill="url(#rays)" d=""##
        );
        for i in 0..12 {
            let edge = |by: f32| {
                let (sin, cos) = ((i as f32 + by) / 12.0 * TAU).sin_cos();
                (cos * 640.0, sin * 640.0)
            };
            let ((ax, ay), (bx, by)) = (edge(-0.22), edge(0.22));
            svg.push_str(&format!("M0 0L{ax:.1} {ay:.1}L{bx:.1} {by:.1}Z"));
        }
        svg.push_str(r#""/>"#);
        let turn = (now as f32 / 40.0) % 360.0;
        self.canvas.glow(&svg, (1280.0, 1280.0), place.turn(turn))
    }

    fn confetti(&mut self, near: Near, t: u32, pieces: u32) -> Drawn {
        let start = AWARD_MS + 750;
        let age = t.saturating_sub(start) as f32 / 1000.0;
        if t < start || age > 3.2 {
            return Ok(());
        }
        let style = self.show.style;
        let colors = [style.accent, WIN, style.chip, PAPER].map(escape);
        for i in 0..pieces {
            // Fixed, even scatter: the same hand always gives the same video.
            let seed = i as f32 * 0.618_034;
            let angle = seed.fract() * TAU;
            let speed = 90.0 + 210.0 * (i as f32 * 0.754_877).fract();
            let (dx, dy) = (angle.cos() * speed, angle.sin() * speed - 170.0);
            // Paper slows down in the air and then flutters.
            let slow = (1.0 - (-1.6 * age).exp()) / 1.6;
            let x = dx * slow + 9.0 * (age * 5.0 + seed).sin();
            let y = dy * slow + 62.0 * age * age;
            let place = near
                .at(x, y)
                .turn(age * 540.0 * (seed.fract() - 0.5) + seed * 90.0)
                .narrow((age * 7.0 + seed).cos())
                .alpha((3.2 - age) / 0.8);
            let color = &colors[i as usize % colors.len()];
            let svg = format!(r#"<rect x="-5.5" y="-3.5" width="11" height="7" fill="{color}"/>"#);
            self.canvas.stamp(&svg, (13.0, 9.0), place)?;
        }
        Ok(())
    }
}

/// What the badge says: any way of putting the last chip in is an all-in.
pub(super) fn called(kind: LoggedKind, all_in: bool) -> LoggedKind {
    match kind {
        LoggedKind::Fold => LoggedKind::Fold,
        _ if all_in => LoggedKind::AllIn,
        kind => kind,
    }
}

pub(super) fn action_fill(kind: LoggedKind) -> &'static str {
    match kind {
        LoggedKind::Fold => "#8c8f98",
        LoggedKind::AllIn => RED,
        LoggedKind::Bet | LoggedKind::Raise => "#ffb02e",
        LoggedKind::Call => "#5cc8ff",
        LoggedKind::Check => "#cfd6e4",
        LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => PAPER,
    }
}
