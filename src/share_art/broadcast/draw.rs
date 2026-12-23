//! Draws a moment of a shot: the still table once, everything that moves as
//! sprites on top.

use std::f32::consts::{PI, TAU};

use resvg::tiny_skia::Pixmap;

use crate::{
    history::{DetailSeat, HandDetail},
    poker::{
        MAX_SEATS,
        engine::{LoggedKind, Street},
    },
};

use super::{
    super::{
        Language, Layout, Presentation,
        art::{caption_lines, escape, readable_on, short},
        avatar,
        replay::Frame,
        table::{
            self, HandStyle, INK, Middle, PAPER, Stage, WIN, amount, background, felt_brand, name,
            positions, text,
        },
    },
    AWARD_MS, Beat, Caption, SQUEEZE_MS, SWEEP_MS, Shot,
    canvas::{At, Canvas, at},
    odds::{self, Odds},
};

type Drawn = Result<(), String>;

const HOLE_CARD: i32 = 44;
const PLATE: (f32, f32) = (176.0, 58.0);
/// Offsets from a seat's centre.
const PLATE_Y: f32 = 34.0;
const HOLE_Y: f32 = -28.0;
const HOLE_X: [f32; 2] = [15.0, 63.0];
const LANE_X: f32 = -47.0;

/// Progress of a movement that starts at `start` and takes `length` ms.
fn span(t: u32, start: u32, length: u32) -> f32 {
    (t.saturating_sub(start) as f32 / length.max(1) as f32).min(1.0)
}

fn ease(p: f32) -> f32 {
    1.0 - (1.0 - p).powi(3)
}

/// Overshoots a little, then settles.
fn pop(p: f32) -> f32 {
    let q = p - 1.0;
    1.0 + 2.7 * q.powi(3) + 1.7 * q.powi(2)
}

fn mix(from: f32, to: f32, p: f32) -> f32 {
    from + (to - from) * p
}

fn count(from: u64, to: u64, p: f32) -> u64 {
    if p >= 1.0 {
        return to;
    }
    let moved = (from.abs_diff(to) as f64 * f64::from(p)) as u64;
    if to > from {
        from + moved
    } else {
        from - moved
    }
}

struct Place<'a> {
    seat: &'a DetailSeat,
    x: f32,
    y: f32,
}

/// A point `(dx, dy)` from the centre of a seat drawn `zoom` times its size.
#[derive(Clone, Copy)]
struct Near {
    x: f32,
    y: f32,
    zoom: f32,
}

impl Near {
    fn xy(self, dx: f32, dy: f32) -> (f32, f32) {
        (self.x + dx * self.zoom, self.y + dy * self.zoom)
    }

    fn at(self, dx: f32, dy: f32) -> At {
        let (x, y) = self.xy(dx, dy);
        at(x, y)
    }
}

pub(crate) struct Broadcast<'a> {
    hand: &'a HandDetail,
    lang: Language,
    style: HandStyle<'a>,
    players: &'a [Presentation<'a>; MAX_SEATS],
    stage: Stage,
    /// Seats grow into the room a short table leaves.
    zoom: f32,
    /// In button order, small blind first.
    places: Vec<Place<'a>>,
    odds: Vec<Odds>,
    table: Pixmap,
    canvas: Canvas,
}

