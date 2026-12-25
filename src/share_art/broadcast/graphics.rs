//! What the editor puts on top of the picture: light, titles and figures.

use std::f32::consts::{PI, TAU};

use crate::{history::DetailAction, poker::engine::LoggedKind};

use super::{
    super::{
        art::{caption_lines, escape, readable_on, short, words},
        table::{INK, PAPER, WIN, amount, name, text},
    },
    AWARD_MS, Beat, Caption, INTRO_MS, SPEAK_MS, Shot,
    canvas::at,
    draw::{Drawn, Lay, Moment, Painter},
    forced,
    lettering::{Drawing, count, ease, fitted, label, measure, mix, percent, pop, smooth, span},
    players::{RED, action_fill, called},
};

const NIGHT: [u8; 3] = [10, 11, 16];

/// Where the words of a speaker appear, and the head they come from.
struct Bubble {
    left: f32,
    width: f32,
    bottom: f32,
    tip: (f32, f32),
}

impl Painter<'_, '_> {
    pub(super) fn graphics(&mut self, m: &Moment<'_>) -> Drawn {
        self.dust(m)?;
        self.light(m)?;
        match m.shot.beat {
            Beat::Intro => self.intro(m)?,
            Beat::Outro => self.outro(m)?,
            _ => {
                self.scoreboard(m)?;
                self.contenders(m)?;
            }
        }
        match m.shot.beat {
            Beat::Action(action) => self.call(m, action)?,
            Beat::AllIn => self.all_in(m)?,
            Beat::Award => self.verdict(m)?,
            Beat::Note(caption) => self.speech(m, caption)?,
            _ => {}
        }
        if !matches!(m.shot.beat, Beat::Outro) {
            self.imprint()?;
        }
        self.stinger(m)
    }

    fn portrait(&self) -> bool {
        self.show.set.portrait()
    }

    fn middle(&self) -> (f32, f32) {
        let (w, h) = self.show.set.size();
        (w / 2.0, h / 2.0)
    }

    /// Specks in the spotlight; their distance gives the camera depth.
    fn dust(&mut self, m: &Moment<'_>) -> Drawn {
        let color = escape(self.show.style.accent);
        let svg = format!(
            r##"<radialGradient id="speck"><stop stop-color="{color}" stop-opacity=".9"/><stop offset=".45" stop-color="{color}" stop-opacity=".45"/><stop offset="1" stop-color="{color}" stop-opacity="0"/></radialGradient><circle r="30" fill="url(#speck)"/>"##
        );
        let (across, along) = self.show.set.stage.reach();
        for i in 0..34 {
            let seed = |by: f32| (i as f32 * by).fract();
            let float = (m.now as f32 / 14_000.0 + seed(0.754_877)).fract();
            let (_, place) = self.standing([
                (seed(0.618_034) - 0.5) * across * 2.8,
                (seed(0.569_840) - 0.5) * along * 2.8,
                60.0 + 440.0 * float,
            ]);
            let glint = 0.5 + 0.5 * (m.now as f32 / 1700.0 + i as f32).sin();
            let alpha = (float * PI).sin() * (0.1 + 0.2 * glint);
            let size = 0.12 + 0.3 * seed(0.381_966);
            self.canvas
                .glow(&svg, (62.0, 62.0), place.scale(size).alpha(alpha))?;
        }
        Ok(())
    }

    /// Darkness around what the camera looks at, red when a stack is at stake.
    fn light(&mut self, m: &Moment<'_>) -> Drawn {
        let (w, h) = self.show.set.size();
        let edge = |color: &str, clear: f32| {
            format!(
                r##"<radialGradient id="edge" gradientUnits="userSpaceOnUse" cx="0" cy="0" r="{:.0}"><stop offset="{clear}" stop-color="{color}" stop-opacity="0"/><stop offset="1" stop-color="{color}" stop-opacity="1"/></radialGradient><rect x="{}" y="{}" width="{w}" height="{h}" fill="url(#edge)"/>"##,
                w.hypot(h) * 0.57,
                -w / 2.0,
                -h / 2.0
            )
        };
        let look = |shot: &Shot<'_>| match shot.beat {
            Beat::Think(_) | Beat::Note(_) | Beat::Award => 0.85,
            Beat::Street(_) if shot.squeezed() => 1.0,
            Beat::Street(_) => 0.72,
            _ => 0.6,
        };
        let dark = m.blend(look, 600);
        self.canvas.overlay(&edge("#030408", 0.2), (w, h), dark)?;

