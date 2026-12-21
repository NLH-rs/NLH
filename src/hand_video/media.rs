use std::{
    ffi::OsStr,
    fmt::Write as _,
    fs::{self, File},
    io::{self, BufWriter, Write},
    path::Path,
    process::{Command, Stdio},
};

use crate::{
    history::HandDetail,
    poker::{MAX_SEATS, engine::LoggedKind},
    share_art::{
        self, HandStyle, Language, Presentation,
        replay::{Event, Frame},
    },
};

use super::{Options, Segment};

const MAX_PNG_BYTES: usize = 4 * 1024 * 1024;
const MAX_FRAME_BYTES: usize = 256 * 1024 * 1024;
const MAX_MP4_BYTES: u64 = 96 * 1024 * 1024;
const SAMPLE_RATE: u32 = 24_000;
const SAMPLES_PER_MS: u32 = SAMPLE_RATE / 1000;
const CUE_SAMPLES: u32 = 80 * SAMPLES_PER_MS;
const CUE_ATTACK: u32 = 3 * SAMPLES_PER_MS;
const FFMPEG_HINT: &str = "install FFmpeg with libx264 and AAC encoders and put ffmpeg on PATH";

#[derive(Clone, Copy)]
pub(super) enum OutputFormat {
    Mp4,
    Svg,
    Png,
}

impl OutputFormat {
    pub(super) fn from_path(path: &Path) -> Result<Self, String> {
        [("mp4", Self::Mp4), ("svg", Self::Svg), ("png", Self::Png)]
            .into_iter()
            .find_map(|(name, format)| {
                path.extension()?
                    .eq_ignore_ascii_case(name)
                    .then_some(format)
            })
            .ok_or_else(|| "output filename must end in .mp4, .svg, or .png".into())
    }

    pub(super) fn is_video(self) -> bool {
        matches!(self, Self::Mp4)
    }
}

fn exists_error(path: &Path) -> String {
    format!(
        "output {} already exists; pass --force to replace it",
        path.display()
    )
}

pub(super) fn output_parent(output: &Path, force: bool) -> Result<&Path, String> {
    match fs::symlink_metadata(output) {
        Ok(_) if !force => return Err(exists_error(output)),
        Ok(metadata) if !metadata.is_file() && !metadata.file_type().is_symlink() => {
            return Err(format!("output {} is not a regular file", output.display()));
        }
        Ok(_) => (),
        Err(err) if err.kind() == io::ErrorKind::NotFound => (),
        Err(err) => return Err(format!("cannot inspect output {}: {err}", output.display())),
    }
    Ok(output
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new(".")))
}

pub(super) struct Render<'a> {
    pub(super) hand: &'a HandDetail,
    pub(super) lang: Language,
    pub(super) style: HandStyle<'a>,
    pub(super) players: &'a [Presentation<'a>; MAX_SEATS],
}

pub(super) fn write_still(
    render: Render<'_>,
    frame: Frame<'_>,
    format: OutputFormat,
    parent: &Path,
    options: &Options,
) -> Result<(), String> {
    let Render {
        hand,
        lang,
        style,
        players,
    } = render;
    let bytes = match format {
        OutputFormat::Svg => share_art::hand(hand, frame, lang, None, style, players).into_bytes(),
        OutputFormat::Png => share_art::hand_png(hand, frame, lang, None, style, players)
            .map_err(|err| format!("cannot render replay image: {err}"))?,
        OutputFormat::Mp4 => unreachable!("MP4 output uses write_video"),
    };
    let mut file = tempfile::Builder::new()
        .prefix(".nlh-hand-")
        .tempfile_in(parent)
        .map_err(|err| {
            format!(
                "cannot create temporary image in {}: {err}",
                parent.display()
            )
        })?;
    file.write_all(&bytes)
        .map_err(|err| format!("cannot write temporary replay image: {err}"))?;
    publish(file.into_temp_path(), options)
}