impl<'a> Broadcast<'a> {
    pub(crate) fn new(
        hand: &'a HandDetail,
        lang: Language,
        style: HandStyle<'a>,
        players: &'a [Presentation<'a>; MAX_SEATS],
    ) -> Result<Self, String> {
        let stage = Stage::broadcast(style.layout, style.table);
        let scale = match style.layout {
            Layout::Landscape => 1.6,
            Layout::Portrait => 1.5,
        };
        let canvas = Canvas::new(stage.size, scale, table::defs(style))?;
        let table = canvas.picture(&still(hand, lang, style, stage))?;
        let mut seats: Vec<_> = hand.seats.iter().collect();
        seats.sort_by_key(|seat| seat.seat);
        let mut places: Vec<_> = seats
            .into_iter()
            .zip(positions(stage, hand.seats.len()))
            .map(|(seat, (x, y))| Place {
                seat,
                x: (x + stage.cx) as f32,
                y: (y + stage.cy) as f32,
            })
            .collect();
        places.sort_by_key(|place| (place.seat.seat + MAX_SEATS - hand.button - 1) % MAX_SEATS);
        Ok(Self {
            hand,
            lang,
            style,
            players,
            stage,
            zoom: match (style.layout, hand.seats.len()) {
                (Layout::Portrait, ..=2) => 1.4,
                (Layout::Landscape, ..=4) => 1.25,
                (Layout::Landscape, ..=6) => 1.2,
                _ => 1.0,
            },
            places,
            odds: odds::of(hand),
            table,
            canvas,
        })
    }

    pub(crate) fn size(&self) -> (u32, u32) {
        self.canvas.size()
    }

    /// The frame `t` ms into `shot`, as RGBA.
    pub(crate) fn frame(&mut self, shot: &Shot<'_>, t: u32) -> Result<&[u8], String> {
        self.canvas.cover(&self.table);
        let title = matches!(shot.beat, Beat::Intro | Beat::Outro);
        self.street(shot)?;
        self.board(shot, t)?;
        self.canvas.zoom = self.zoom;
        for i in 0..self.places.len() {
            self.seat(shot, t, i)?;
        }
        self.canvas.zoom = 1.0;
        self.pot(shot, t)?;
        if !title {
            self.tension(shot, t)?;
        }
        match shot.beat {
            Beat::Intro => self.intro(t)?,
            Beat::AllIn => self.all_in(t)?,
            Beat::Award => self.award(t)?,
            Beat::Note(caption) => self.caption(caption)?,
            Beat::Outro => self.outro(t)?,
            _ => {}
        }
        Ok(self.canvas.pixels())
    }

    fn portrait(&self) -> bool {
        self.stage.portrait()
    }

    fn near(&self, index: usize) -> Near {
        let Place { x, y, .. } = self.places[index];
        Near {
            x,
            y,
            zoom: self.zoom,
        }
    }

    fn centre(&self) -> (f32, f32) {
        (self.stage.cx as f32, self.stage.cy as f32)
    }

    fn pot_at(&self) -> (f32, f32) {
        let (x, y) = self.centre();
        (x, y - self.stage.board_card as f32 * 0.7 - 27.0)
    }

    fn label(&mut self, value: &str, size: u32, color: &str, width: f32, at: At) -> Drawn {
        let mut svg = String::new();
        let size = fitted(value, size, width);
        text(
            &mut svg,
            0,
            size as i32 * 36 / 100,
            size,
            color,
            "middle",
            value,
        );
        self.canvas.stamp(&svg, (width, size as f32 * 1.6), at)
    }

    /// Text on a rounded fill as wide as the text needs.
    fn pill(&mut self, value: &str, size: u32, fill: &str, limit: f32, at: At) -> Drawn {
        // A long word gives up its margin before its size.
        let roomy = size as f32 * 0.8;
        let pad = ((limit - measure(value, size)) / 2.0).clamp(roomy * 0.45, roomy);
        let size = fitted(value, size, limit - 2.0 * pad);
        let width = (measure(value, size) + 2.0 * pad).round();
        let height = (size as f32 * 1.7).round();
        let mut svg = format!(
            r#"<rect x="{}" y="{}" width="{width}" height="{height}" rx="{}" fill="{}"/>"#,
            -width / 2.0,
            -height / 2.0,
            (height * 0.32).round(),
            escape(fill)
        );
        let ink = readable_on(fill);
        text(
            &mut svg,
            0,
            size as i32 * 36 / 100,
            size,
            ink,
            "middle",
            value,
        );
        self.canvas.stamp(&svg, (width + 2.0, height + 2.0), at)
    }

    /// The picture of a card; `None` is its back.
    fn card(&mut self, value: Option<u8>, width: i32, win: bool, at: At) -> Drawn {
        let height = width * 90 / 64;
        let mut svg = String::new();
        table::card(
            &mut svg,
            -width / 2,
            -height / 2,
            width,
            value,
            self.style,
            win,
        );
        let room = width as f32 * 0.35;
        self.canvas
            .stamp(&svg, (width as f32 + room, height as f32 + room), at)
    }

    /// A card turning from its back to its face as `p` goes from 0 to 1.
    fn flip(&mut self, value: Option<u8>, width: i32, p: f32, at: At) -> Drawn {
        let shown = value.filter(|_| p >= 0.5);
        let narrow = (p * PI).cos().abs();
        self.card(shown, width, false, at.narrow(narrow))
    }

    fn street(&mut self, shot: &Shot<'_>) -> Drawn {
        let label = match shot.beat {
            Beat::Intro | Beat::Outro => return Ok(()),
            Beat::Award => &self.lang.words().result,
            Beat::AllIn => self.lang.action(LoggedKind::AllIn),
            _ => self.lang.street(shot.frame.street),
        };
        let (x, _) = self.centre();
        let y = if self.portrait() { 88.0 } else { 34.0 };
        let accent = self.style.accent;
        self.pill(label, 20, accent, 240.0, at(x, y))
    }

    fn board(&mut self, shot: &Shot<'_>, t: u32) -> Drawn {
        let board = shot.frame.board;
        let known = shot.before.board.len();
        let best = self.best(shot);
        let width = self.stage.board_card;
        let (cx, cy) = self.centre();
        let step = (width + width / 8) as f32;
        let (deal, squeeze) = match shot.beat {
            Beat::Street(runout) => (sweep_ms(shot), runout && shot.frame.street == Street::River),
            _ => (0, false),
        };
        for (i, &card) in board.iter().enumerate() {
            let x = cx + step * (i as f32 - 2.0);
            let place = at(x, cy);
            if i < known || !matches!(shot.beat, Beat::Street(_)) {
                let win = best.contains(&card);
                let alpha = if best.is_empty() || win { 1.0 } else { 0.38 };
                self.card(Some(card), width, win, place.alpha(alpha))?;
                continue;
            }
            let start = deal + (i - known) as u32 * 130;
            let fly = ease(span(t, start, 260));
            if fly <= 0.0 {
                continue;
            }
            let from = (cx, cy - 190.0);
            let place = at(mix(from.0, x, fly), mix(from.1, cy, fly))
                .turn((1.0 - fly) * 28.0)
                .alpha(fly * 2.0);
            if squeeze {
                let grow =
                    ease(span(t, start + 200, 500)) - ease(span(t, deal + SQUEEZE_MS + 420, 260));
                let turn = span(t, deal + SQUEEZE_MS, 420);
                self.flip(Some(card), width, turn, place.scale(1.0 + 0.45 * grow))?;
            } else {
                let turn = span(t, start + 240, 260);
                self.flip(Some(card), width, turn, place)?;
            }
        }
        Ok(())
    }

    /// The winning five once the hands are compared.
    fn best(&self, shot: &Shot<'_>) -> Vec<u8> {
        if !matches!(shot.beat, Beat::Award | Beat::Outro) {
            return Vec::new();
        }
        self.hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .filter_map(|winner| winner.best)
            .flatten()
            .collect()
    }

    fn won(&self, seat: usize) -> u64 {
        self.hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .filter(|winner| winner.seat == seat)
            .fold(0, |sum, winner| sum.saturating_add(winner.amount))
    }

    fn seat(&mut self, shot: &Shot<'_>, t: u32, index: usize) -> Drawn {
        let seat = self.places[index].seat;
        let near = self.near(index);
        let (Some(now), Some(before)) = (shot.frame.seats[seat.seat], shot.before.seats[seat.seat])
        else {
            return Ok(());
        };
        let acting = match shot.beat {
            Beat::Think(actor) => actor == seat.seat,
            Beat::Action(action) => action.seat == seat.seat,
            Beat::Note(caption) => caption.seat == seat.seat,
            _ => false,
        };
        let award = matches!(shot.beat, Beat::Award);
        let done = award || matches!(shot.beat, Beat::Outro);
        let won = self.won(seat.seat);
        let winner = done && won > 0;
        let moved = match shot.beat {
            Beat::Action(_) => ease(span(t, 0, 320)),
            Beat::Award if winner => ease(span(t, AWARD_MS + 450, 700)),
            Beat::Award => 0.0,
            _ => 1.0,
        };
        let folding = now.folded && !before.folded;
        let dim = match (now.folded, folding) {
            (true, true) => mix(1.0, 0.5, moved),
            (true, false) if !acting => 0.5,
            _ => 1.0,
        };

        self.hole_cards(shot, t, index, folding, dim)?;

        if (acting && !folding) || winner {
            let glow = 0.55 + 0.3 * (t as f32 / 900.0 * TAU).sin();
            let color = escape(if winner { WIN } else { self.style.accent });
            let (w, h) = PLATE;
            let mut svg = String::new();
            for (grow, opacity) in [(18.0, ".14"), (11.0, ".22"), (5.0, ".5")] {
                svg.push_str(&format!(
                    r#"<rect x="{}" y="{}" width="{}" height="{}" rx="{}" fill="{color}" opacity="{opacity}"/>"#,
                    -(w + grow) / 2.0,
                    -(h + grow) / 2.0,
                    w + grow,
                    h + grow,
                    12.0 + grow / 2.0,
                ));
            }
            self.canvas.stamp(
                &svg,
                (w + 22.0, h + 22.0),
                near.at(0.0, PLATE_Y).alpha(glow),
            )?;
        }
        self.plate(seat, near, acting, winner, dim)?;

        let stack = count(before.stack, now.stack, moved);
        let mut svg = String::new();
        text(&mut svg, -52, 7, 20, PAPER, "start", &amount(stack));
        self.canvas
            .stamp(&svg, (110.0, 26.0), near.at(18.0, 45.0).alpha(dim))?;
        if self.hand.button == seat.seat {
            let mut svg =
                format!(r##"<circle r="11" fill="{PAPER}" stroke="{INK}" stroke-width="2"/>"##);
            text(&mut svg, 0, 5, 14, INK, "middle", "D");
            let dealer = near.at(PLATE.0 / 2.0 - 8.0, PLATE_Y + PLATE.1 / 2.0 - 8.0);
            self.canvas.stamp(&svg, (26.0, 26.0), dealer)?;
        }

        self.chance(shot, t, seat.seat, near)?;

        let badge = if winner {
            let p = span(t, AWARD_MS + 450, 300);
            Some((
                format!("+{}", amount(won)),
                WIN,
                if award { p } else { 1.0 },
            ))
        } else {
            now.last.map(|kind| {
                let fresh = matches!(shot.beat, Beat::Action(_)) && acting;
                let p = if fresh { span(t, 0, 260) } else { 1.0 };
                let fill = action_fill(kind, now.all_in);
                let kind = match kind {
                    LoggedKind::Fold => LoggedKind::Fold,
                    _ if now.all_in => LoggedKind::AllIn,
                    kind => kind,
                };
                (self.lang.action(kind).to_owned(), fill, p)
            })
        };
        if let Some((label, fill, p)) = badge
            && !matches!(shot.beat, Beat::Intro)
            && p > 0.0
        {
            let place = near.at(LANE_X, -12.0).scale(pop(p)).alpha(dim.max(0.75));
            self.pill(&label, 15, fill, 78.0, place)?;
        }
        self.bet(shot, t, index, before.bet, now.bet)
    }

    fn hole_cards(
        &mut self,
        shot: &Shot<'_>,
        t: u32,
        index: usize,
        folding: bool,
        dim: f32,
    ) -> Drawn {
        let seat = self.places[index].seat;
        let near = self.near(index);
        let folded = shot.frame.seats[seat.seat].is_some_and(|seat| seat.folded);
        if matches!(shot.beat, Beat::Intro) {
            return Ok(());
        }
        let best = self.best(shot);
        let (cx, cy) = self.centre();
        let seats = self.places.len() as u32;
        for (i, dx) in HOLE_X.into_iter().enumerate() {
            let value = seat.cards.map(|cards| cards[i]);
            let (x, y) = near.xy(dx, HOLE_Y);
            let place = at(x, y);
            match shot.beat {
                Beat::Deal => {
                    let start = (i as u32 * seats + index as u32) * (760 / (2 * seats));
                    let fly = ease(span(t, start, 280));
                    if fly <= 0.0 {
                        continue;
                    }
                    let place = at(mix(cx, x, fly), mix(cy, y, fly)).turn((1.0 - fly) * 140.0);
                    let turn = value.map_or(0.0, |_| span(t, start + 280, 280));
                    self.flip(value, HOLE_CARD, turn, place)?;
                }
                // Cards nobody saw go to the muck; known ones stay to be read.
                _ if value.is_none() && folding => {
                    let away = ease(span(t, 0, 340));
                    let place = at(mix(x, cx, away * 0.6), mix(y, cy, away * 0.6));
                    self.card(
                        None,
                        HOLE_CARD,
                        false,
                        place.turn(away * 90.0).alpha(1.0 - away),
                    )?;
                }
                _ if value.is_none() && folded => {}
                _ => {
                    let win =
                        value.is_some_and(|card| best.contains(&card)) && self.won(seat.seat) > 0;
                    let alpha = if win || (best.is_empty() && !folded) {
                        1.0
                    } else if folded {
                        dim * 0.85
                    } else {
                        0.55
                    };
                    self.card(value, HOLE_CARD, win, place.alpha(alpha))?;
                }
            }
        }
        Ok(())
    }

    fn plate(
        &mut self,
        seat: &DetailSeat,
        near: Near,
        acting: bool,
        winner: bool,
        dim: f32,
    ) -> Drawn {
        let (outline, border) = match (winner, acting) {
            (true, _) => (WIN.to_owned(), 3),
            (_, true) => (escape(self.style.accent), 3),
            _ => ("#736763".to_owned(), 1),
        };
        let (w, h) = PLATE;
        let mut svg = format!(
            r##"<rect x="{0}" y="{1}" width="{w}" height="{h}" rx="12" fill="#151619" opacity=".5" transform="translate(0 4)"/><rect x="{0}" y="{1}" width="{w}" height="{h}" rx="12" fill="url(#plate)" stroke="{outline}" stroke-width="{border}"/>"##,
            -w / 2.0,
            -h / 2.0
        );
        if let Some(uri) = self.players[seat.seat].avatar {
            let uri = escape(uri);
            svg.push_str(&format!(
                r##"<clipPath id="face"><circle cx="-61" r="20"/></clipPath><circle cx="-61" r="20" fill="{PAPER}"/><image x="-81" y="-20" width="40" height="40" preserveAspectRatio="xMidYMid meet" xlink:href="{uri}" clip-path="url(#face)"/>"##
            ));
        } else {
            svg.push_str(r#"<g transform="translate(-82 -21) scale(.656)">"#);
            avatar::draw(&mut svg, &seat.player.to_string(), seat.agent_only);
            svg.push_str("</g>");
        }
        let label = short(name(seat, self.players), 18);
        let size = fitted(&label, 15, 118.0);
        text(&mut svg, -34, -6, size, PAPER, "start", &label);
        self.canvas
            .stamp(&svg, (w + 8.0, h + 12.0), near.at(0.0, PLATE_Y).alpha(dim))
    }

    /// The chance to win: a figure above the plate and a bar along its foot.
    fn chance(&mut self, shot: &Shot<'_>, t: u32, seat: usize, near: Near) -> Drawn {
        let start = match shot.beat {
            Beat::Intro | Beat::Outro | Beat::Award => return Ok(()),
            Beat::Deal => 1150,
            Beat::Street(true) if shot.frame.street == Street::River => {
                sweep_ms(shot) + SQUEEZE_MS + 250
            }
            Beat::Street(_) => sweep_ms(shot) + 480,
            _ => 0,
        };
        let p = ease(span(t, start, 420));
        let odds = |frame: &Frame<'_>, seat: usize| self.odds[frame.index][seat];
        let share = |seat| match (odds(&shot.before, seat), odds(&shot.frame, seat)) {
            (Some(from), Some(to)) => Some(mix(from, to, p)),
            (None, Some(to)) => Some(to),
            _ => None,
        };
        let best = (0..MAX_SEATS).filter_map(share).fold(0.0, f32::max);
        let Some(share) = share(seat) else {
            return Ok(());
        };
        let shown = if matches!(shot.beat, Beat::Deal) {
            p
        } else {
            1.0
        };
        let fill = if share >= best { WIN } else { PAPER };
        let place = near.at(LANE_X, -40.0).scale(0.6 + 0.4 * shown).alpha(shown);
        self.pill(&percent(share), 20, fill, 84.0, place)?;
        let width = PLATE.0 - 24.0;
        let bar = |fill: &str| {
            format!(
                r#"<rect x="{}" y="-2" width="{width}" height="4" rx="2" fill="{fill}"/>"#,
                -width / 2.0
            )
        };
        let foot = PLATE_Y + PLATE.1 / 2.0 + 7.0;
        self.canvas.stamp(
            &bar(INK),
            (width + 2.0, 6.0),
            near.at(0.0, foot).alpha(0.7 * shown),
        )?;
        let left = -width / 2.0 * (1.0 - share);
        self.canvas.stamp(
            &bar(fill),
            (width + 2.0, 6.0),
            near.at(left, foot).narrow(share).alpha(shown),
        )
    }

    /// Chips in front of a seat, on their way there or to the pot.
    fn bet(&mut self, shot: &Shot<'_>, t: u32, index: usize, before: u64, now: u64) -> Drawn {
        let near = self.near(index);
        let Near { x, y, .. } = near;
        let (cx, cy) = self.centre();
        let dx = x - cx;
        let side = dx.abs() > if self.portrait() { 128.0 } else { 310.0 };
        let spot = match (self.stage.layout, side) {
            (Layout::Portrait, true) => near.xy(0.0, 88.0),
            (Layout::Landscape, true) => near.xy(-dx.signum() * 134.0, 34.0),
            _ if y < cy => {
                // Beside the pot, never under it.
                let (spot, y) = near.xy(0.0, 88.0);
                let clear = 118.0 + 42.0 * self.zoom;
                let side = if dx > 1.0 { 1.0 } else { -1.0 };
                (cx + side * (spot - cx).abs().max(clear), y)
            }
            _ => near.xy(44.0, -82.0),
        };
        let pot = self.pot_at();
        let (value, place) = match shot.beat {
            Beat::Action(_) if now != before => {
                let p = ease(span(t, 0, 320));
                let from = if before == 0 { (x, y + 20.0) } else { spot };
                (now, at(mix(from.0, spot.0, p), mix(from.1, spot.1, p)))
            }
            Beat::Street(_) if before > 0 => {
                let p = span(t, 0, SWEEP_MS);
                let p = p * p;
                let place = at(mix(spot.0, pot.0, p), mix(spot.1, pot.1, p));
                (before, place.alpha(4.0 - 4.0 * p))
            }
            Beat::AllIn | Beat::Award if before > 0 && now == 0 => {
                let p = span(t, 0, SWEEP_MS);
                let place = at(mix(spot.0, pot.0, p * p), mix(spot.1, pot.1, p * p));
                (before, place.alpha(4.0 - 4.0 * p))
            }
            _ => (now, at(spot.0, spot.1)),
        };
        if value == 0 {
            return Ok(());
        }
        let label = amount(value);
        let width = measure(&label, 17) + 42.0;
        let mut svg = format!(
            r##"<rect x="{}" y="-14" width="{width}" height="28" rx="14" fill="{INK}" opacity=".88"/>"##,
            -width / 2.0
        );
        svg.push_str(&chip(-width / 2.0 + 15.0, 0.0, 9.0, self.style.chip));
        text(
            &mut svg,
            (-width / 2.0 + 29.0) as i32,
            6,
            17,
            PAPER,
            "start",
            &label,
        );
        self.canvas.stamp(&svg, (width + 2.0, 30.0), place)
    }

    fn pot(&mut self, shot: &Shot<'_>, t: u32) -> Drawn {
        let (value, alpha) = match shot.beat {
            Beat::Intro | Beat::Outro => return Ok(()),
            Beat::Award => (self.hand.summary.pot, 1.0 - span(t, AWARD_MS, 160)),
            Beat::Action(_) => (
                count(shot.before.pot, shot.frame.pot, ease(span(t, 120, 320))),
                1.0,
            ),
            _ => (shot.frame.pot, 1.0),
        };
        if value == 0 {
            return Ok(());
        }
        let (x, y) = self.pot_at();
        let pulse = match shot.beat {
            Beat::Action(action) if action.amount > 0 => {
                1.0 + 0.09 * (span(t, 160, 300) * PI).sin()
            }
            _ => 1.0,
        };
        let label = format!("{} {}", self.lang.pot, amount(value));
        let accent = self.style.accent;
        self.pill(
            &label,
            23,
            accent,
            300.0,
            at(x, y).scale(pulse).alpha(alpha),
        )
    }

    /// A red edge that breathes while a whole stack is at stake.
    fn tension(&mut self, shot: &Shot<'_>, t: u32) -> Drawn {
        let strength = match shot.beat {
            Beat::AllIn => ease(span(t, 0, 250)),
            Beat::Street(true) => 1.0,
            Beat::Action(action) => {
                let all_in = shot.frame.seats[action.seat].is_some_and(|seat| seat.all_in);
                if !all_in || t >= 700 {
                    return Ok(());
                }
                (span(t, 0, 700) * PI).sin()
            }
            _ => return Ok(()),
        };
        let (w, h) = (self.stage.size.0 as f32, self.stage.size.1 as f32);
        let svg = format!(
            r##"<radialGradient id="edge" cx="50%" cy="50%" r="72%"><stop offset=".62" stop-color="#e5203a" stop-opacity="0"/><stop offset="1" stop-color="#e5203a" stop-opacity=".46"/></radialGradient><rect x="{}" y="{}" width="{w}" height="{h}" fill="url(#edge)"/>"##,
            -w / 2.0,
            -h / 2.0
        );
        let breath = 0.72 + 0.28 * (t as f32 / 620.0 * TAU).sin();
        self.canvas
            .stamp(&svg, (w, h), at(w / 2.0, h / 2.0).alpha(strength * breath))
    }

    fn all_in(&mut self, t: u32) -> Drawn {
        let leave = 1.0 - span(t, 1550, 300);
        let (x, y) = self.centre();
        let grow = 2.4 - 1.4 * ease(span(t, 0, 260));
        let label = self.lang.action(LoggedKind::AllIn).to_uppercase();
        let place = at(x, y)
            .scale(grow)
            .turn(-4.0)
            .alpha(leave.min(span(t, 0, 160)));
        self.pill(&label, 64, "#e5203a", 420.0, place)
    }

    fn award(&mut self, t: u32) -> Drawn {
        let mut winners: Vec<(usize, u64)> = Vec::new();
        for winner in self.hand.pots.iter().flat_map(|pot| &pot.winners) {
            if !winners.iter().any(|(seat, _)| *seat == winner.seat) {
                winners.push((winner.seat, self.won(winner.seat)));
            }
        }
        winners.sort_by_key(|&(_, won)| std::cmp::Reverse(won));
        let (px, py) = self.pot_at();
        let blind = self.hand.summary.big_blind.max(1);
        for &(seat, won) in &winners {
            let Some(place) = self.places.iter().find(|place| place.seat.seat == seat) else {
                continue;
            };
            let (x, y) = (place.x, place.y + PLATE_Y);
            // A handful of chips, one after another.
            for i in 0..9_u32 {
                let p = span(t, AWARD_MS + i * 45, 460);
                if p <= 0.0 || p >= 1.0 {
                    continue;
                }
                let q = p * p * (3.0 - 2.0 * p);
                let bow = (p * PI).sin() * (i as f32 - 4.0) * 7.0;
                let svg = chip(0.0, 0.0, 12.0, self.style.chip);
                self.canvas.stamp(
                    &svg,
                    (28.0, 28.0),
                    at(mix(px, x, q) + bow, mix(py, y, q) - bow.abs()).turn(p * 220.0),
                )?;
            }
            self.confetti(x, y, t, (won / blind).clamp(12, 110) as u32)?;
        }
        let Some(&(seat, _)) = winners.first() else {
            return Ok(());
        };
        let made = self
            .hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .find(|winner| winner.seat == seat)
            .and_then(|winner| winner.best)
            .map(|best| self.lang.made(best));
        let who = winners
            .iter()
            .filter_map(|(seat, _)| self.places.iter().find(|p| p.seat.seat == *seat))
            .map(|place| short(name(place.seat, self.players), 18))
            .collect::<Vec<_>>()
            .join(" + ");
        let (x, y) = self.centre();
        let y = y + self.stage.board_card as f32 * 0.7;
        let limit = if self.portrait() { 340.0 } else { 560.0 };
        let start = 350;
        let p = span(t, start, 320);
        if p <= 0.0 {
            return Ok(());
        }
        match made {
            // A phone has room for the name under its hand.
            Some(made) if self.portrait() => {
                self.pill(&made, 30, WIN, limit, at(x, y + 38.0).scale(pop(p)))?;
                self.label(&who, 24, PAPER, limit, at(x, y + 82.0).alpha(p))
            }
            Some(made) => {
                let line = format!("{who} · {made}");
                self.pill(&line, 26, WIN, limit, at(x, y + 29.0).scale(pop(p)))
            }
            None => self.pill(&who, 28, WIN, limit, at(x, y + 31.0).scale(pop(p))),
        }
    }

    fn confetti(&mut self, x: f32, y: f32, t: u32, pieces: u32) -> Drawn {
        let start = AWARD_MS + 420;
        let age = t.saturating_sub(start) as f32 / 1000.0;
        if t < start || age > 2.6 {
            return Ok(());
        }
        let colors = [self.style.accent, WIN, self.style.chip, PAPER].map(escape);
        for i in 0..pieces {
            // Fixed, even scatter: the same hand always gives the same video.
            let seed = i as f32 * 0.618_034;
            let angle = seed.fract() * TAU;
            let speed = 130.0 + 260.0 * (i as f32 * 0.381_966).fract();
            let (dx, dy) = (angle.cos() * speed, angle.sin() * speed - 190.0);
            let place = at(x + dx * age, y + dy * age + 210.0 * age * age)
                .turn(age * 540.0 * (seed.fract() - 0.5) + seed * 90.0)
                .narrow((age * 6.0 + seed).cos())
                .alpha((2.6 - age) / 0.8);
            let color = &colors[i as usize % colors.len()];
            let svg = format!(r#"<rect x="-5" y="-3" width="10" height="6" fill="{color}"/>"#);
            self.canvas.stamp(&svg, (12.0, 8.0), place)?;
        }
        Ok(())
    }

    /// The hands that decide the pot: every one that reached the end, or the
    /// last to give up against the one that did not.
    fn rivals(&self) -> Vec<usize> {
        let mut out: Vec<usize> = self
            .hand
            .actions
            .iter()
            .filter(|action| action.kind == LoggedKind::Fold)
            .map(|action| action.seat)
            .collect();
        let mut rivals: Vec<_> = (0..self.places.len())
            .filter(|&i| !out.contains(&self.places[i].seat.seat))
            .collect();
        if rivals.len() < 2 {
            let last = out.pop();
            rivals.extend(
                self.places
                    .iter()
                    .position(|place| Some(place.seat.seat) == last),
            );
        }
        rivals.sort_by_key(|&i| self.places[i].seat.seat);
        rivals.truncate(4);
        rivals
    }

    /// The question of the video, readable from its very first frame.
    fn intro(&mut self, t: u32) -> Drawn {
        let leave = 1.0 - ease(span(t, super::INTRO_MS - 350, 350));
        self.canvas.wash([10, 11, 16], 0.78 * leave);
        let push = 1.0 + 0.05 * t as f32 / super::INTRO_MS as f32;
        let (cx, _) = self.centre();
        let cy = self.stage.size.1 as f32 / 2.0;
        let rivals = self.rivals();
        let portrait = self.portrait();
        // Two to a row on a phone, one row on a wide screen.
        let columns = if portrait { 2 } else { rivals.len().max(1) };
        let cell = if portrait { 320.0 } else { 290.0 };
        let rows = rivals.len().div_ceil(columns).max(1);
        let row = 250.0;
        let zoom = |x: f32, y: f32| at(cx + (x - cx) * push, cy + (y - cy) * push).scale(push);
        let title = cy - row * rows as f32 / 2.0 - 58.0;
        let accent = self.style.accent;
        let limit = self.stage.size.0 as f32 - 90.0;
        let question = &self.lang.words().who_wins;
        self.label(
            question,
            if portrait { 72 } else { 78 },
            PAPER,
            limit,
            zoom(cx, title).alpha(leave),
        )?;
        for (n, &i) in rivals.iter().enumerate() {
            let in_row = (rivals.len() - n / columns * columns).min(columns) as f32;
            let x = cx + ((n % columns) as f32 - (in_row - 1.0) / 2.0) * cell;
            let y = cy + ((n / columns) as f32 - (rows as f32 - 1.0) / 2.0) * row;
            let seat = self.places[i].seat;
            for side in 0..2 {
                let lean = side as f32 * 2.0 - 1.0;
                let place = zoom(x + lean * 58.0, y - 18.0)
                    .turn(lean * 5.0)
                    .alpha(leave);
                self.card(seat.cards.map(|cards| cards[side]), 112, false, place)?;
            }
            let label = short(name(seat, self.players), 18);
            self.pill(
                &label,
                24,
                PAPER,
                cell - 20.0,
                zoom(x, y + 92.0).alpha(leave),
            )?;
        }
        let pot = format!("{} {}", self.lang.pot, amount(self.hand.summary.pot));
        let beat = 1.0 + 0.05 * (t as f32 / 520.0 * TAU).sin();
        let foot = cy + row * rows as f32 / 2.0 + 40.0;
        self.pill(
            &pot,
            40,
            accent,
            limit,
            zoom(cx, foot).scale(beat).alpha(leave),
        )
    }

    /// Where to play, large enough to type from a phone.
    fn outro(&mut self, t: u32) -> Drawn {
        let p = ease(span(t, 0, 420));
        self.canvas.wash([10, 11, 16], 0.86 * p);
        let (cx, _) = self.centre();
        let cy = self.stage.size.1 as f32 / 2.0;
        let limit = self.stage.size.0 as f32 - 90.0;
        let rise = 26.0 * (1.0 - p);
        self.canvas.stamp(
            r##"<use href="#brand" xlink:href="#brand" transform="translate(-72 -72) scale(2.25)"/>"##,
            (152.0, 152.0),
            at(cx, cy - 120.0 + rise).scale(0.8 + 0.2 * pop(span(t, 60, 420))).alpha(p),
        )?;
        let room = self.style.room;
        self.label(room, 58, PAPER, limit, at(cx, cy + 12.0 + rise).alpha(p))?;
        if let Some(link) = self.style.link() {
            let p = span(t, 260, 360);
            let accent = self.style.accent;
            let beat = 1.0 + 0.03 * (t as f32 / 700.0 * TAU).sin();
            self.pill(
                &link,
                46,
                accent,
                limit,
                at(cx, cy + 104.0).scale(pop(p) * beat).alpha(p * 3.0),
            )?;
        }
        Ok(())
    }

    fn caption(&mut self, caption: Caption<'_>) -> Drawn {
        let (width, height) = (self.stage.size.0 as f32, self.stage.size.1 as f32);
        let (columns, rows) = if self.portrait() { (46, 4) } else { (84, 2) };
        let lines = caption_lines(caption.text, columns, rows);
        let box_w = width - 48.0;
        let box_h = 40.0 + 28.0 * lines.len() as f32;
        let (left, top) = (-box_w / 2.0, -box_h / 2.0);
        let speaker = self
            .places
            .iter()
            .find(|place| place.seat.seat == caption.seat)
            .map_or("", |place| name(place.seat, self.players));
        let accent = escape(self.style.accent);
        let mut svg = format!(
            r##"<rect x="{left}" y="{top}" width="{box_w}" height="{box_h}" rx="14" fill="{INK}" opacity=".94"/><rect x="{left}" y="{top}" width="7" height="{box_h}" rx="3" fill="{accent}"/>"##
        );
        let (left, top) = (left as i32 + 24, top as i32);
        text(
            &mut svg,
            left,
            top + 25,
            16,
            self.style.accent,
            "start",
            &short(speaker, 40),
        );
        for (i, line) in lines.iter().enumerate() {
            text(
                &mut svg,
                left,
                top + 52 + 28 * i as i32,
                22,
                PAPER,
                "start",
                line,
            );
        }
        let foot = if self.portrait() { 60.0 } else { 14.0 };
        self.canvas.stamp(
            &svg,
            (box_w, box_h),
            at(width / 2.0, height - foot - box_h / 2.0),
        )
    }
}

/// What never changes: the table, the room and where to find it.
fn still(hand: &HandDetail, lang: Language, style: HandStyle<'_>, stage: Stage) -> String {
    let (width, height) = stage.size;
    let (right, foot) = (width as i32 - 30, height as i32 - 24);
    let summary = &hand.summary;
    let mut svg = format!(
        r#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="{width}" height="{height}" viewBox="0 0 {width} {height}">"#
    );
    background(&mut svg, style, stage);
    svg.push_str(r#"<g font-family="Manrope, sans-serif">"#);
    felt_brand(&mut svg, stage, style, lang, Middle::Board);
    let card = stage.board_card;
    let (step, height) = (card + card / 8, card * 90 / 64);
    for i in -2..=2 {
        let (x, y) = (stage.cx + step * i - card / 2, stage.cy - height / 2);
        svg.push_str(&format!(
            r##"<rect x="{x}" y="{y}" width="{card}" height="{height}" rx="8" fill="none" stroke="{PAPER}" stroke-opacity=".2" stroke-dasharray="4 3"/>"##
        ));
    }
    svg.push_str(
        r##"<use href="#brand" xlink:href="#brand" transform="translate(26 14) scale(.625)"/>"##,
    );
    let ink = style.foreground;
    let room = short(style.room, 25);
    text(&mut svg, 78, 42, 22, ink, "start", &room);
    let number = lang.hand(summary.hand_number);
    text(&mut svg, right, 42, 18, ink, "end", &number);
    let stakes = format!(
        "{}/{} {}",
        amount(summary.small_blind),
        amount(summary.big_blind),
        short(&summary.asset, 12)
    );
    text(&mut svg, 30, foot, 18, ink, "start", &stakes);
    if let Some(link) = style.link() {
        let size = fitted(&link, 28, width as f32 * 0.62);
        text(&mut svg, right, foot, size, ink, "end", &link);
    }
    svg.push_str("</g></svg>");
    svg
}

/// The time bets take to reach the pot before this street is dealt.
fn sweep_ms(shot: &Shot<'_>) -> u32 {
    let bets = shot.before.seats.iter().flatten().any(|seat| seat.bet > 0);
    if bets { SWEEP_MS } else { 0 }
}

fn percent(share: f32) -> String {
    let percent = share * 100.0;
    // An outsider is not dead, and a favourite has not won.
    if percent > 0.0 && percent < 1.0 {
        "<1%".into()
    } else if percent > 99.0 && percent < 100.0 {
        "99%".into()
    } else {
        format!("{percent:.0}%")
    }
}

fn action_fill(kind: LoggedKind, all_in: bool) -> &'static str {
    match kind {
        LoggedKind::Fold => "#8c8f98",
        _ if all_in => "#e5203a",
        LoggedKind::AllIn => "#e5203a",
        LoggedKind::Bet | LoggedKind::Raise => "#ffb02e",
        LoggedKind::Call => "#5cc8ff",
        LoggedKind::Check => "#cfd6e4",
        LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => PAPER,
    }
}

fn chip(x: f32, y: f32, r: f32, color: &str) -> String {
    let color = escape(color);
    let ring = r * 0.74;
    let dash = ring * TAU / 12.0;
    format!(
        r##"<circle cx="{x}" cy="{y}" r="{r}" fill="{color}" stroke="{INK}" stroke-opacity=".5"/><circle cx="{x}" cy="{y}" r="{ring:.2}" fill="none" stroke="{PAPER}" stroke-width="{:.2}" stroke-dasharray="{dash:.2}"/><circle cx="{x}" cy="{y}" r="{:.2}" fill="{color}" stroke="{PAPER}" stroke-width=".8"/>"##,
        r * 0.34,
        r * 0.48,
    )
}

/// Roughly how wide a line of the bundled bold is.
fn measure(value: &str, size: u32) -> f32 {
    let ems: f32 = value
        .chars()
        .map(|c| match c {
            '\u{0300}'..='\u{036f}' | '\u{093c}'..='\u{094d}' | '\u{09bc}'..='\u{09cd}' => 0.0,
            '\u{1100}'.. => 1.0,
            'i' | 'l' | 'j' | 'I' | '.' | ',' | ':' | '\'' | '!' | '|' | ' ' => 0.32,
            'm' | 'w' | 'M' | 'W' | '%' | '@' => 0.92,
            c if c.is_uppercase() => 0.72,
            _ => 0.61,
        })
        .sum();
    ems * size as f32
}

/// The largest size up to `size` at which `value` fits `width`.
fn fitted(value: &str, size: u32, width: f32) -> u32 {
    let needed = measure(value, 100) / 100.0;
    size.min((width / needed.max(0.1)) as u32).max(8)
}

#[cfg(test)]
mod tests {
    use super::{
        super::{Note, Side, script},
        *,
    };

    fn hand() -> HandDetail {
        let id = |n: u32| format!("00000000-0000-4000-8000-{n:012}");
        let (a, b) = (id(1), id(2));
        let action = |seat: usize, kind: &str, amount: u64, to: u64, pot: u64| {
            serde_json::json!({
                "street":"preflop","seat":seat,"player":id(seat as u32 + 1),"type":kind,
                "amount":amount,"to":to,"pot":pot,"at":1_700_000_000_000_u64 + pot * 1000
            })
        };
        // Aces against kings of the same suits, all in before the flop.
        serde_json::from_value(serde_json::json!({
            "id":id(9),"hand_number":7,"asset":"play","small_blind":1,"big_blind":2,"ante":0,
            "started_at":1,"ended_at":2,
            "players":[{"player":a,"name":"Ann","seat":0},{"player":b,"name":"Bob","seat":1}],
            "board":[0,18,35,9,46],"pot":100,"winners":[{"player":a,"name":"Ann","amount":100}],
            "button":0,"seats":[
                {"seat":0,"player":a,"name":"Ann","stack":50,"cards":[51,38],"shown":true},
                {"seat":1,"player":b,"name":"Bob","stack":50,"cards":[50,37],"shown":true}
            ],
            "actions":[
                action(0,"small_blind",1,1,1),action(1,"big_blind",2,2,3),
                action(0,"all_in",49,50,52),action(1,"call",48,50,100)
            ],
            "streets":{"flop":[0,18,35],"turn":[9],"river":[46]},
            "pots":[{"amount":100,"winners":[
                {"seat":0,"player":a,"amount":100,"hand":"pair","best":[51,38,46,9,35]}
            ]}],
            "rake":0,"reveal":"partial"
        }))
        .unwrap()
    }

    #[test]
    fn the_viewer_sees_the_cards_and_the_odds_from_the_start() {
        let hand = hand();
        hand.validate_for_replay().unwrap();
        let nets = [0, 1].map(|seat| hand.net(hand.seats[seat].player));
        assert_eq!(nets, [Some(50), Some(-50)]);
        let odds = odds::of(&hand);
        let [Some(aces), Some(kings)] = [odds[0][0], odds[0][1]] else {
            panic!("the odds are known before the first bet")
        };
        assert!(aces > 0.8 && (aces + kings - 1.0).abs() < 1e-6);
        assert!(odds.last().unwrap().iter().all(Option::is_none));
    }

    #[test]
    fn every_moment_of_the_script_can_be_drawn() {
        let hand = hand();
        let mut noted = false;
        let shots = script(&hand, |index, side| {
            if (index, side) != (2, Side::Before) {
                return Vec::new();
            }
            noted = true;
            vec![Note {
                caption: Caption {
                    text: "Aces. No reason to wait.",
                    seat: 0,
                },
                hold_ms: 900,
            }]
        });
        assert!(noted);
        let sounds: Vec<_> = shots
            .iter()
            .flat_map(|shot| shot.cues.iter().map(|cue| cue.sound))
            .collect();
        assert_eq!(
            sounds,
            [
                "shuffle",
                "hole",
                "blind",
                "blind",
                "all-in",
                "all-in",
                "runout",
                "pot-sweep",
                "flop",
                "turn",
                "river",
                "showdown",
                "pot-sweep",
                "win-big",
            ]
        );
        let players = Default::default();
        for layout in [Layout::Landscape, Layout::Portrait] {
            let style = HandStyle::default().with_layout(layout);
            let mut broadcast =
                Broadcast::new(&hand, Language::parse("fa"), style, &players).unwrap();
            let (width, height) = broadcast.size();
            assert_eq!(width.max(height), 1920);
            assert_eq!(width.min(height), 1080);
            // Every kind of shot is laid out the same way in both formats.
            let step = if matches!(layout, Layout::Portrait) {
                4
            } else {
                1
            };
            for shot in shots.iter().step_by(step) {
                assert!(shot.cues.iter().all(|cue| cue.at_ms < shot.duration_ms));
                let frame = broadcast.frame(shot, shot.duration_ms / 2).unwrap();
                // The encoder ignores the alpha channel.
                assert!(frame.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
            }
        }
    }

    #[test]
    fn close_odds_are_never_rounded_to_certainty() {
        assert_eq!(percent(0.0), "0%");
        assert_eq!(percent(0.004), "<1%");
        assert_eq!(percent(0.996), "99%");
        assert_eq!(percent(1.0), "100%");
    }
}
