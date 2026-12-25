//! Draws any moment of the film.

use super::{
    super::{
        Language, Layout, Presentation,
        table::{self, HandStyle},
    },
    Beat, STINGER_MS, Shot,
    camera::{Lens, Path, Point, Spot, add, cross, times, unit},
    canvas::{At, Canvas, Sheet, at, pixels},
    direct,
    lettering::{Drawing, mix, pill, span},
    odds::{self, Odds},
    set::{self, Set},
};
use crate::{history::HandDetail, poker::MAX_SEATS};

pub(super) type Drawn = Result<(), String>;

/// Cards are drawn once on a 64 by 90 grid and laid at any size.
const CARD: (f32, f32) = (64.0, 90.0);

/// Everything the frames have in common. It is shared by the [`Painter`]s that
/// draw them.
pub(crate) struct Broadcast<'a> {
    pub(super) hand: &'a HandDetail,
    pub(super) lang: Language,
    pub(super) style: HandStyle<'a>,
    pub(super) players: &'a [Presentation<'a>; MAX_SEATS],
    pub(super) shots: &'a [Shot<'a>],
    pub(super) set: Set<'a>,
    pub(super) odds: Vec<Odds>,
    path: Path,
    table: Sheet,
    floor: Sheet,
    scale: f32,
}

impl<'a> Broadcast<'a> {
    pub(crate) fn new(
        hand: &'a HandDetail,
        lang: Language,
        style: HandStyle<'a>,
        players: &'a [Presentation<'a>; MAX_SEATS],
        shots: &'a [Shot<'a>],
    ) -> Result<Self, String> {
        let set = Set::new(hand, style);
        let mut winners: Vec<_> = hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .map(|winner| winner.seat)
            .collect();
        winners.sort_unstable();
        winners.dedup();
        Ok(Self {
            hand,
            lang,
            style,
            players,
            shots,
            odds: odds::of(hand),
            path: direct::path(shots, &set, &winners),
            table: set::table(style, set.stage, lang)?,
            floor: set::floor(style)?,
            scale: match style.layout {
                Layout::Landscape => 1.6,
                Layout::Portrait => 1.5,
            },
            set,
        })
    }

    /// The size of a frame in pixels.
    pub(crate) fn size(&self) -> (u32, u32) {
        pixels(self.set.stage.size, self.scale)
    }

    pub(crate) fn painter(&self) -> Result<Painter<'_, 'a>, String> {
        self.painter_at(self.scale)
    }

    fn painter_at(&self, scale: f32) -> Result<Painter<'_, 'a>, String> {
        let flat = Lens::flat(self.style.layout, self.set.size());
        Ok(Painter {
            show: self,
            canvas: Canvas::new(self.set.stage.size, scale, table::defs(self.style))?,
            lens: flat,
            flat,
        })
    }

    pub(super) fn won(&self, seat: usize) -> u64 {
        self.hand
            .pots
            .iter()
            .flat_map(|pot| &pot.winners)
            .filter(|winner| winner.seat == seat)
            .fold(0, |sum, winner| sum.saturating_add(winner.amount))
    }
}

/// An instant of a shot.
#[derive(Clone, Copy)]
pub(super) struct Moment<'m> {
    pub(super) shot: &'m Shot<'m>,
    /// The shot before this one.
    pub(super) last: Option<&'m Shot<'m>>,
    /// Since the start of the shot.
    pub(super) t: u32,
    /// Since the start of the film.
    pub(super) now: u32,
}

impl Moment<'_> {
    /// Until the end of the shot.
    pub(super) fn left(&self) -> u32 {
        self.shot.duration_ms.saturating_sub(self.t)
    }

    /// A value that follows `of` smoothly from shot to shot.
    pub(super) fn blend(&self, of: impl Fn(&Shot<'_>) -> f32, length: u32) -> f32 {
        let from = self.last.map_or(0.0, &of);
        let p = super::lettering::smooth(span(self.t, 0, length));
        mix(from, of(self.shot), p)
    }

    /// 0 when the room's colors start to cover the picture, 0.5 at the cut and
    /// 1 when they are gone.
    pub(super) fn stinger(&self) -> Option<f32> {
        let p = match self.shot.beat {
            Beat::Intro | Beat::Award if self.left() < STINGER_MS => {
                0.5 - self.left() as f32 / STINGER_MS as f32 / 2.0
            }
            Beat::Deal | Beat::Outro if self.t < STINGER_MS => {
                0.5 + self.t as f32 / STINGER_MS as f32 / 2.0
            }
            _ => return None,
        };
        Some(p)
    }
}

/// How a card is held.
#[derive(Clone, Copy)]
pub(super) struct Lay {
    pub(super) centre: Point,
    pub(super) width: f32,
    /// From 0, flat on the cloth, to 1, facing the camera.
    pub(super) up: f32,
    /// Degrees around its middle, like a wheel.
    pub(super) turn: f32,
    /// Degrees around its long axis; 0 shows the face and 180 the back.
    pub(super) flip: f32,
    pub(super) alpha: f32,
}

