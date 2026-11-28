//! ffprobe / ffmpeg integration: probing, metadata writing, conversion and merging.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use iced::futures::channel::mpsc;
use iced::futures::{SinkExt, Stream};
use serde::Deserialize;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};

pub const AUDIO_EXTENSIONS: &[&str] = &[
    "mp3", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "wav", "wma", "aiff", "aif", "ape",
    "wv", "mka", "mp4", "alac", "spx",
];

/// Container-level tags that are technical noise and not worth editing.
const HIDDEN_TAGS: &[&str] = &[
    "major_brand",
    "minor_version",
    "compatible_brands",
    "encoder",
    "handler_name",
    "vendor_id",
    "encoded_by",
];

pub fn is_audio(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| AUDIO_EXTENSIONS.contains(&e.to_ascii_lowercase().as_str()))
        .unwrap_or(false)
}

pub fn extension_lower(path: &Path) -> String {
    path.extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase()
}

// ---------------------------------------------------------------------------
// Probing
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub duration: f64,
    pub codec: String,
    pub bit_rate: Option<u64>,
    pub sample_rate: Option<u32>,
    pub channels: Option<u32>,
    /// Absolute stream index of an embedded cover image, if any.
    pub cover_stream: Option<usize>,
    pub tags: BTreeMap<String, String>,
    pub chapters: usize,
    /// The file's embedded chapters, in order.
    pub chapter_list: Vec<ProbeChapter>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ProbeChapter {
    pub start: f64,
    pub end: f64,
    pub title: String,
}

impl Probe {
    pub fn summary(&self) -> String {
        let mut parts = vec![self.codec.clone()];
        if let Some(b) = self.bit_rate {
            parts.push(format!("{} kbps", b / 1000));
        }
        if let Some(sr) = self.sample_rate {
            parts.push(format!("{sr} Hz"));
        }
        if let Some(ch) = self.channels {
            parts.push(match ch {
                1 => "mono".to_string(),
                2 => "stereo".to_string(),
                n => format!("{n} ch"),
            });
        }
        if self.cover_stream.is_some() {
            parts.push("cover".into());
        }
        if self.chapters > 0 {
            parts.push(format!("{} chapters", self.chapters));
        }
        parts.join(" · ")
    }
}

#[derive(Deserialize)]
struct FfprobeOut {
    #[serde(default)]
    streams: Vec<FfStream>,
    format: Option<FfFormat>,
    #[serde(default)]
    chapters: Vec<FfChapter>,
}

#[derive(Deserialize)]
struct FfChapter {
    start_time: Option<String>,
    end_time: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct FfStream {
    index: Option<usize>,
    codec_type: Option<String>,
    codec_name: Option<String>,
    sample_rate: Option<String>,
    channels: Option<u32>,
    bit_rate: Option<String>,
    duration: Option<String>,
    #[serde(default)]
    disposition: BTreeMap<String, i64>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct FfFormat {
    duration: Option<String>,
    bit_rate: Option<String>,
    #[serde(default)]
    tags: BTreeMap<String, String>,
}

pub async fn check_tools() -> Result<(), String> {
    for tool in ["ffmpeg", "ffprobe"] {
        let ok = crate::platform::command(tool)
            .arg("-version")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .await
            .map(|s| s.success())
            .unwrap_or(false);
        if !ok {
            return Err(format!(
                "`{tool}` was not found. Install ffmpeg (or place {tool} next to this app) to use it."
            ));
        }
    }
    Ok(())
}

pub async fn probe(path: PathBuf) -> Result<Probe, String> {
    let out = crate::platform::command("ffprobe")
        .args([
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
        ])
        .arg(&path)
        .stdin(Stdio::null())
        .output()
        .await
        .map_err(|e| format!("failed to run ffprobe: {e}"))?;
    if !out.status.success() {
        return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
    }
    let parsed: FfprobeOut =
        serde_json::from_slice(&out.stdout).map_err(|e| format!("bad ffprobe output: {e}"))?;

    let mut p = Probe::default();
    let insert_tags = |tags: &BTreeMap<String, String>, p: &mut Probe| {
        for (k, v) in tags {
            let k = k.to_ascii_lowercase();
            if HIDDEN_TAGS.contains(&k.as_str()) {
                continue;
            }
            p.tags.entry(k).or_insert_with(|| v.clone());
        }
    };

    if let Some(f) = &parsed.format {
        p.duration = f.duration.as_deref().and_then(|d| d.parse().ok()).unwrap_or(0.0);
        p.bit_rate = f.bit_rate.as_deref().and_then(|b| b.parse().ok());
        insert_tags(&f.tags, &mut p);
    }
    let mut have_audio = false;
    for (i, s) in parsed.streams.iter().enumerate() {
        let attached = s.disposition.get("attached_pic").copied().unwrap_or(0) == 1;
        match s.codec_type.as_deref() {
            Some("audio") if !have_audio => {
                have_audio = true;
                p.codec = s.codec_name.clone().unwrap_or_default();
                p.sample_rate = s.sample_rate.as_deref().and_then(|v| v.parse().ok());
                p.channels = s.channels;
                if let Some(b) = s.bit_rate.as_deref().and_then(|b| b.parse().ok()) {
                    p.bit_rate = Some(b);
                }
                if p.duration <= 0.0 {
                    p.duration = s.duration.as_deref().and_then(|d| d.parse().ok()).unwrap_or(0.0);
                }
                // Ogg/Opus keep their tags on the stream; elsewhere stream tags
                // are per-stream details (language=und, handler…), not file tags.
                if matches!(extension_lower(&path).as_str(), "ogg" | "oga" | "opus" | "spx") {
                    insert_tags(&s.tags, &mut p);
                }
            }
            Some("video") if attached && p.cover_stream.is_none() => {
                p.cover_stream = Some(s.index.unwrap_or(i));
            }
            _ => {}
        }
    }
    if !have_audio {
        return Err("no audio stream found".into());
    }
    p.chapters = parsed.chapters.len();
    p.chapter_list = parsed
        .chapters
        .iter()
        .map(|c| ProbeChapter {
            start: c.start_time.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0.0),
            end: c.end_time.as_deref().and_then(|v| v.parse().ok()).unwrap_or(0.0),
            title: c
                .tags
                .iter()
                .find(|(k, _)| k.eq_ignore_ascii_case("title"))
                .map(|(_, v)| v.clone())
                .unwrap_or_default(),
        })
        .collect();
    Ok(p)
}

// ---------------------------------------------------------------------------
// Encoding options
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Bitrate(pub u32);

impl Bitrate {
    pub const ALL: &'static [Bitrate] = &[
        Bitrate(24),
        Bitrate(32),
        Bitrate(48),
        Bitrate(64),
        Bitrate(96),
        Bitrate(128),
        Bitrate(160),
        Bitrate(192),
        Bitrate(256),
        Bitrate(320),
    ];
}