pub(super) fn write_video(
    render: Render<'_>,
    segments: &[Segment<'_>],
    duration_ms: u32,
    parent: &Path,
    options: &Options,
) -> Result<(), String> {
    check_ffmpeg()?;
    let mut builder = tempfile::Builder::new();
    builder.prefix(".nlh-hand-");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        builder.permissions(fs::Permissions::from_mode(0o700));
    }
    // Stage on the output filesystem, so publication can rename/link atomically.
    let workspace = builder.tempdir_in(parent).map_err(|err| {
        format!(
            "cannot create temporary files in {}: {err}",
            parent.display()
        )
    })?;
    let dir = workspace.path();
    render_frames(render, segments, dir)?;
    if !options.mute {
        write_wav(&dir.join("cues.wav"), segments, duration_ms)
            .map_err(|err| format!("cannot write temporary cue audio: {err}"))?;
    }
    let video = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(dir)
        .map_err(|err| format!("cannot create temporary MP4: {err}"))?
        .into_temp_path();
    encode(
        dir,
        video.file_name().expect("temporary file name"),
        options.mute,
        duration_ms,
    )?;
    let bytes = fs::metadata(&video)
        .map_err(|err| format!("cannot inspect temporary MP4: {err}"))?
        .len();
    if !(1..=MAX_MP4_BYTES).contains(&bytes) {
        return Err(format!(
            "FFmpeg produced an empty MP4 or exceeded the {MAX_MP4_BYTES} byte output limit",
        ));
    }
    publish(video, options)
}

fn publish(file: tempfile::TempPath, options: &Options) -> Result<(), String> {
    let result = if options.force {
        file.persist(&options.output)
    } else {
        file.persist_noclobber(&options.output)
    };
    result.map_err(|err| {
        if !options.force && err.error.kind() == io::ErrorKind::AlreadyExists {
            exists_error(&options.output)
        } else {
            format!("cannot publish {}: {}", options.output.display(), err.error)
        }
    })
}

fn render_frames(render: Render<'_>, segments: &[Segment<'_>], dir: &Path) -> Result<(), String> {
    let mut concat = String::from("ffconcat version 1.0\n");
    let mut bytes = 0;
    let mut index = 0;
    let mut previous = None;
    for segment in segments {
        // Pop new board cards and lift the winning five without cross-fading
        // between game states. Editorial holds don't replay an entrance.
        let duration = segment.duration_ms;
        let entrance = previous != Some(segment.frame.index)
            && matches!(segment.frame.event, Event::Street | Event::Result)
            && duration >= 4 * super::FRAME_MS;
        previous = Some(segment.frame.index);
        let phases = [
            (72, if entrance { super::FRAME_MS } else { 0 }),
            (90, if entrance { super::FRAME_MS } else { 0 }),
            (
                100,
                duration - if entrance { 2 * super::FRAME_MS } else { 0 },
            ),
        ];
        for (progress, hold) in phases.into_iter().filter(|(_, hold)| *hold > 0) {
            let basename = format!("frame{index}.png");
            let png = share_art::hand_png(
                render.hand,
                segment.frame,
                render.lang,
                segment.caption,
                render.style.with_entrance(progress),
                render.players,
            )
            .map_err(|err| format!("cannot render replay frame {index}: {err}"))?;
            bytes += png.len();
            if png.len() > MAX_PNG_BYTES || bytes > MAX_FRAME_BYTES {
                return Err("rendered frames exceeded the temporary media limit".into());
            }
            fs::write(dir.join(&basename), png)
                .map_err(|err| format!("cannot write replay frame {index}: {err}"))?;
            // Only generated, portable basenames enter this script.
            writeln!(concat, "file {basename}\nduration {}", seconds(hold))
                .expect("writing to String");
            index += 1;
        }
    }
    // A repeated last input supplies the timestamp at the end of the final
    // hold. The output duration trims the duplicate itself.
    writeln!(concat, "file frame{}.png", index - 1).expect("writing to String");
    fs::write(dir.join("frames.ffconcat"), concat)
        .map_err(|err| format!("cannot write temporary FFmpeg frame list: {err}"))
}

fn check_ffmpeg() -> Result<(), String> {
    let status = Command::new("ffmpeg")
        .arg("-version")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .map_err(ffmpeg_error)?;
    if !status.success() {
        return Err(format!("ffmpeg -version failed ({status}); {FFMPEG_HINT}"));
    }
    Ok(())
}

fn ffmpeg_error(err: io::Error) -> String {
    format!("cannot run FFmpeg: {err}; {FFMPEG_HINT}")
}

fn seconds(ms: u32) -> String {
    format!("{}.{:03}", ms / 1000, ms % 1000)
}

