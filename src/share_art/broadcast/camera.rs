//! A camera over the table: where it looks, how it gets there and what it sees.
//!
//! The cloth is the plane `z = 0` with its origin at the centre of the table,
//! `x` to the right, `y` towards the viewer and `z` up, in the units of the view.

use std::f32::consts::TAU;

use super::super::Layout;

pub(super) type Point = [f32; 3];

/// The camera path is computed ahead in steps this long.
const STEP_MS: u32 = 5;

/// A framing. Angles are in degrees.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) struct Pose {
    /// The point of the cloth it looks at.
    pub(super) at: (f32, f32),
    /// Where that point appears, from the middle of the picture.
    pub(super) frame: (f32, f32),
    pub(super) zoom: f32,
    /// 0 looks straight down.
    pub(super) pitch: f32,
    /// How far it walked around the table.
    pub(super) yaw: f32,
    pub(super) roll: f32,
}

impl Pose {
    /// Zoom moves in ratios, so that going in and out feel the same.
    fn to_array(self) -> [f32; 8] {
        let Self {
            at,
            frame,
            zoom,
            pitch,
            yaw,
            roll,
        } = self;
        [at.0, at.1, frame.0, frame.1, zoom.ln(), pitch, yaw, roll]
    }

    fn from_array([x, y, u, v, zoom, pitch, yaw, roll]: [f32; 8]) -> Self {
        Self {
            at: (x, y),
            frame: (u, v),
            zoom: zoom.exp(),
            pitch,
            yaw,
            roll,
        }
    }

    pub(super) fn closer(self, by: f32) -> Self {
        Self {
            zoom: self.zoom * by,
            ..self
        }
    }
}

/// How the camera travels to a pose.
#[derive(Clone, Copy)]
pub(super) enum Pace {
    Cut,
    /// The larger, the sooner it arrives: about `4.7 / speed` seconds.
    Glide(f32),
}

/// From `at_ms` on, the camera heads for `pose`.
#[derive(Clone, Copy)]
pub(super) struct Key {
    pub(super) at_ms: u32,
    pub(super) pose: Pose,
    pub(super) pace: Pace,
}

/// A blow that shakes the camera.
#[derive(Clone, Copy)]
pub(super) struct Jolt {
    pub(super) at_ms: u32,
    pub(super) force: f32,
}

/// Every position of the camera, known before the first frame is drawn.
pub(super) struct Path {
    poses: Vec<Pose>,
    jolts: Vec<Jolt>,
}

impl Path {
    /// Follows `keys`, which are in order, as a critically damped spring: the
    /// camera never stops or turns abruptly, whenever the next key comes.
    pub(super) fn new(keys: &[Key], jolts: Vec<Jolt>, duration_ms: u32) -> Self {
        let mut keys = keys.iter().peekable();
        let first = keys.peek().expect("a film has a first pose").pose;
        let mut place = first.to_array();
        let mut speed = [0.0_f32; 8];
        let (mut goal, mut pull) = (place, 1.0);
        let dt = STEP_MS as f32 / 1000.0;
        let poses = (0..=duration_ms / STEP_MS)
            .map(|step| {
                while let Some(key) = keys.next_if(|key| key.at_ms <= step * STEP_MS) {
                    goal = key.pose.to_array();
                    match key.pace {
                        Pace::Cut => (place, speed) = (goal, [0.0; 8]),
                        Pace::Glide(by) => pull = by,
                    }
                }
                let fade = (-pull * dt).exp();
                for ((place, speed), goal) in place.iter_mut().zip(&mut speed).zip(goal) {
                    let away = *place - goal;
                    let push = (*speed + pull * away) * dt;
                    *speed = (*speed - pull * push) * fade;
                    *place = goal + (away + push) * fade;
                }
                Pose::from_array(place)
            })
            .collect();
        Self { poses, jolts }
    }

