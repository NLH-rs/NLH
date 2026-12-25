//! Sounds of the edit that no recording of the game has: camera moves, blows,
//! a heartbeat and the rise before a decisive card.

use std::f32::consts::TAU;

use crate::share_art::broadcast::RISER_MS;

use super::audio::SAMPLE_RATE;

/// The samples of an effect, or `None` when the name is a recording's.
pub(super) fn named(sound: &str) -> Option<Vec<f32>> {
    Some(match sound {
        "whoosh" => whoosh(),
        "impact" => impact(),
        "heartbeat" => heartbeat(),
        "riser" => riser(),
        "speak" => speak(),
        _ => return None,
    })
}

/// Samples of `length` ms; `wave` gets the time in seconds and the progress.
fn render(length: u32, mut wave: impl FnMut(f32, f32) -> f32) -> Vec<f32> {
    let count = length * SAMPLE_RATE / 1000;
    (0..count)
        .map(|i| wave(i as f32 / SAMPLE_RATE as f32, i as f32 / count as f32))
        .collect()
}

/// White noise that is the same in every video.
fn noise() -> impl FnMut() -> f32 {
    let mut bits = 0x9e37_79b9_u32;
    move || {
        bits ^= bits << 13;
        bits ^= bits >> 17;
        bits ^= bits << 5;
        bits as f32 / u32::MAX as f32 * 2.0 - 1.0
    }
}

/// A two-pole band-pass filter whose centre may move with every sample.
fn band(resonance: f32) -> impl FnMut(f32, f32) -> f32 {
    let (mut low, mut mid) = (0.0_f32, 0.0_f32);
    move |input, hertz| {
        let step = 2.0 * (TAU / 2.0 * hertz / SAMPLE_RATE as f32).sin();
        low += step * mid;
        mid += step * (input - low - mid / resonance);
        mid
    }
}

/// The phase of a tone that glides, one sample at a time.
fn tone() -> impl FnMut(f32) -> f32 {
    let mut phase = 0.0_f32;
    move |hertz| {
        phase = (phase + hertz / SAMPLE_RATE as f32).fract();
        (phase * TAU).sin()
    }
}

fn whoosh() -> Vec<f32> {
    let (mut noise, mut band) = (noise(), band(1.6));
    render(620, |_, p| {
        let swell = (p * TAU / 2.0).sin().powi(2);
        band(noise(), 350.0 + 2600.0 * swell) * swell * 0.34
    })
}

fn impact() -> Vec<f32> {
    let (mut noise, mut band, mut tone) = (noise(), band(0.9), tone());
    render(900, |t, p| {
        let body = tone(42.0 + 85.0 * (-22.0 * t).exp()) * (-5.0 * t).exp();
        let crack = band(noise(), 900.0) * (-38.0 * t).exp();
        (body * 0.75 + crack * 0.4) * (t * 700.0).min(1.0) * (1.0 - p)
    })
}

fn heartbeat() -> Vec<f32> {
    let mut tone = tone();
    render(520, |t, p| {
        let thump = |from: f32| {
            let t = t - from;
            if t < 0.0 {
                return 0.0;
            }
            (t * 160.0).min(1.0) * (-17.0 * t).exp()
        };
        let beat = thump(0.0) + 0.7 * thump(0.2);
        tone(58.0) * beat * 0.7 * (1.0 - p)
    })
}

fn riser() -> Vec<f32> {
    let (mut noise, mut band, mut tone) = (noise(), band(3.0), tone());
    render(RISER_MS, |_, p| {
        let air = band(noise(), 300.0 * 12.0_f32.powf(p)) * 0.16;
        let pitch = tone(110.0 * 4.0_f32.powf(p)) * 0.09;
        // It breaks off just before the card is seen.
        (air + pitch) * p * p * ((1.0 - p) * 30.0).min(1.0)
    })
}

fn speak() -> Vec<f32> {
    let mut tone = tone();
    render(170, |t, p| {
        tone(420.0 + 380.0 * p) * (t * 300.0).min(1.0) * (-16.0 * t).exp() * (1.0 - p) * 0.3
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn effects_are_audible_never_clip_and_fade_out() {
        for name in ["whoosh", "impact", "heartbeat", "riser", "speak"] {
            let samples = named(name).unwrap();
            let peak = samples.iter().fold(0.0_f32, |peak, s| peak.max(s.abs()));
            assert!((0.05..=1.0).contains(&peak), "{name}: {peak}");
            assert!(samples.last().unwrap().abs() < 0.01, "{name}");
        }
        assert!(named("flop").is_none());
    }
}