impl fmt::Display for Bitrate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} kbps", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Channels {
    Auto,
    Mono,
    Stereo,
}

impl Channels {
    pub const ALL: &'static [Channels] = &[Channels::Auto, Channels::Mono, Channels::Stereo];
}

impl fmt::Display for Channels {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Channels::Auto => "Auto channels",
            Channels::Mono => "Mono",
            Channels::Stereo => "Stereo",
        })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SampleRate {
    Auto,
    Hz(u32),
}

impl SampleRate {
    pub const ALL: &'static [SampleRate] = &[
        SampleRate::Auto,
        SampleRate::Hz(22050),
        SampleRate::Hz(44100),
        SampleRate::Hz(48000),
    ];
}

impl fmt::Display for SampleRate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SampleRate::Auto => f.write_str("Auto rate"),
            SampleRate::Hz(hz) => write!(f, "{hz} Hz"),
        }
    }
}

fn push<S: Into<OsString>>(args: &mut Vec<OsString>, items: impl IntoIterator<Item = S>) {
    args.extend(items.into_iter().map(Into::into));
}

// ---------------------------------------------------------------------------
// Running ffmpeg
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub enum JobEvent {
    Progress(f32),
    Finished(Result<(), String>),
}

/// Runs ffmpeg with the given arguments, reporting progress as a fraction of
/// `total_secs` of output audio.
pub fn run_ffmpeg(args: Vec<OsString>, total_secs: f64) -> impl Stream<Item = JobEvent> {
    iced::stream::channel(64, move |mut tx: mpsc::Sender<JobEvent>| async move {
        let result = run_ffmpeg_inner(args, total_secs, &mut tx).await;
        let _ = tx.send(JobEvent::Finished(result)).await;
    })
}

async fn run_ffmpeg_inner(
    args: Vec<OsString>,
    total_secs: f64,
    tx: &mut mpsc::Sender<JobEvent>,
) -> Result<(), String> {
    let mut child = crate::platform::command("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error", "-nostats", "-progress", "pipe:1"])
        .args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| format!("failed to start ffmpeg: {e}"))?;

    let stdout = child.stdout.take().expect("piped stdout");
    let mut stderr = child.stderr.take().expect("piped stderr");
    let err_reader = tokio::spawn(async move {
        let mut s = String::new();
        let _ = stderr.read_to_string(&mut s).await;
        s
    });

    let mut lines = BufReader::new(stdout).lines();
    while let Ok(Some(line)) = lines.next_line().await {
        if let Some(v) = line.strip_prefix("out_time_us=") {
            if let Ok(us) = v.trim().parse::<f64>() {
                if total_secs > 0.0 {
                    let frac = (us / 1_000_000.0 / total_secs).clamp(0.0, 1.0) as f32;
                    let _ = tx.send(JobEvent::Progress(frac)).await;
                }
            }
        }
    }

    let status = child.wait().await.map_err(|e| e.to_string())?;
    let stderr = err_reader.await.unwrap_or_default();
    if status.success() {
        Ok(())
    } else {
        Err(last_lines(&stderr, 4).unwrap_or_else(|| format!("ffmpeg exited with {status}")))
    }
}