        let tense = |shot: &Shot<'_>| match shot.beat {
            Beat::AllIn | Beat::Street(true) => 1.0,
            Beat::Action(_) if shot.shove().is_some() => 1.0,
            Beat::Think(seat) if super::facing_all_in(&shot.before, seat) => 0.9,
            _ => 0.0,
        };
        let heart = (m.t % super::HEARTBEAT_MS) as f32 / super::HEARTBEAT_MS as f32;
        let red = m.blend(tense, 300) * (0.34 + 0.36 * (-3.5 * heart).exp());
        self.canvas.overlay(&edge(RED, 0.52), (w, h), red)?;

        let flash = match m.shot.beat {
            Beat::Street(_) if m.shot.squeezed() && m.t >= m.shot.reveal_ms() => {
                m.t - m.shot.reveal_ms()
            }
            Beat::AllIn => m.t,
            _ => return Ok(()),
        };
        self.canvas
            .wash([255, 255, 255], 0.4 * (1.0 - span(flash, 0, 260)));
        Ok(())
    }

    /// The street and the pot at the top of the picture.
    fn scoreboard(&mut self, m: &Moment<'_>) -> Drawn {
        let show = self.show;
        let shot = m.shot;
        let street = match shot.beat {
            Beat::Award => &show.lang.words().result,
            Beat::AllIn => show.lang.action(LoggedKind::AllIn),
            Beat::Street(_) if m.t < shot.sweep_ms() => show.lang.street(shot.before.street),
            _ => show.lang.street(shot.frame.street),
        };
        let (value, bump) = match shot.beat {
            Beat::Award => (show.hand.summary.pot, 0.0),
            Beat::Action(action) if action.amount > 0 => (
                count(shot.before.pot, shot.frame.pot, ease(span(m.t, 200, 500))),
                (span(m.t, 250, 420) * PI).sin(),
            ),
            _ => (shot.frame.pot, 0.0),
        };
        let y = if self.portrait() { 92.0 } else { 36.0 };
        let (x, _) = self.middle();
        let pot = show.lang.figure(&show.lang.pot, &amount(value));
        let (left, right) = (
            measure(street, 20).min(170.0) + 28.0,
            measure(&pot, 24).min(230.0) + 32.0,
        );
        let width = left + right;
        let edge = -width / 2.0;
        let accent = show.style.accent;
        let mut svg = format!(
            r##"<clipPath id="bug"><rect x="{edge}" y="-21" width="{width}" height="42" rx="11"/></clipPath><g clip-path="url(#bug)"><rect x="{edge}" y="-21" width="{width}" height="42" fill="{INK}" opacity=".92"/><rect x="{edge}" y="-21" width="{left}" height="42" fill="{}"/></g>"##,
            escape(accent)
        );
        let size = fitted(street, 20, left - 18.0);
        let middle = (edge + left / 2.0) as i32;
        text(
            &mut svg,
            middle,
            7,
            size,
            readable_on(accent),
            "middle",
            street,
        );
        let size = fitted(&pot, 24, right - 20.0);
        let middle = (edge + left + right / 2.0) as i32;
        text(&mut svg, middle, 9, size, PAPER, "middle", &pot);
        let enter = match shot.beat {
            Beat::Deal => ease(span(m.t, 500, 420)),
            _ => 1.0,
        };
        let place = at(x, mix(-40.0, y, enter)).scale(1.0 + 0.12 * bump);
        self.canvas.stamp(&svg, (width + 4.0, 46.0), place)
    }

    /// Whose room this is, and where to find it.
    fn imprint(&mut self) -> Drawn {
        let show = self.show;
        let (w, h) = show.set.size();
        let summary = &show.hand.summary;
        let room = short(show.style.room, 25);
        let width = measure(&room, 20) + 58.0;
        let mut svg = format!(
            r##"<rect x="{}" y="-20" width="{width}" height="40" rx="12" fill="{INK}" opacity=".72"/><use href="#brand" xlink:href="#brand" transform="translate({} -15) scale(.469)"/>"##,
            -width / 2.0,
            -width / 2.0 + 6.0
        );
        let x = (-width / 2.0 + 44.0) as i32;
        text(&mut svg, x, 7, 20, PAPER, "start", &room);
        let top = 36.0;
        self.canvas
            .stamp(&svg, (width + 2.0, 42.0), at(24.0 + width / 2.0, top))?;
        let small = |value: &str, size: u32, limit: f32| {
            let size = fitted(value, size, limit - 24.0);
            let width = measure(value, size) + 24.0;
            let high = size as f32 * 1.7;
            let mut svg = format!(
                r##"<rect x="{}" y="{}" width="{width}" height="{high}" rx="10" fill="{INK}" opacity=".72"/>"##,
                -width / 2.0,
                -high / 2.0
            );
            let y = size as i32 * 36 / 100;
            text(&mut svg, 0, y, size, PAPER, "middle", value);
            Drawing {
                svg,
                size: (width + 2.0, high + 2.0),
            }
        };
        let number = small(&show.lang.hand(summary.hand_number), 17, 260.0);
        self.draw(&number, at(w - 24.0 - number.size.0 / 2.0, top))?;
        let foot = h - 30.0;
        let stakes = format!(
            "{}/{} {}",
            amount(summary.small_blind),
            amount(summary.big_blind),
            short(&summary.asset, 12)
        );
        let stakes = small(&stakes, 17, 220.0);
        self.draw(&stakes, at(24.0 + stakes.size.0 / 2.0, foot))?;
        if let Some(link) = show.style.link() {
            let link = small(&link, 26, w * 0.62);
            self.draw(&link, at(w - 24.0 - link.size.0 / 2.0, foot))?;
        }
        Ok(())
    }

    /// The hands still in, while the camera is on the board.
    fn contenders(&mut self, m: &Moment<'_>) -> Drawn {
        let on = |shot: &Shot<'_>| f32::from(u8::from(matches!(shot.beat, Beat::Street(_))));
        let shown = m.blend(on, 420);
        if shown <= 0.0 {
            return Ok(());
        }
        let show = self.show;
        let portrait = self.portrait();
        let (columns, limit) = if portrait { (2, 6) } else { (5, 5) };
        let live = |seat: usize| m.shot.frame.seats[seat].is_some_and(|seat| !seat.folded);
        let mut seats: Vec<_> = show
            .set
            .places
            .iter()
            .map(|place| place.seat)
            .filter(|seat| live(seat.seat))
            .collect();
        seats.truncate(limit);
        let (w, h) = show.set.size();
        let (cell, row) = if portrait {
            (336.0, 86.0)
        } else {
            // Five of them fill the width.
            (238.0_f32.min((w - 20.0) / seats.len().max(1) as f32), 78.0)
        };
        let rows = seats.len().div_ceil(columns);
        let top = h - if portrait { 230.0 } else { 104.0 } - (rows as f32 - 1.0) * row;
        let favourite = self.favourite(m);
        for (n, seat) in seats.iter().enumerate() {
            let in_row = (seats.len() - n / columns * columns).min(columns) as f32;
            let x = w / 2.0 + ((n % columns) as f32 - (in_row - 1.0) / 2.0) * cell;
            let enter = smooth((shown * 1.6 - n as f32 * 0.12).clamp(0.0, 1.0));
            let y = top + (n / columns) as f32 * row + (1.0 - enter) * 160.0;
            let share = self.share(m, seat.seat);
            let leads = share.is_some_and(|share| share >= favourite);
            let wide = cell - 12.0;
            let high = row - 10.0;
            let (left, up) = (-wide / 2.0, -high / 2.0);
            let line = if leads { WIN } else { "#736763" };
            let mut svg = format!(
                r##"<rect x="{left}" y="{up}" width="{wide}" height="{high}" rx="13" fill="{INK}" opacity=".94"/><rect x="{left}" y="{up}" width="{wide}" height="{high}" rx="13" fill="none" stroke="{line}" stroke-width="2"/>"##
            );
            let who = short(name(seat, show.players), 18);
            let text_x = left as i32 + 84;
            // Without odds the name has the whole height.
            let (size, name_y) = if share.is_some() { (16, -10) } else { (21, 7) };
            let share_y = 23;
            let size = fitted(&who, size, wide - 100.0);
            text(&mut svg, text_x, name_y, size, PAPER, "start", &who);
            if let Some(share) = share {
                let color = if leads { WIN } else { PAPER };
                text(
                    &mut svg,
                    text_x,
                    share_y,
                    28,
                    color,
                    "start",
                    &percent(share),
                );
            }
            let size = (wide + 4.0, high + 4.0);
            self.canvas.stamp(&svg, size, at(x, y).alpha(enter))?;
            for i in 0..2 {
                let value = seat.cards.map(|cards| cards[i]);
                let lay = Lay {
                    centre: self.on_screen(x + left + 24.0 + i as f32 * 32.0, y),
                    width: 36.0,
                    up: 1.0,
                    turn: i as f32 * 8.0 - 4.0,
                    flip: if value.is_some() { 0.0 } else { 180.0 },
                    alpha: enter,
                };
                self.card(self.flat, value, false, lay)?;
            }
            if let Some((change, p)) = self.swing(m, seat.seat) {
                let up = change > 0.0;
                let (color, arrow) = if up {
                    (WIN, "M-7 5 0 -6 7 5Z")
                } else {
                    (RED, "M-7 -5 0 6 7 -5Z")
                };
                let figure = format!("{:.0}", change.abs() * 100.0);
                let ink = readable_on(color);
                let mut svg = format!(
                    r#"<rect x="-26" y="-13" width="52" height="26" rx="8" fill="{color}"/><path transform="translate(-14 0) scale(.85)" d="{arrow}" fill="{ink}"/>"#
                );
                text(&mut svg, 8, 6, 17, ink, "middle", &figure);
                let rise = if up { -1.0 } else { 1.0 } * (1.0 - ease(p)) * -18.0;
                let place = at(x + wide / 2.0 - 32.0, y + 13.0 + rise);
                self.canvas
                    .stamp(&svg, (54.0, 28.0), place.scale(pop(p)).alpha(enter))?;
            }
        }
        Ok(())
    }

    /// A point of the picture in front of the flat lens.
    fn on_screen(&self, x: f32, y: f32) -> [f32; 3] {
        let (cx, cy) = self.middle();
        [x - cx, y - cy, 0.0]
    }

    /// An announcement of what a player has just done.
    fn call(&mut self, m: &Moment<'_>, action: &DetailAction) -> Drawn {
        let show = self.show;
        let all_in = m.shot.frame.seats[action.seat].is_some_and(|seat| seat.all_in);
        let kind = called(action.kind, all_in);
        if forced(action.kind) || matches!(kind, LoggedKind::Fold | LoggedKind::Check) {
            return Ok(());
        }
        let Some(place) = show.set.place(action.seat) else {
            return Ok(());
        };
        let paid = if action.kind == LoggedKind::Call {
            action.amount
        } else {
            action.to
        };
        let word = show.lang.action(kind).to_uppercase();
        let line = show.lang.figure(&word, &amount(paid));
        let who = short(name(place.seat, show.players), 24);
        let (x, _) = self.middle();
        let (w, h) = show.set.size();
        let y = h - if self.portrait() { 210.0 } else { 104.0 };
        let enter = ease(span(m.t, 60, 300));
        let leave = ease(1.0 - span(m.left(), 0, 200));
        let slide = (1.0 - enter) * -w * 0.7 + leave * w * 0.7;
        let alpha = enter * (1.0 - leave);
        let hit = 1.0 + 0.22 * (1.0 - ease(span(m.t, 260, 260))) * f32::from(u8::from(all_in));
        let big = if all_in { 54 } else { 44 };
        let fill = action_fill(kind);
        self.pill(
            &line,
            big,
            fill,
            w - 120.0,
            at(x + slide, y).scale(hit).alpha(alpha),
        )?;
        // The name follows a moment behind.
        let late = (1.0 - ease(span(m.t, 130, 320))) * -w * 0.7 + leave * w * 0.7;
        let lift = big as f32 * 0.85 + 15.0;
        self.pill(&who, 22, INK, 420.0, at(x + late, y - lift).alpha(alpha))
    }

    fn all_in(&mut self, m: &Moment<'_>) -> Drawn {
        let (x, y) = self.middle();
        let y = if self.portrait() { y - 100.0 } else { y - 20.0 };
        self.shockwave([0.0; 3], m.t.saturating_sub(120), RED)?;
        let leave = 1.0 - span(m.t, 1950, 350);
        let word = self.show.lang.action(LoggedKind::AllIn).to_uppercase();
        let hit = 3.4 - 2.4 * ease(span(m.t, 0, 240));
        let creep = 1.0 + 0.06 * span(m.t, 240, 2000);
        let limit = if self.portrait() { 600.0 } else { 760.0 };
        let place = at(x, y)
            .scale(hit * creep)
            .turn(-4.0)
            .alpha(leave.min(span(m.t, 0, 140)));
        self.pill(&word, 112, RED, limit, place)
    }

    /// Who won, and with what.
    fn verdict(&mut self, m: &Moment<'_>) -> Drawn {
        let show = self.show;
        let winners = self.winners();
        let Some(&(first, _)) = winners.first() else {
            return Ok(());
        };
        let made = show
            .hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .find(|winner| winner.seat == first)
            .and_then(|winner| winner.best)
            .map(|best| show.lang.made(best));
        let who = winners
            .iter()
            .filter_map(|&(seat, _)| show.set.place(seat))
            .map(|place| short(name(place.seat, show.players), 18))
            .collect::<Vec<_>>()
            .join(" + ");
        let (x, _) = self.middle();
        let (w, h) = show.set.size();
        let y = h - if self.portrait() { 220.0 } else { 112.0 };
        let limit = w - 100.0;
        let first = span(m.t, 350, 340);
        if let Some(made) = made {
            if first > 0.0 {
                self.pill(&made, 38, WIN, limit, at(x, y + 22.0).scale(pop(first)))?;
            }
            // The name waits until the hand has been read.
            let p = span(m.t, AWARD_MS - 200, 340);
            if p > 0.0 {
                let place = at(x, y - 38.0).scale(pop(p));
                self.pill(&who, 32, INK, limit, place)?;
            }
            return Ok(());
        }
        if first > 0.0 {
            self.pill(&who, 44, WIN, limit, at(x, y).scale(pop(first)))?;
        }
        Ok(())
    }

    /// The hands that decide the pot: every one that reached the end, or the
    /// last to give up against the one that did not.
    fn rivals(&self) -> Vec<usize> {
        let places = &self.show.set.places;
        let mut out: Vec<usize> = self
            .show
            .hand
            .actions
            .iter()
            .filter(|action| action.kind == LoggedKind::Fold)
            .map(|action| action.seat)
            .collect();
        let mut rivals: Vec<_> = (0..places.len())
            .filter(|&i| !out.contains(&places[i].seat.seat))
            .collect();
        if rivals.len() < 2 {
            let last = out.pop();
            rivals.extend(
                places
                    .iter()
                    .position(|place| Some(place.seat.seat) == last),
            );
        }
        rivals.sort_by_key(|&i| places[i].seat.seat);
        rivals.truncate(4);
        rivals
    }

    /// The question of the video, readable from its very first frame.
    fn intro(&mut self, m: &Moment<'_>) -> Drawn {
        let show = self.show;
        let t = m.t;
        self.canvas.wash(NIGHT, 0.7);
        let (w, _) = show.set.size();
        let (cx, cy) = self.middle();
        let accent = show.style.accent;
        let rays = at(cx, cy).scale(1.25).alpha(0.3);
        self.rays(rays, m.now, &escape(accent))?;
        let push = 1.0 + 0.07 * t as f32 / INTRO_MS as f32;
        let rivals = self.rivals();
        let portrait = self.portrait();
        // Two to a row on a phone, one row on a wide screen.
        let columns = if portrait { 2 } else { rivals.len().max(1) };
        let cell = match (portrait, rivals.len()) {
            (true, _) => 330.0,
            (false, ..=2) => 420.0,
            _ => 285.0,
        };
        let rows = rivals.len().div_ceil(columns).max(1);
        let row = 268.0;
        let zoom = |x: f32, y: f32| at(cx + (x - cx) * push, cy + (y - cy) * push).scale(push);
        let title = cy - row * rows as f32 / 2.0 - 52.0;
        let limit = w - 90.0;
        let slam = 1.0 + 0.35 * (1.0 - ease(span(t, 0, 260)));
        let size = if portrait { 76 } else { 82 };
        self.draw(
            &label(&show.lang.words().who_wins, size, PAPER, limit),
            zoom(cx, title).scale(slam),
        )?;
        for (n, &i) in rivals.iter().enumerate() {
            let in_row = (rivals.len() - n / columns * columns).min(columns) as f32;
            let column = (n % columns) as f32 - (in_row - 1.0) / 2.0;
            // They close in on each other from both sides.
            let enter = 1.0 - ease(span(t, 0, 520));
            let x = cx + column * cell + column.signum() * enter * 90.0;
            let y = cy + ((n / columns) as f32 - (rows as f32 - 1.0) / 2.0) * row;
            let seat = show.set.places[i].seat;
            let phase = t as f32 / 2600.0 * TAU + n as f32 * PI;
            for side in 0..2 {
                let lean = side as f32 * 2.0 - 1.0;
                let sway = 20.0 * (phase + side as f32 * 0.5).sin();
                let value = seat.cards.map(|cards| cards[side]);
                let lift = 5.0 * (phase * 1.3 + side as f32).cos();
                let [x, y, z] = self.on_screen(
                    cx + (x + lean * 62.0 - cx) * push,
                    cy + (y - 22.0 + lift - cy) * push,
                );
                let lay = Lay {
                    centre: [x, y, z],
                    width: 122.0 * push,
                    up: 1.0,
                    turn: lean * 6.0,
                    flip: sway + if value.is_some() { 0.0 } else { 180.0 },
                    alpha: 1.0,
                };
                self.card(self.flat, value, false, lay)?;
            }
            let who = short(name(seat, show.players), 18);
            self.pill(&who, 27, PAPER, cell - 16.0, zoom(x, y + 98.0))?;
        }
        if rivals.len() == 2 {
            let p = pop(span(t, 260, 320));
            let place = zoom(cx, cy - 16.0).scale(p.max(0.0)).turn(-8.0);
            self.pill("VS", 46, RED, 120.0, place)?;
        }
        let pot = show
            .lang
            .figure(&show.lang.pot, &amount(show.hand.summary.pot));
        let beat = 1.0 + 0.05 * (t as f32 / 520.0 * TAU).sin();
        let foot = cy + row * rows as f32 / 2.0 + 34.0;
        self.pill(&pot, 44, accent, limit, zoom(cx, foot).scale(beat))
    }

    /// Where to play, large enough to type from a phone.
    fn outro(&mut self, m: &Moment<'_>) -> Drawn {
        let show = self.show;
        let t = m.t;
        self.canvas.wash(NIGHT, 0.74);
        let (cx, cy) = self.middle();
        let accent = show.style.accent;
        let logo = at(cx, cy - 116.0);
        self.rays(logo.scale(0.95).alpha(0.4), m.now, &escape(accent))?;
        let limit = show.set.size().0 - 90.0;
        self.canvas.stamp(
            r##"<use href="#brand" xlink:href="#brand" transform="translate(-72 -72) scale(2.25)"/>"##,
            (152.0, 152.0),
            logo.scale(pop(span(t, 100, 460)).max(0.0)),
        )?;
        let p = ease(span(t, 300, 420));
        let rise = 30.0 * (1.0 - p);
        self.draw(
            &label(show.style.room, 60, PAPER, limit),
            at(cx, cy + 16.0 + rise).alpha(p),
        )?;
        if let Some(link) = show.style.link() {
            let p = span(t, 560, 360);
            let beat = 1.0 + 0.03 * (t as f32 / 700.0 * TAU).sin();
            let place = at(cx, cy + 112.0).scale(pop(p).max(0.0) * beat);
            self.pill(&link, 48, accent, limit, place.alpha(p * 3.0))?;
        }
        Ok(())
    }

    /// The room's colors sweep over a cut.
    fn stinger(&mut self, m: &Moment<'_>) -> Drawn {
        let Some(p) = m.stinger() else {
            return Ok(());
        };
        let (w, h) = self.show.set.size();
        let (cx, cy) = self.middle();
        let lean = h * 0.2;
        let half = w * 0.8 + lean;
        let band = |color: &str| {
            format!(
                r#"<path d="M{} {}H{}L{} {}H{}Z" fill="{}"/>"#,
                -half + lean,
                -h / 2.0 - 2.0,
                half + lean,
                half - lean,
                h / 2.0 + 2.0,
                -half - lean,
                escape(color)
            )
        };
        let size = ((half + lean) * 2.0, h + 4.0);
        let travel = (p - 0.5) * 2.0 * (half + lean + w / 2.0) * 1.15;
        let accent = self.show.style.accent;
        for (color, ahead) in [
            (PAPER, 0.14),
            (accent, 0.08),
            (PAPER, -0.14),
            (accent, -0.08),
        ] {
            let x = cx + travel + ahead * w;
            self.canvas.stamp(&band(color), size, at(x, cy))?;
        }
        self.canvas.stamp(&band(INK), size, at(cx + travel, cy))?;
        let logo = at(cx + travel * 0.35, cy)
            .scale(1.0 + (0.5 - p).abs())
            .alpha(1.0 - (p - 0.5).abs() * 3.0);
        self.canvas.stamp(
            r##"<use href="#brand" xlink:href="#brand" transform="translate(-96 -96) scale(3)"/>"##,
            (200.0, 200.0),
            logo,
        )
    }

    /// How loud a speaker is: until the last word, and then not at all.
    pub(super) fn voice(&self, m: &Moment<'_>, words: &str) -> f32 {
        let end = talk_ms(m.shot, words);
        span(m.t, opens_ms(m.shot) + 60, 160) * (1.0 - span(m.t, end, 220))
    }

    /// The words of a player, spoken one after another.
    fn speech(&mut self, m: &Moment<'_>, caption: Caption<'_>) -> Drawn {
        let show = self.show;
        let Some(place) = show.set.place(caption.seat) else {
            return Ok(());
        };
        let portrait = self.portrait();
        let (cx, cy) = self.middle();
        let bubble = if portrait {
            Bubble {
                left: cx - 326.0,
                width: 652.0,
                bottom: cy + 36.0,
                tip: (cx - 108.0, cy + 82.0),
            }
        } else {
            Bubble {
                left: cx - 370.0,
                width: 700.0,
                bottom: cy - 58.0,
                tip: (cx - 262.0, cy - 14.0),
            }
        };
        let size = if portrait { 31 } else { 27 };
        let line_h = size as f32 * 1.34;
        let room = bubble.width - 60.0;
        let count = caption.text.chars().count().max(1) as f32;
        let columns = room / (measure(caption.text, size) / count);
        let lines = caption_lines(caption.text, columns as usize, 8);
        let height = 62.0 + line_h * lines.len() as f32;
        let accent = escape(show.style.accent);
        let (left, top) = (-bubble.width / 2.0, -height / 2.0);
        // The tail, from the middle of the drawing.
        let centre = (
            bubble.left + bubble.width / 2.0,
            bubble.bottom - height / 2.0,
        );
        let tail = (bubble.tip.0 - centre.0, bubble.tip.1 - centre.1);
        let foot = height / 2.0;
        let mut svg = format!(
            r##"<g opacity=".35" transform="translate(0 7)"><rect x="{left}" y="{top}" width="{w}" height="{height}" rx="24" fill="#000"/></g><path d="M{} {f}L{} {}L{} {f}Z" fill="{PAPER}"/><rect x="{left}" y="{top}" width="{w}" height="{height}" rx="24" fill="{PAPER}"/><rect x="{}" y="{}" width="44" height="5" rx="2.5" fill="{accent}"/>"##,
            tail.0 + 4.0,
            tail.0,
            tail.1,
            tail.0 + 52.0,
            -22.0,
            top + 40.0,
            w = bubble.width,
            f = foot - 6.0,
        );
        let who = short(name(place.seat, show.players), 40);
        let who_size = fitted(&who, 20, room);
        text(
            &mut svg,
            0,
            top as i32 + 30,
            who_size,
            "#5b5148",
            "middle",
            &who,
        );
        // Words that are still to come keep their place, unseen.
        let opens = opens_ms(m.shot);
        let end = talk_ms(m.shot, caption.text);
        let said = span(m.t, opens + 120, end.saturating_sub(opens + 120));
        let mut left_to_say =
            (said * caption.text.split_whitespace().count() as f32).ceil() as usize;
        for (i, line) in lines.iter().enumerate() {
            let parts: Vec<_> = line.split(' ').collect();
            let now = left_to_say.min(parts.len());
            left_to_say -= now;
            let y = top + 50.0 + line_h * (i as f32 + 0.78);
            svg.push_str(&format!(
                r##"<text x="0" y="{y:.1}" fill="{INK}" font-size="{size}" font-weight="700" text-anchor="middle">{}<tspan fill-opacity="0">{}{}</tspan></text>"##,
                words(&parts[..now].join(" ")),
                if now > 0 && now < parts.len() { " " } else { "" },
                words(&parts[now..].join(" "))
            ));
        }
        // It grows out of the speaker's head and shrinks back into it.
        let p = pop(span(m.t, opens, 260)).max(0.0) * ease(span(m.left(), 0, 140));
        let place = at(
            mix(bubble.tip.0, centre.0, p),
            mix(bubble.tip.1, centre.1, p),
        );
        let place = if p == 1.0 { place } else { place.scale(p) };
        let reach = (
            bubble.width + 16.0,
            height + 2.0 * (tail.1 - foot).max(10.0) + 4.0,
        );
        self.canvas.stamp(&svg, reach, place)
    }
}

/// When a speaker has finished: about as fast as one reads, and early enough
/// to read the end.
fn talk_ms(shot: &Shot<'_>, words: &str) -> u32 {
    let natural = opens_ms(shot) + 260 + words.chars().count() as u32 * 34;
    natural.min(shot.duration_ms * 65 / 100)
}

/// The camera reaches a speaker before the first word.
fn opens_ms(shot: &Shot<'_>) -> u32 {
    SPEAK_MS.min(shot.duration_ms / 4)
}
