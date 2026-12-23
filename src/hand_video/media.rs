use std::{
    fs,
    io::{self, IsTerminal, Write},
    path::Path,
    process::{Child, Command, Stdio},
    thread,
};

use crate::{
    history::HandDetail,
    poker::MAX_SEATS,
    share_art::{
        self, HandStyle, Language, Presentation,
        broadcast::{Broadcast, Shot},
        replay::Frame,
    },
};

use super::{Options, audio};

const MAX_MP4_BYTES: u64 = 96 * 1024 * 1024;
const FPS: u32 = 30;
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
        OutputFormat::Svg => share_art::hand(hand, frame, lang, style, players).into_bytes(),
        OutputFormat::Png => share_art::hand_png(hand, frame, lang, style, players)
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
    shots: &[Shot<'_>],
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
    if !options.mute {
        audio::write(&dir.join("sound.wav"), shots, duration_ms)?;
    }
    let video = tempfile::Builder::new()
        .suffix(".mp4")
        .tempfile_in(dir)
        .map_err(|err| format!("cannot create temporary MP4: {err}"))?
        .into_temp_path();
    let mut broadcast = Broadcast::new(render.hand, render.lang, render.style, render.players)?;
    let encoder = encoder(dir, &video, broadcast.size(), options.mute)?;
    film(&mut broadcast, shots, duration_ms, encoder)?;
    let bytes = fs::metadata(&video)
        .map_err(|err| format!("cannot inspect temporary MP4: {err}"))?
        .len();
    if !(1..=MAX_MP4_BYTES).contains(&bytes) {
        return Err(format!(
            "FFmpeg produced an empty MP4 or exceeded the {MAX_MP4_BYTES} byte output limit",
        ));
    }
    publish(video, options)?;
    let (width, height) = broadcast.size();
    eprintln!(
        "Wrote {} ({width}×{height}, {} s, {:.1} MB)",
        options.output.display(),
        duration_ms.div_ceil(1000),
        bytes as f64 / 1e6
    );
    Ok(())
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

/// Draws every frame and hands it to the encoder.
fn film(
    broadcast: &mut Broadcast<'_>,
    shots: &[Shot<'_>],
    duration_ms: u32,
    mut encoder: Child,
) -> Result<(), String> {
    let mut input = encoder.stdin.take().expect("piped stdin");
    let mut errors = encoder.stderr.take().expect("piped stderr");
    let errors = thread::spawn(move || {
        let mut text = Vec::new();
        let _ = io::Read::read_to_end(&mut errors, &mut text);
        text
    });
    let progress = io::stderr().is_terminal();
    let mut drawn = Ok(());
    let mut pixels = Vec::new();
    let mut next_frame = 0_u64;
    let mut start = 0;
    'film: for shot in shots {
        let end = start + shot.duration_ms;
        let mut settled = false;
        loop {
            let now = (next_frame * 1000 / u64::from(FPS)) as u32;
            if now >= end {
                break;
            }
            let t = now - start;
            if !settled {
                match broadcast.frame(shot, t) {
                    Ok(frame) => {
                        pixels.clear();
                        pixels.extend_from_slice(frame);
                    }
                    Err(err) => {
                        drawn = Err(format!("cannot draw a video frame: {err}"));
                        break 'film;
                    }
                }
                settled = t >= shot.settled_ms();
            }
            if input.write_all(&pixels).is_err() {
                // The encoder stopped; its own message explains why.
                break 'film;
            }
            next_frame += 1;
        }
        start = end;
        if progress {
            eprint!(
                "\rRendering {:3}%",
                u64::from(end) * 100 / u64::from(duration_ms)
            );
        }
    }
    if progress {
        eprintln!();
    }
    drop(input);
    if drawn.is_err() {
        let _ = encoder.kill();
    }
    let status = encoder.wait().map_err(ffmpeg_error)?;
    let errors = errors.join().unwrap_or_default();
    drawn?;
    if !status.success() {
        return Err(format!(
            "FFmpeg could not encode the MP4 ({status}): {}; {FFMPEG_HINT}",
            String::from_utf8_lossy(&errors).trim(),
        ));
    }
    Ok(())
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

pub(super) fn ffmpeg_error(err: io::Error) -> String {
    format!("cannot run FFmpeg: {err}; {FFMPEG_HINT}")
}

/// An FFmpeg process that reads raw frames and writes `video`, tuned for what
/// social networks accept without re-encoding badly.
fn encoder(
    dir: &Path,
    video: &Path,
    (width, height): (u32, u32),
    mute: bool,
) -> Result<Child, String> {
    let mut command = Command::new("ffmpeg");
    command
        .args(["-hide_banner", "-loglevel", "error", "-xerror", "-y"])
        .args(["-f", "rawvideo", "-pixel_format", "rgb0"])
        .args(["-video_size", &format!("{width}x{height}")])
        .args(["-framerate", &FPS.to_string(), "-i", "pipe:0"]);
    if !mute {
        command
            .args(["-f", "wav", "-protocol_whitelist", "file", "-i"])
            .arg(dir.join("sound.wav"));
    }
    command.args(["-map", "0:v:0"]);
    if mute {
        command.arg("-an");
    } else {
        command.args(["-map", "1:a:0", "-c:a", "aac", "-b:a", "128k", "-ac", "2"]);
    }
    command
        .args([
            "-vf",
            "scale=out_color_matrix=bt709:out_range=tv,format=yuv420p",
        ])
        .args(["-colorspace", "bt709", "-color_primaries", "bt709"])
        .args(["-color_trc", "bt709", "-color_range", "tv"])
        .args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "20"])
        .args(["-maxrate", "8M", "-bufsize", "16M", "-g", "60"])
        .args(["-movflags", "+faststart", "-f", "mp4"])
        .arg(video)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(ffmpeg_error)
}