async fn run_ffmpeg_quiet(args: Vec<OsString>) -> Result<(), String> {
    let out = crate::platform::command("ffmpeg")
        .args(["-hide_banner", "-nostdin", "-y", "-loglevel", "error"])
        .args(&args)
        .stdin(Stdio::null())
        .kill_on_drop(true)
        .output()
        .await
        .map_err(|e| format!("failed to start ffmpeg: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(last_lines(&err, 4).unwrap_or_else(|| format!("ffmpeg exited with {}", out.status)))
    }
}

fn last_lines(s: &str, n: usize) -> Option<String> {
    let lines: Vec<&str> = s.lines().filter(|l| !l.trim().is_empty()).collect();
    if lines.is_empty() {
        return None;
    }
    Some(lines[lines.len().saturating_sub(n)..].join("\n"))
}

// ---------------------------------------------------------------------------
// Metadata writing (stream copy, in place)
// ---------------------------------------------------------------------------

/// Tags ffmpeg can store in an MP4/M4B `ilst` atom. Anything else (asin,
/// series, subtitle…) is silently dropped by ffmpeg's muxer, so we write those
/// ourselves as iTunes freeform atoms (`----:com.apple.iTunes:NAME`).
const MP4_NATIVE_TAGS: &[&str] = &[
    "title", "artist", "album_artist", "album", "composer", "genre", "date", "comment",
    "description", "synopsis", "grouping", "lyrics", "copyright", "track", "disc", "media_type",
    "show", "network", "episode_id", "episode_sort", "season_number", "hd_video",
    "gapless_playback", "compilation", "podcast", "category", "keywords", "rating", "encoder",
    "sort_name", "sort_artist", "sort_album_artist", "sort_album", "sort_composer", "sort_show",
    "purchase_date", "account_type", "account_id", "country", "playlist_id", "artistid", "copyright",
];

/// The probed chapters of a file, for re-writing them explicitly. ffmpeg's
/// implicit chapter copy shifts MP3 chapters by the encoder delay (~25 ms)
/// on every rewrite, so tag-only saves pass the chapters back in.
pub fn existing_chapters(path: &Path, probe: &Probe) -> Option<Vec<Chapter>> {
    if probe.chapter_list.is_empty() || !supports_chapters(path) {
        return None;
    }
    Some(
        probe
            .chapter_list
            .iter()
            .map(|c| Chapter {
                title: c.title.clone(),
                start_ms: (c.start * 1000.0).round() as u64,
                end_ms: (c.end * 1000.0).round() as u64,
            })
            .filter(|c| c.end_ms > c.start_ms)
            .collect(),
    )
}

/// Containers ffmpeg can write chapters into and read back. (Its FLAC muxer
/// drops chapters, and FLAC CHAPTERxxx comments lose names on read-back.)
pub fn supports_chapters(path: &Path) -> bool {
    matches!(extension_lower(path).as_str(), "m4a" | "m4b" | "mp4" | "mp3" | "ogg" | "oga" | "opus" | "mka")
}

pub fn is_mp4(path: &Path) -> bool {
    matches!(extension_lower(path).as_str(), "m4a" | "m4b" | "mp4" | "m4r" | "m4p")
}

pub fn is_mp4_native(key: &str) -> bool {
    MP4_NATIVE_TAGS.contains(&key) || HIDDEN_TAGS.contains(&key)
}

/// Writes iTunes freeform atoms and, when given, the cover image (`covr`) in place.
///
/// MP4/M4B covers are written here rather than as an ffmpeg attached-picture
/// stream: ffmpeg gives that stream a 90 kHz timescale, and on books longer
/// than ~6.6 h its duration overflows 32 bits, which corrupts the chapter
/// track (late chapters wrap around to the start).
pub fn write_mp4_tags(path: &Path, tags: &[(String, String)], cover: Option<&[u8]>) -> Result<(), String> {
    use lofty::config::{ParseOptions, WriteOptions};
    use lofty::file::AudioFile;
    use lofty::mp4::{Atom, AtomData, AtomIdent, Ilst, Mp4File};
    use lofty::picture::Picture;
    use lofty::tag::TagExt;

    if tags.is_empty() && cover.is_none() {
        return Ok(());
    }
    let mut f = std::fs::File::open(path).map_err(|e| e.to_string())?;
    let mp4 = Mp4File::read_from(&mut f, ParseOptions::new()).map_err(|e| format!("reading MP4 tags: {e}"))?;
    drop(f);
    let mut ilst: Ilst = fix_integer_widths(mp4.ilst().cloned().unwrap_or_default());
    for (key, value) in tags {
        let upper = key.to_ascii_uppercase();
        for name in [key.as_str(), upper.as_str()] {
            let ident = AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: name.into() };
            let _ = ilst.remove(&ident).count();
        }
        if !value.is_empty() {
            let ident = AtomIdent::Freeform { mean: "com.apple.iTunes".into(), name: upper.into() };
            ilst.insert(Atom::new(ident, AtomData::UTF8(value.clone())));
        }
    }
    if let Some(bytes) = cover {
        let picture = Picture::from_reader(&mut std::io::Cursor::new(bytes))
            .map_err(|e| format!("cover image not usable: {e}"))?;
        ilst.remove_pictures();
        ilst.insert_picture(picture);
    }
    ilst.save_to_path(path, WriteOptions::default())
        .map_err(|e| format!("writing MP4 tags: {e}"))
}