/// One thread's share of the work: a frame buffer and its sprites.
pub(crate) struct Painter<'b, 'a> {
    pub(super) show: &'b Broadcast<'a>,
    pub(super) canvas: Canvas,
    /// The camera at this moment.
    pub(super) lens: Lens,
    /// Looks straight at the picture, for the graphics.
    pub(super) flat: Lens,
}

impl Painter<'_, '_> {
    /// The frame `now` ms into the film, as RGBA.
    pub(crate) fn frame(&mut self, now: u32) -> Result<&[u8], String> {
        let show = self.show;
        let index = show
            .shots
            .partition_point(|shot| shot.start_ms <= now)
            .saturating_sub(1);
        let shot = &show.shots[index];
        let moment = Moment {
            shot,
            last: index.checked_sub(1).map(|i| &show.shots[i]),
            t: now - shot.start_ms,
            now,
        };
        self.lens = Lens::new(show.path.at(now), show.style.layout, show.set.size());
        let ground = self.lens.plane([0.0; 3], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        self.canvas.spread(&show.table, ground);
        self.canvas.underlay(&show.floor, ground);
        self.cloth(&moment)?;
        self.seats(&moment)?;
        self.flying_chips(&moment)?;
        self.graphics(&moment)?;
        Ok(self.canvas.pixels())
    }

    pub(super) fn draw(&mut self, drawing: &Drawing, at: At) -> Drawn {
        self.canvas.stamp(&drawing.svg, drawing.size, at)
    }

    pub(super) fn pill(&mut self, value: &str, size: u32, fill: &str, limit: f32, at: At) -> Drawn {
        self.draw(&pill(value, size, fill, limit), at)
    }

    /// Something that stands on or above the table and faces the camera.
    pub(super) fn standing(&self, point: Point) -> (Spot, At) {
        let spot = self.lens.project(point);
        let place = at(spot.x, spot.y).scale(spot.scale).turn(self.lens.roll);
        (spot, place)
    }

    /// Draws a card in perspective; without a `value` both sides are its back.
    pub(super) fn card(&mut self, lens: Lens, value: Option<u8>, win: bool, lay: Lay) -> Drawn {
        let lean = |flat: Point, facing: Point| {
            unit(add(times(flat, 1.0 - lay.up), times(facing, lay.up)))
        };
        let across = lean([1.0, 0.0, 0.0], lens.right());
        let along = lean([0.0, 1.0, 0.0], lens.down());
        let (sin, cos) = lay.turn.to_radians().sin_cos();
        let (across, along) = (
            add(times(across, cos), times(along, sin)),
            add(times(along, cos), times(across, -sin)),
        );
        let (sin, cos) = lay.flip.to_radians().sin_cos();
        let across = add(times(across, cos), times(cross(across, along), sin));
        // The back is printed the right way round as well.
        let (shown, across) = if cos >= 0.0 {
            (value, across)
        } else {
            (None, times(across, -1.0))
        };
        let unit = lay.width / CARD.0;
        let plane = lens.plane(lay.centre, times(across, unit), times(along, unit));
        let mut svg = String::new();
        table::card(
            &mut svg,
            -CARD.0 as i32 / 2,
            -CARD.1 as i32 / 2,
            CARD.0 as i32,
            shown,
            self.show.style,
            win,
        );
        let seen = lens.project(lay.centre).scale * unit;
        let room = (CARD.0 + 20.0, CARD.1 + 20.0);
        self.canvas.lay(&svg, room, plane, seen, lay.alpha)
    }
}

#[cfg(test)]
mod tests {
    use super::{
        super::{Caption, Note, Side, script},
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
            .filter(|sound| *sound != "heartbeat")
            .collect();
        assert_eq!(
            sounds,
            [
                "impact",
                "whoosh",
                "shuffle",
                "hole",
                "blind",
                "blind",
                "speak",
                "all-in",
                "impact",
                "all-in",
                "impact",
                "runout",
                "impact",
                "pot-sweep",
                "flop",
                "turn",
                "deal",
                "riser",
                "river",
                "impact",
                "showdown",
                "pot-sweep",
                "win-big",
                "whoosh",
            ]
        );
        for pair in shots.windows(2) {
            assert_eq!(pair[0].end_ms(), pair[1].start_ms);
        }
        let players = Default::default();
        for layout in [Layout::Landscape, Layout::Portrait] {
            let style = HandStyle::default().with_layout(layout);
            let broadcast =
                Broadcast::new(&hand, Language::parse("fa"), style, &players, &shots).unwrap();
            let (width, height) = broadcast.size();
            assert_eq!(width.max(height), 1920);
            assert_eq!(width.min(height), 1080);
            let mut painter = broadcast.painter_at(0.2).unwrap();
            for shot in &shots {
                assert!(shot.cues.iter().all(|cue| cue.at_ms < shot.duration_ms));
                for part in 0..4 {
                    let now = shot.start_ms + shot.duration_ms * part / 4;
                    let frame = painter.frame(now).unwrap();
                    // The encoder ignores the alpha channel.
                    assert!(frame.as_chunks::<4>().0.iter().all(|pixel| pixel[3] == 255));
                }
            }
        }
    }
}