    /// The pose at a moment of the film, with the sway of a live operator.
    pub(super) fn at(&self, now_ms: u32) -> Pose {
        let last = self.poses.len() - 1;
        let mut pose = self.poses[((now_ms / STEP_MS) as usize).min(last)];
        let wave = |period: f32| (now_ms as f32 / period * TAU).sin();
        pose.yaw += 1.3 * wave(9100.0);
        pose.pitch += 0.7 * wave(7300.0);
        pose.roll += 0.25 * wave(11_300.0);
        pose.zoom *= 1.0 + 0.006 * wave(6100.0);
        for jolt in &self.jolts {
            let Some(age) = now_ms.checked_sub(jolt.at_ms).filter(|&age| age < 900) else {
                continue;
            };
            let force = jolt.force * (-6.0 * age as f32 / 1000.0).exp();
            pose.frame.0 += force * (age as f32 / 61.0 * TAU).sin();
            pose.frame.1 += force * (age as f32 / 47.0 * TAU).cos();
            pose.roll += force * 0.05 * (age as f32 / 83.0 * TAU).sin();
        }
        pose
    }
}

/// Where a point appears in the picture, and how large things are there.
#[derive(Clone, Copy)]
pub(super) struct Spot {
    pub(super) x: f32,
    pub(super) y: f32,
    pub(super) scale: f32,
}

/// Maps a plane to the picture: `[x·w, y·w, w]` for `(u, v, 1)`.
pub(super) type Homography = [[f32; 3]; 3];

/// A pose ready to project.
#[derive(Clone, Copy)]
pub(super) struct Lens {
    /// Of the point it looks at.
    middle: (f32, f32),
    target: Point,
    right: Point,
    down: Point,
    forward: Point,
    distance: f32,
    zoom: f32,
    pub(super) roll: f32,
}

impl Lens {
    pub(super) fn new(pose: Pose, layout: Layout, (width, height): (f32, f32)) -> Self {
        let (yaw_sin, yaw_cos) = pose.yaw.to_radians().sin_cos();
        let (sin, cos) = pose.pitch.to_radians().sin_cos();
        Self {
            middle: (width / 2.0 + pose.frame.0, height / 2.0 + pose.frame.1),
            target: [pose.at.0, pose.at.1, 0.0],
            right: [yaw_cos, yaw_sin, 0.0],
            down: [-yaw_sin * cos, yaw_cos * cos, -sin],
            forward: [yaw_sin * sin, -yaw_cos * sin, -cos],
            // A tall table needs a longer lens for the same depth.
            distance: match layout {
                Layout::Landscape => 1300.0,
                Layout::Portrait => 1900.0,
            },
            zoom: pose.zoom,
            roll: pose.roll,
        }
    }

    /// Looks straight at the picture itself, whose centre is the origin.
    pub(super) fn flat(layout: Layout, size: (f32, f32)) -> Self {
        let pose = Pose {
            at: (0.0, 0.0),
            frame: (0.0, 0.0),
            zoom: 1.0,
            pitch: 0.0,
            yaw: 0.0,
            roll: 0.0,
        };
        Self::new(pose, layout, size)
    }

    pub(super) fn right(&self) -> Point {
        self.right
    }

    pub(super) fn down(&self) -> Point {
        self.down
    }

    pub(super) fn project(&self, point: Point) -> Spot {
        let [x, y, w] = self.column(sub(point, self.target), self.distance);
        Spot {
            x: x / w,
            y: y / w,
            scale: self.zoom * self.distance / w,
        }
    }

    /// The plane `origin + u·across + v·along` as seen from here.
    pub(super) fn plane(&self, origin: Point, across: Point, along: Point) -> Homography {
        let columns = [
            self.column(across, 0.0),
            self.column(along, 0.0),
            self.column(sub(origin, self.target), self.distance),
        ];
        std::array::from_fn(|row| columns.map(|column| column[row]))
    }