/// lofty re-saves every integer atom as 4 bytes, but iTunes and ffmpeg read
/// `stik` (media type: 2 = audiobook), `rtng`, `pgap`, `cpil`… as 1 byte and
/// `tmpo` as 2, so a 4-byte `stik` reads back as 0. Rewrite them at the width
/// the readers expect before saving.
fn fix_integer_widths(ilst: lofty::mp4::Ilst) -> lofty::mp4::Ilst {
    use lofty::mp4::{Atom, AtomData, AtomIdent, DataType, Ilst};
    let mut out = Ilst::default();
    for atom in ilst {
        let fourcc = match atom.ident() {
            AtomIdent::Fourcc(f) => Some(*f),
            _ => None,
        };
        let width = match fourcc.as_ref() {
            Some(b"stik" | b"rtng" | b"pgap" | b"cpil" | b"hdvd" | b"pcst" | b"shwm" | b"akID") => 1,
            Some(b"tmpo") => 2,
            _ => 0,
        };
        let int = if width == 0 {
            None
        } else {
            atom.data().next().and_then(|d| match d {
                AtomData::SignedInteger(v) => Some(*v),
                AtomData::UnsignedInteger(v) => Some(*v as i32),
                AtomData::Bool(b) => Some(*b as i32),
                _ => None,
            })
        };
        match (fourcc, int) {
            (Some(f), Some(v)) => {
                let bytes = v.to_be_bytes();
                out.insert(Atom::new(
                    AtomIdent::Fourcc(f),
                    AtomData::Unknown { code: DataType::BeSignedInteger, data: bytes[4 - width..].to_vec() },
                ));
            }
            _ => out.insert(atom),
        }
    }
    out
}

/// Reads the embedded cover image (stream `stream`) out of `path` as JPEG/PNG bytes.
pub async fn extract_cover(path: &Path, stream: usize) -> Option<Vec<u8>> {
    let out = crate::platform::command("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map".to_string(), format!("0:{stream}")])
        .args(["-c", "copy", "-frames:v", "1", "-f", "image2pipe", "-"])
        .stdin(Stdio::null())
        .output()
        .await
        .ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}

/// Blocking version of [`extract_cover`], for use outside async code.
pub fn extract_cover_blocking(path: &Path, stream: usize) -> Option<Vec<u8>> {
    let out = crate::platform::std_command("ffmpeg")
        .args(["-v", "error", "-nostdin", "-i"])
        .arg(path)
        .args(["-map".to_string(), format!("0:{stream}")])
        .args(["-c", "copy", "-frames:v", "1", "-f", "image2pipe", "-"])
        .stdin(Stdio::null())
        .output()
        .ok()?;
    (out.status.success() && !out.stdout.is_empty()).then_some(out.stdout)
}

/// Custom (non-native) tags to (re)apply to an MP4 after ffmpeg rewrote it:
/// the file's existing custom tags overlaid with `changes`.
pub fn mp4_custom_tags(existing: &BTreeMap<String, String>, changes: &[(String, String)]) -> Vec<(String, String)> {
    let mut out: BTreeMap<String, String> = existing
        .iter()
        .filter(|(k, _)| !is_mp4_native(k))
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (k, v) in changes {
        if !is_mp4_native(k) {
            out.insert(k.clone(), v.clone());
        }
    }
    out.into_iter().collect()
}

