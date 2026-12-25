//! The soundtrack: the web client's own recordings (`art/sounds` there) and the
//! synthesized [`effects`] of the edit, at the moments the script asks for them.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, Write},
    path::Path,
    process::{Command, Stdio},
};

use crate::share_art::broadcast::Shot;

use super::{effects, media::ffmpeg_error};

pub(super) const SAMPLE_RATE: u32 = 48_000;
/// Level of the loudest moment; leaves room for the lossy encoder.
const PEAK: f32 = 0.84;

macro_rules! recordings {
    ($($name:literal),* $(,)?) => {
        &[$(($name, include_bytes!(concat!("sounds/", $name, ".mp3")))),*]
    };
}

const RECORDINGS: &[(&str, &[u8])] = recordings![
    "all-in",
    "bet",
    "blind",
    "call",
    "check",
    "deal",
    "flop",
    "fold",
    "hole",
    "pot-split",
    "pot-sweep",
    "raise",
    "river",
    "runout",
    "showdown",
    "shuffle",
    "tie",
    "timeout",
    "turn",
    "win-big",
    "win-huge",
    "win-small",
];

fn recording(sound: &str) -> Option<&'static [u8]> {
    RECORDINGS
        .iter()
        .find(|(name, _)| *name == sound)
        .map(|(_, bytes)| *bytes)
}

/// Mixes the cues of `shots` into a mono WAV file next to the video.
pub(super) fn write(path: &Path, shots: &[Shot<'_>], duration_ms: u32) -> Result<(), String> {
    let samples = |ms: u32| (u64::from(ms) * u64::from(SAMPLE_RATE) / 1000) as usize;
    let mut decoded = BTreeMap::new();
    let mut mix = vec![0.0_f32; samples(duration_ms)];
    for shot in shots {
        for cue in &shot.cues {
            let sound = match decoded.entry(cue.sound) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(match effects::named(cue.sound) {
                        Some(effect) => effect,
                        None => decode(cue.sound, path)?,
                    })
                }
            };
            for (out, sample) in mix
                .iter_mut()
                .skip(samples(shot.start_ms + cue.at_ms))
                .zip(&*sound)
            {
                *out += sample;
            }
        }
    }
    let loudest = mix
        .iter()
        .fold(0.0_f32, |peak, sample| peak.max(sample.abs()));
    let gain = if loudest > 0.0 { PEAK / loudest } else { 0.0 };
    write_wav(path, mix.into_iter().map(|sample| sample * gain))
        .map_err(|err| format!("cannot write the temporary soundtrack: {err}"))
}

fn decode(sound: &str, path: &Path) -> Result<Vec<f32>, String> {
    let bytes = recording(sound).ok_or_else(|| format!("no recording for {sound}"))?;
    let source = path.with_file_name("cue.mp3");
    fs::write(&source, bytes).map_err(|err| format!("cannot write a temporary sound: {err}"))?;
    let output = Command::new("ffmpeg")
        .args(["-hide_banner", "-loglevel", "error", "-nostdin"])
        .args(["-protocol_whitelist", "file,pipe", "-f", "mp3", "-i"])
        .arg(&source)
        .args(["-ac", "1", "-ar", &SAMPLE_RATE.to_string()])
        .args(["-f", "f32le", "pipe:1"])
        .stdin(Stdio::null())
        .output()
        .map_err(ffmpeg_error)?;
    if !output.status.success() {
        return Err(format!(
            "FFmpeg could not decode the sound {sound}: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let (samples, _) = output.stdout.as_chunks::<4>();
    Ok(samples.iter().copied().map(f32::from_le_bytes).collect())
}

fn write_wav(path: &Path, samples: impl ExactSizeIterator<Item = f32>) -> io::Result<()> {
    let bytes = samples.len() as u32 * 2;
    let mut wav = io::BufWriter::new(fs::File::create(path)?);
    wav.write_all(b"RIFF")?;
    wav.write_all(&(36 + bytes).to_le_bytes())?;
    wav.write_all(b"WAVEfmt ")?;
    wav.write_all(&16_u32.to_le_bytes())?; // PCM header size
    wav.write_all(&1_u16.to_le_bytes())?; // PCM encoding
    wav.write_all(&1_u16.to_le_bytes())?; // mono
    wav.write_all(&SAMPLE_RATE.to_le_bytes())?;
    wav.write_all(&(SAMPLE_RATE * 2).to_le_bytes())?;
    wav.write_all(&2_u16.to_le_bytes())?; // bytes per sample frame
    wav.write_all(&16_u16.to_le_bytes())?;
    wav.write_all(b"data")?;
    wav.write_all(&bytes.to_le_bytes())?;
    for sample in samples {
        let sample = (sample.clamp(-1.0, 1.0) * f32::from(i16::MAX)) as i16;
        wav.write_all(&sample.to_le_bytes())?;
    }
    wav.flush()
}