    fn column(&self, v: Point, away: f32) -> [f32; 3] {
        let (sin, cos) = self.roll.to_radians().sin_cos();
        let (x, y) = (dot(v, self.right), dot(v, self.down));
        let w = away + dot(v, self.forward);
        let reach = self.zoom * self.distance;
        [
            (x * cos - y * sin) * reach + self.middle.0 * w,
            (x * sin + y * cos) * reach + self.middle.1 * w,
            w,
        ]
    }
}

pub(super) fn add(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] + b[i])
}

fn sub(a: Point, b: Point) -> Point {
    std::array::from_fn(|i| a[i] - b[i])
}

pub(super) fn times(a: Point, by: f32) -> Point {
    a.map(|v| v * by)
}

fn dot(a: Point, b: Point) -> f32 {
    a.iter().zip(b).map(|(a, b)| a * b).sum()
}

pub(super) fn cross(a: Point, b: Point) -> Point {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

pub(super) fn unit(a: Point) -> Point {
    times(a, 1.0 / dot(a, a).sqrt().max(1e-6))
}

#[cfg(test)]
mod tests {
    use super::*;

    const WIDE: Pose = Pose {
        at: (0.0, 0.0),
        frame: (0.0, 0.0),
        zoom: 1.0,
        pitch: 40.0,
        yaw: 0.0,
        roll: 0.0,
    };

    #[test]
    fn what_is_closer_looks_larger_and_the_target_stays_in_the_middle() {
        let lens = Lens::new(WIDE, Layout::Landscape, (1200.0, 675.0));
        let middle = lens.project([0.0; 3]);
        assert_eq!((middle.x, middle.y, middle.scale), (600.0, 337.5, 1.0));
        let (near, far) = (
            lens.project([0.0, 200.0, 0.0]),
            lens.project([0.0, -200.0, 0.0]),
        );
        assert!(near.y > middle.y && middle.y > far.y);
        assert!(near.scale > 1.0 && 1.0 > far.scale);
        // What rises from the cloth goes up in the picture.
        assert!(lens.project([0.0, 0.0, 50.0]).y < middle.y);
    }

    #[test]
    fn a_plane_and_its_points_agree() {
        let pose = Pose {
            yaw: 12.0,
            roll: 3.0,
            at: (30.0, -20.0),
            ..WIDE
        };
        let lens = Lens::new(pose, Layout::Portrait, (720.0, 1280.0));
        let origin = [10.0, 20.0, 5.0];
        let plane = lens.plane(origin, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]);
        let [x, y, w] = plane.map(|row| row[0] * 40.0 + row[1] * -70.0 + row[2]);
        let spot = lens.project([50.0, -50.0, 5.0]);
        assert!((x / w - spot.x).abs() < 0.01 && (y / w - spot.y).abs() < 0.01);
    }

    #[test]
    fn the_camera_arrives_without_a_jerk_and_cuts_at_once() {
        let close = WIDE.closer(2.0);
        let glide = |at_ms, pose, speed| Key {
            at_ms,
            pose,
            pace: Pace::Glide(speed),
        };
        let start = Key {
            at_ms: 0,
            pose: WIDE,
            pace: Pace::Cut,
        };
        let cut = Key {
            at_ms: 3000,
            ..start
        };
        // The second key interrupts the first in full motion.
        let keys = [start, glide(500, close, 5.0), glide(800, WIDE, 5.0), cut];
        let path = Path::new(&keys, Vec::new(), 4000);
        let zooms: Vec<f32> = path.poses.iter().map(|pose| pose.zoom).collect();
        assert_eq!(zooms[50], 1.0);
        let steps: Vec<f32> = zooms.windows(2).map(|pair| pair[1] - pair[0]).collect();
        assert!(
            steps
                .windows(2)
                .all(|pair| (pair[1] - pair[0]).abs() < 1e-3)
        );
        assert!(zooms.iter().all(|zoom| (0.99..2.0).contains(zoom)));
        assert_eq!(*zooms.last().unwrap(), 1.0);
    }
}