/// Writes the given tag changes into `path` in place (via a temp file).
/// An empty value removes the tag. `cover` replaces the embedded cover image.
/// `existing` is the file's current tag set (from ffprobe); it is used to keep
/// MP4 custom tags that ffmpeg would otherwise drop.
pub async fn write_metadata(
    path: PathBuf,
    changes: Vec<(String, String)>,
    existing: BTreeMap<String, String>,
    cover: Option<PathBuf>,
    cover_stream: Option<usize>,
    chapters: Option<Vec<Chapter>>,
) -> Result<(), String> {
    let ext = extension_lower(&path);
    let mp4 = is_mp4(&path);
    if chapters.is_some() && !supports_chapters(&path) {
        return Err(format!(".{ext} files can't store chapters; convert to M4B first (M4B/M4A, MP3, Ogg/Opus and MKA can)"));
    }
    let custom = if mp4 { mp4_custom_tags(&existing, &changes) } else { Vec::new() };
    let changes: Vec<(String, String)> =
        changes.into_iter().filter(|(k, _)| !mp4 || is_mp4_native(k)).collect();
    let per_stream_tags = matches!(ext.as_str(), "ogg" | "oga" | "opus" | "spx");
    if cover.is_some() && (per_stream_tags || matches!(ext.as_str(), "wav" | "aac" | "wma")) {
        return Err(format!("embedding cover art is not supported for .{ext} files"));
    }

    // MP4: carry the cover (new or existing) through lofty, not ffmpeg (see write_mp4_tags).
    let mp4_cover: Option<Vec<u8>> = if mp4 {
        match (&cover, cover_stream) {
            (Some(c), _) => Some(tokio::fs::read(c).await.map_err(|e| format!("could not read cover image: {e}"))?),
            (None, Some(idx)) => extract_cover(&path, idx).await,
            (None, None) => None,
        }
    } else {
        None
    };
    let (cover, cover_stream) = if mp4 { (None, None) } else { (cover, cover_stream) };

    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("file");
    let tmp = path.with_file_name(format!(".{stem}.abmt-tmp.{ext}"));

    let mut a: Vec<OsString> = Vec::new();
    push(&mut a, ["-i"]);
    a.push(path.clone().into());
    // Optional second input: a chapters-only ffmetadata file.
    let chapter_file = match &chapters {
        Some(list) if !list.is_empty() => {
            let f = temp_path("chapters.txt");
            std::fs::write(&f, ffmetadata(&[], list)).map_err(|e| format!("could not write chapter file: {e}"))?;
            push(&mut a, ["-f", "ffmetadata", "-i"]);
            a.push(f.clone().into());
            Some(f)
        }
        _ => None,
    };
    let cover_input = if chapter_file.is_some() { 2 } else { 1 };
    if let Some(c) = &cover {
        push(&mut a, ["-i"]);
        a.push(c.clone().into());
    }
    push(&mut a, ["-map", "0:a", "-map_metadata", "0"]);
    match &chapters {
        Some(list) if list.is_empty() => push(&mut a, ["-map_chapters", "-1"]),
        Some(_) => push(&mut a, ["-map_chapters", "1"]),
        None => {}
    }
    match (&cover, cover_stream) {
        (Some(_), _) => {
            push(&mut a, ["-map".to_string(), format!("{cover_input}:0")]);
            push(&mut a, ["-c", "copy", "-disposition:v:0", "attached_pic"]);
        }
        (None, Some(idx)) => {
            push(&mut a, ["-map".to_string(), format!("0:{idx}")]);
            push(&mut a, ["-c", "copy"]);
        }
        (None, None) => push(&mut a, ["-c", "copy"]),
    }
    for (k, v) in &changes {
        push(&mut a, ["-metadata".to_string(), format!("{k}={v}")]);
        if per_stream_tags {
            push(&mut a, ["-metadata:s:a:0".to_string(), format!("{k}={v}")]);
        }
    }
    if ext == "mp3" {
        push(&mut a, ["-id3v2_version", "3"]);
    }
    a.push(tmp.clone().into());

    let result = run_ffmpeg_quiet(a).await;
    if let Some(f) = &chapter_file {
        let _ = tokio::fs::remove_file(f).await;
    }
    if let Err(e) = result {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e);
    }
    if mp4 && (!custom.is_empty() || mp4_cover.is_some()) {
        let tmp2 = tmp.clone();
        let result = tokio::task::spawn_blocking(move || write_mp4_tags(&tmp2, &custom, mp4_cover.as_deref()))
            .await
            .map_err(|e| e.to_string())
            .and_then(|r| r);
        if let Err(e) = result {
            let _ = tokio::fs::remove_file(&tmp).await;
            return Err(e);
        }
    }
    tokio::fs::rename(&tmp, &path).await.map_err(|e| {
        let _ = std::fs::remove_file(&tmp);
        format!("could not replace original: {e}")
    })
}

// ---------------------------------------------------------------------------
// Conversion to M4B
// ---------------------------------------------------------------------------

pub struct ConvertJob<'a> {
    pub input: &'a Path,
    pub output: &'a Path,
    pub bitrate: Bitrate,
    pub channels: Channels,
    pub sample_rate: SampleRate,
}

pub fn convert_args(job: &ConvertJob) -> Vec<OsString> {
    let mut a: Vec<OsString> = Vec::new();
    push(&mut a, ["-i"]);
    a.push(job.input.into());
    // The cover is added afterwards with write_mp4_tags (see there for why).
    push(&mut a, ["-map", "0:a:0"]);
    push(&mut a, ["-c:a".to_string(), "aac".to_string(), "-b:a".to_string(), format!("{}k", job.bitrate.0)]);
    match job.channels {
        Channels::Auto => {}
        Channels::Mono => push(&mut a, ["-ac", "1"]),
        Channels::Stereo => push(&mut a, ["-ac", "2"]),
    }
    if let SampleRate::Hz(hz) = job.sample_rate {
        push(&mut a, ["-ar".to_string(), hz.to_string()]);
    }
    push(&mut a, ["-map_metadata", "0", "-map_chapters", "0", "-metadata", "media_type=2"]);
    push(&mut a, ["-movflags", "+faststart", "-f", "ipod"]);
    a.push(job.output.into());
    a
}