fn encode(dir: &Path, basename: &OsStr, mute: bool, duration_ms: u32) -> Result<(), String> {
    let mut command = Command::new("ffmpeg");
    command
        .current_dir(dir)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-xerror",
            "-y",
        ])
        .args([
            "-f",
            "concat",
            "-safe",
            "1",
            "-protocol_whitelist",
            "file",
            "-i",
            "frames.ffconcat",
        ]);
    if !mute {
        command.args(["-f", "wav", "-protocol_whitelist", "file", "-i", "cues.wav"]);
    }
    command.args(["-map", "0:v:0"]);
    if mute {
        command.arg("-an");
    } else {
        command.args(["-map", "1:a:0", "-c:a", "aac", "-b:a", "64k"]);
    }
    let output = command
        .args([
            "-filter_threads",
            "1",
            "-vf",
            "fps=25",
            "-c:v",
            "libx264",
            "-threads",
            "2",
            "-preset",
            "veryfast",
            "-crf",
            "22",
            "-maxrate",
            "2M",
            "-bufsize",
            "4M",
            "-pix_fmt",
            "yuv420p",
            "-movflags",
            "+faststart",
            "-f",
            "mp4",
            "-t",
        ])
        .arg(seconds(duration_ms))
        .arg(basename)
        .output()
        .map_err(ffmpeg_error)?;
    if !output.status.success() {
        let details = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "FFmpeg could not encode the MP4 ({}): {}; {FFMPEG_HINT}",
            output.status,
            details.trim(),
        ));
    }
    Ok(())
}

fn write_wav(path: &Path, segments: &[Segment<'_>], duration_ms: u32) -> io::Result<()> {
    let pcm_bytes = duration_ms * SAMPLES_PER_MS * 2;
    let mut wav = BufWriter::new(File::create(path)?);
    wav.write_all(b"RIFF")?;
    wav.write_all(&(36 + pcm_bytes).to_le_bytes())?;
    wav.write_all(b"WAVEfmt ")?;
    wav.write_all(&16_u32.to_le_bytes())?; // PCM header size
    wav.write_all(&1_u16.to_le_bytes())?; // PCM encoding
    wav.write_all(&1_u16.to_le_bytes())?; // mono
    wav.write_all(&SAMPLE_RATE.to_le_bytes())?;
    wav.write_all(&(SAMPLE_RATE * 2).to_le_bytes())?;
    wav.write_all(&2_u16.to_le_bytes())?; // bytes per sample frame
    wav.write_all(&16_u16.to_le_bytes())?;
    wav.write_all(b"data")?;
    wav.write_all(&pcm_bytes.to_le_bytes())?;

    let mut buffer = Vec::new();
    for segment in segments {
        let samples = segment.duration_ms * SAMPLES_PER_MS;
        buffer.clear();
        buffer.resize((samples * 2) as usize, 0);
        if let Some(kind) = segment.cue {
            let hz = match kind {
                LoggedKind::SmallBlind | LoggedKind::BigBlind | LoggedKind::Ante => 600,
                LoggedKind::Fold | LoggedKind::Check => 420,
                LoggedKind::Call => 680,
                LoggedKind::Bet | LoggedKind::Raise => 820,
                LoggedKind::AllIn => 940,
            };
            let (sample_bytes, _) = buffer.as_chunks_mut::<2>();
            for (i, bytes) in (0..CUE_SAMPLES).zip(sample_bytes) {
                *bytes = cue_sample(i, hz).to_le_bytes();
            }
        }
        wav.write_all(&buffer)?;
    }
    wav.flush()
}

fn cue_sample(i: u32, hz: u32) -> i16 {
    // A short, softened triangle pulse. Integer arithmetic keeps the cue
    // repeatable, and the envelope prevents an abrupt pop on either edge.
    let phase = i * hz % SAMPLE_RATE;
    let triangle = i64::from(4 * phase.min(SAMPLE_RATE - phase)) - i64::from(SAMPLE_RATE);
    let decay = i64::from(CUE_SAMPLES - i);
    let attack = i64::from(i.min(CUE_ATTACK));
    let scale = i64::from(SAMPLE_RATE) * i64::from(CUE_ATTACK) * i64::from(CUE_SAMPLES).pow(2);
    (triangle * 7000 * attack * decay.pow(2) / scale) as i16
}