// ---------------------------------------------------------------------------
// Merging into a chapterized M4B
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Chapter {
    pub title: String,
    pub start_ms: u64,
    pub end_ms: u64,
}

pub struct MergeJob<'a> {
    pub inputs: Vec<&'a Path>,
    pub chapters: Vec<Chapter>,
    pub tags: Vec<(String, String)>,
    pub output: &'a Path,
    pub metadata_file: &'a Path,
    pub bitrate: Bitrate,
    /// Output channel count (1 or 2).
    pub channels: u32,
    pub sample_rate: u32,
}

fn escape_ffmeta(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '=' | ';' | '#' | '\\' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

pub fn ffmetadata(tags: &[(String, String)], chapters: &[Chapter]) -> String {
    let mut s = String::from(";FFMETADATA1\n");
    for (k, v) in tags {
        if !v.trim().is_empty() {
            s.push_str(&format!("{}={}\n", escape_ffmeta(k), escape_ffmeta(v)));
        }
    }
    for c in chapters {
        s.push_str("[CHAPTER]\nTIMEBASE=1/1000\n");
        s.push_str(&format!("START={}\nEND={}\n", c.start_ms, c.end_ms));
        s.push_str(&format!("title={}\n", escape_ffmeta(&c.title)));
    }
    s
}

/// Writes the ffmetadata file and returns the ffmpeg arguments.
pub fn merge_args(job: &MergeJob) -> std::io::Result<Vec<OsString>> {
    std::fs::write(job.metadata_file, ffmetadata(&job.tags, &job.chapters))?;

    let n = job.inputs.len();
    let mut a: Vec<OsString> = Vec::new();
    for input in &job.inputs {
        push(&mut a, ["-i"]);
        a.push((*input).into());
    }
    let meta_idx = n;
    push(&mut a, ["-f", "ffmetadata", "-i"]);
    a.push(job.metadata_file.into());
    let layout = if job.channels == 1 { "mono" } else { "stereo" };
    let mut graph = String::new();
    for i in 0..n {
        graph.push_str(&format!(
            "[{i}:a:0]aresample={sr},aformat=sample_fmts=fltp:channel_layouts={layout}[a{i}];",
            sr = job.sample_rate
        ));
    }
    for i in 0..n {
        graph.push_str(&format!("[a{i}]"));
    }
    graph.push_str(&format!("concat=n={n}:v=0:a=1[out]"));

    push(&mut a, ["-filter_complex".to_string(), graph]);
    push(&mut a, ["-map", "[out]"]);
    // The cover is added afterwards with write_mp4_tags (see there for why).
    push(&mut a, ["-c:a".to_string(), "aac".to_string(), "-b:a".to_string(), format!("{}k", job.bitrate.0)]);
    push(&mut a, [
        "-map_metadata".to_string(),
        meta_idx.to_string(),
        "-map_chapters".to_string(),
        meta_idx.to_string(),
    ]);
    push(&mut a, ["-metadata", "media_type=2", "-movflags", "+faststart", "-f", "ipod"]);
    a.push(job.output.into());
    Ok(a)
}

// ---------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------

/// "128 kbps", or empty when unknown.
pub fn fmt_bitrate(bits_per_sec: Option<u64>) -> String {
    match bits_per_sec {
        Some(b) if b > 0 => format!("{} kbps", (b as f64 / 1000.0).round() as u64),
        _ => String::new(),
    }
}

pub fn fmt_duration(secs: f64) -> String {
    let total = secs.max(0.0).round() as u64;
    let (h, m, s) = (total / 3600, (total / 60) % 60, total % 60);
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m}:{s:02}")
    }
}

/// Natural ordering: "Chapter 2" < "Chapter 10".
pub fn natural_cmp(a: &str, b: &str) -> std::cmp::Ordering {
    use std::cmp::Ordering;
    let (mut ai, mut bi) = (a.chars().peekable(), b.chars().peekable());
    loop {
        match (ai.peek().copied(), bi.peek().copied()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(x), Some(y)) if x.is_ascii_digit() && y.is_ascii_digit() => {
                let mut na = String::new();
                while let Some(c) = ai.peek().copied().filter(|c| c.is_ascii_digit()) {
                    na.push(c);
                    ai.next();
                }
                let mut nb = String::new();
                while let Some(c) = bi.peek().copied().filter(|c| c.is_ascii_digit()) {
                    nb.push(c);
                    bi.next();
                }
                let (ta, tb) = (na.trim_start_matches('0'), nb.trim_start_matches('0'));
                let ord = ta.len().cmp(&tb.len()).then_with(|| ta.cmp(tb));
                if ord != Ordering::Equal {
                    return ord;
                }
            }
            (Some(x), Some(y)) => {
                let ord = x.to_lowercase().cmp(y.to_lowercase());
                if ord != Ordering::Equal {
                    return ord;
                }
                ai.next();
                bi.next();
            }
        }
    }
}

pub fn collect_audio_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    let mut paths: Vec<PathBuf> = entries.filter_map(|e| e.ok().map(|e| e.path())).collect();
    paths.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
    for p in paths {
        if p.is_dir() {
            collect_audio_files(&p, out);
        } else if is_audio(&p) {
            out.push(p);
        }
    }
}

pub fn temp_path(name: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!("abmt-{}-{nanos}-{name}", std::process::id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn natural_order() {
        let mut v = vec!["Chapter 10", "chapter 2", "Chapter 1", "Chapter 02b"];
        v.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(v, vec!["Chapter 1", "chapter 2", "Chapter 02b", "Chapter 10"]);
    }

    #[test]
    fn ffmeta_escaping() {
        let s = ffmetadata(
            &[("title".into(), "A=B; #1".into())],
            &[Chapter { title: "One\\Two".into(), start_ms: 0, end_ms: 10 }],
        );
        assert!(s.contains("title=A\\=B\\; \\#1\n"));
        assert!(s.contains("title=One\\\\Two\n"));
    }
}

#[cfg(test)]
mod io_tests {
    use super::*;

    /// Convert-tab pipeline on a long book (set REPRO_CONVERT_SRC): re-encode,
    /// then cover + custom tags via lofty. Chapters must survive intact.
    #[test]
    #[ignore]
    fn convert_long_book_keeps_chapters_and_cover() {
        let Some(src) = std::env::var_os("REPRO_CONVERT_SRC") else { return };
        let src = PathBuf::from(src);
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let before = rt.block_on(probe(src.clone())).unwrap();
        let out = temp_path("converted.m4b");
        let args = convert_args(&ConvertJob { input: &src, output: &out, bitrate: Bitrate(48), channels: Channels::Auto, sample_rate: SampleRate::Auto });
        let status = std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-nostdin"]).args(&args).status().unwrap();
        assert!(status.success());
        let cover = before.cover_stream.and_then(|i| extract_cover_blocking(&src, i));
        assert!(cover.is_some(), "source has a cover");
        write_mp4_tags(&out, &mp4_custom_tags(&before.tags, &[]), cover.as_deref()).unwrap();
        let after = rt.block_on(probe(out.clone())).unwrap();
        assert_eq!(after.chapter_list.len(), before.chapter_list.len());
        for (a, b) in before.chapter_list.iter().zip(&after.chapter_list) {
            assert_eq!(a.title, b.title);
            assert!((a.start - b.start).abs() < 0.1 && (a.end - b.end).abs() < 0.1, "{a:?} vs {b:?}");
        }
        assert!(after.cover_stream.is_some(), "cover kept");
        assert_eq!(after.tags.get("media_type").map(String::as_str), Some("2"));
        eprintln!("converted {} chapters OK, cover kept, {:.0} s", after.chapter_list.len(), after.duration);
        std::fs::remove_file(&out).ok();
    }

    /// Merge adds the cover through lofty (no picture stream in ffmpeg).
    #[test]
    #[ignore]
    fn merge_embeds_cover_without_a_picture_stream() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-audio");
        let out = temp_path("merged.m4b");
        let meta = temp_path("merge-meta.txt");
        let a = dir.join("moose2.flac");
        let b = dir.join("moose3.opus");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        let (pa, pb) = (rt.block_on(probe(a.clone())).unwrap(), rt.block_on(probe(b.clone())).unwrap());
        let ms = |d: f64| (d * 1000.0) as u64;
        let job = MergeJob {
            inputs: vec![&a, &b],
            chapters: vec![
                Chapter { title: "A".into(), start_ms: 0, end_ms: ms(pa.duration) },
                Chapter { title: "B".into(), start_ms: ms(pa.duration), end_ms: ms(pa.duration + pb.duration) },
            ],
            tags: vec![("title".into(), "Merged".into()), ("asin".into(), "B000000001".into())],
            output: &out,
            metadata_file: &meta,
            bitrate: Bitrate(64),
            channels: 2,
            sample_rate: 44100,
        };
        let args = merge_args(&job).unwrap();
        assert!(!args.iter().any(|x| x == "attached_pic"), "no picture stream through ffmpeg");
        assert!(std::process::Command::new("ffmpeg").args(["-v", "error", "-y", "-nostdin"]).args(&args).status().unwrap().success());
        let cover = std::fs::read(dir.join("cover.jpg")).unwrap();
        write_mp4_tags(&out, &[("asin".into(), "B000000001".into())], Some(&cover)).unwrap();
        let after = rt.block_on(probe(out.clone())).unwrap();
        assert!(after.cover_stream.is_some(), "cover embedded");
        assert_eq!(after.chapter_list.iter().map(|c| c.title.as_str()).collect::<Vec<_>>(), ["A", "B"]);
        assert_eq!(after.tags.get("asin").map(String::as_str), Some("B000000001"));
        std::fs::remove_file(&out).ok();
        std::fs::remove_file(&meta).ok();
    }

    /// Writes, renames and removes chapters in each format: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn chapters_round_trip_in_each_format() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-audio");
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        for name in ["Audiobook.m4b", "moose1.mp3", "moose3.opus"] {
            let ext = Path::new(name).extension().unwrap().to_str().unwrap();
            let path = temp_path(&format!("chap.{ext}"));
            std::fs::copy(dir.join(name), &path).unwrap();
            rt.block_on(async {
                let before = probe(path.clone()).await.unwrap();
                let half = (before.duration * 500.0) as u64;
                let total = (before.duration * 1000.0) as u64;
                let chapters = vec![
                    Chapter { title: "Opening: A=B; #1".into(), start_ms: 0, end_ms: half },
                    Chapter { title: "Ending".into(), start_ms: half, end_ms: total },
                ];
                write_metadata(path.clone(), vec![], before.tags.clone(), None, before.cover_stream, Some(chapters))
                    .await
                    .unwrap_or_else(|e| panic!("{name}: {e}"));
                let after = probe(path.clone()).await.unwrap();
                let titles: Vec<&str> = after.chapter_list.iter().map(|c| c.title.as_str()).collect();
                assert_eq!(titles, ["Opening: A=B; #1", "Ending"], "{name}: {:?}", after.chapter_list);
                assert!((after.chapter_list[1].start - half as f64 / 1000.0).abs() < 0.05, "{name}: {:?}", after.chapter_list);
                assert!((after.duration - before.duration).abs() < 0.1, "{name}: audio changed");
                for (k, v) in &before.tags {
                    assert_eq!(after.tags.get(k), Some(v), "{name}: tag {k} lost");
                }
                write_metadata(path.clone(), vec![], after.tags.clone(), None, after.cover_stream, Some(vec![]))
                    .await
                    .unwrap();
                let cleared = probe(path.clone()).await.unwrap();
                assert_eq!(cleared.chapter_list.len(), 0, "{name}: chapters not removed");
                eprintln!("{name:<14} ok: wrote 2 chapters, read back, removed");
            });
            std::fs::remove_file(&path).unwrap();
        }
        // FLAC and WAV can't hold chapters: refused up front, file untouched.
        let flac = dir.join("moose2.flac");
        let err = rt.block_on(write_metadata(flac, vec![], Default::default(), None, None, Some(vec![]))).unwrap_err();
        assert!(err.contains("can't store chapters"), "{err}");
        let wav = temp_path("chap.wav");
        std::process::Command::new("ffmpeg").args(["-v", "error", "-f", "lavfi", "-i", "sine=d=1", "-y"]).arg(&wav).status().unwrap();
        let err = rt.block_on(write_metadata(wav.clone(), vec![], Default::default(), None, None, Some(vec![]))).unwrap_err();
        assert!(err.contains("can't store chapters"), "{err}");
        std::fs::remove_file(&wav).unwrap();
    }

    /// Needs ffmpeg/ffprobe and test-audio/Audiobook.m4b: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn m4b_custom_tags_survive_ffmpeg_rewrite() {
        let src = Path::new(env!("CARGO_MANIFEST_DIR")).join("test-audio/Audiobook.m4b");
        let path = temp_path("tagtest.m4b");
        std::fs::copy(&src, &path).unwrap();
        let rt = tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap();
        rt.block_on(async {
            let before = probe(path.clone()).await.unwrap();
            let changes = vec![
                ("album".to_string(), "Book Title".to_string()),
                ("asin".to_string(), "B08G9PRS1K".to_string()),
                ("series".to_string(), "Saga".to_string()),
            ];
            write_metadata(path.clone(), changes, before.tags.clone(), None, before.cover_stream, None).await.unwrap();
            let mid = probe(path.clone()).await.unwrap();
            assert_eq!(mid.tags.get("asin").map(String::as_str), Some("B08G9PRS1K"), "{:?}", mid.tags);
            assert_eq!(mid.tags.get("album").map(String::as_str), Some("Book Title"));
            // A later ffmpeg-only edit must keep the custom tags.
            write_metadata(path.clone(), vec![("artist".into(), "Someone".into())], mid.tags.clone(), None, mid.cover_stream, None)
                .await
                .unwrap();
            let after = probe(path.clone()).await.unwrap();
            assert_eq!(after.tags.get("asin").map(String::as_str), Some("B08G9PRS1K"), "{:?}", after.tags);
            assert_eq!(after.tags.get("series").map(String::as_str), Some("Saga"));
            assert_eq!(after.tags.get("artist").map(String::as_str), Some("Someone"));
            assert_eq!(after.chapters, before.chapters);
            assert_eq!(after.tags.get("media_type"), before.tags.get("media_type"), "audiobook flag must survive");
        });
        std::fs::remove_file(&path).unwrap();
    }
}
