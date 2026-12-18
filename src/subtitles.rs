use crate::i18n::{tr, Lang};
use encoding_rs::{EUC_KR, UTF_16BE, UTF_16LE};
use serde::Deserialize;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::mpsc::Sender;

#[derive(Debug, Clone)]
pub struct SubtitleLine {
    /// Start time in seconds; `None` for plain lyric lines without a timestamp.
    /// Such lines are kept in their original position for display but never
    /// become active or seek targets.
    pub start_secs: Option<f64>,
    /// Optional end time in seconds (present in SRT/VTT; inferred from next line in LRC)
    pub end_secs: Option<f64>,
    /// Display text
    pub text: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SubtitleSource {
    None,
    SidecarFile(PathBuf),
    CachedLrc(PathBuf),
    OnlineSynced,
    EmbeddedSynced,
    EmbeddedUnsynced,
    ManualFile(PathBuf),
}

impl SubtitleSource {
    pub fn label(&self, lang: Lang) -> String {
        match self {
            SubtitleSource::None => tr(lang, "src_none").to_string(),
            SubtitleSource::SidecarFile(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned());
                tr(lang, "src_sidecar").replace("{name}", &name)
            }
            SubtitleSource::CachedLrc(_) => tr(lang, "src_cached").to_string(),
            SubtitleSource::OnlineSynced => tr(lang, "src_online").to_string(),
            SubtitleSource::EmbeddedSynced => tr(lang, "src_embedded_synced").to_string(),
            SubtitleSource::EmbeddedUnsynced => tr(lang, "src_embedded_plain").to_string(),
            SubtitleSource::ManualFile(p) => {
                let name = p
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_else(|| p.to_string_lossy().into_owned());
                tr(lang, "src_manual").replace("{name}", &name)
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SubtitleTrack {
    pub lines: Vec<SubtitleLine>,
    pub is_synced: bool,
    pub source: SubtitleSource,
    /// Offset from [offset:ms] tag in LRC (milliseconds)
    pub file_offset_ms: i64,
}

impl Default for SubtitleSource {
    fn default() -> Self {
        SubtitleSource::None
    }
}

impl SubtitleTrack {
    pub fn is_empty(&self) -> bool {
        self.lines.is_empty()
    }

    /// Serialize lyrics into an LRC string (with optional `[offset:ms]`) or plain text
    pub fn to_lrc_string(&self) -> String {
        if self.is_synced {
            let mut out = String::new();
            if self.file_offset_ms != 0 {
                out.push_str(&format!("[offset:{}]\n", self.file_offset_ms));
            }
            for (i, line) in self.lines.iter().enumerate() {
                if i > 0 {
                    out.push('\n');
                }
                match line.start_secs {
                    Some(ts) => out.push_str(&format!("[{}]{}", format_timestamp(ts), line.text)),
                    None => out.push_str(&line.text),
                }
            }
            out
        } else {
            self.lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        }
    }

    /// Format current lyrics as editable text (LRC timestamps if synced, else plain lines)
    pub fn to_editable_text(&self) -> String {
        if self.is_synced {
            self.lines
                .iter()
                .map(|l| match l.start_secs {
                    Some(ts) => format!("[{}]{}", format_timestamp(ts), l.text),
                    None => l.text.clone(),
                })
                .collect::<Vec<_>>()
                .join("\n")
        } else {
            self.lines
                .iter()
                .map(|l| l.text.as_str())
                .collect::<Vec<_>>()
                .join("\n")
        }
    }

    /// Parse user-edited lyrics text (auto-detecting `[mm:ss.xx]` LRC vs plain lyrics)
    pub fn parse_from_editor_text(raw: &str) -> SubtitleTrack {
        let parsed = parse_lrc(raw);
        if parsed.is_synced && !parsed.is_empty() {
            return parsed;
        }
        let lines: Vec<SubtitleLine> = raw
            .lines()
            .map(|l| SubtitleLine {
                start_secs: None,
                end_secs: None,
                text: l.trim_end().to_string(),
            })
            .collect();
        SubtitleTrack {
            lines,
            is_synced: false,
            source: SubtitleSource::None,
            file_offset_ms: 0,
        }
    }

    /// Returns the index of the currently active subtitle line for `position_secs`
    /// with user-specified `user_offset_ms` applied.
    ///
    /// Lines keep their original file order (plain lines without timestamps may
    /// be interleaved), so the active line is the timestamped line with the
    /// greatest start time <= t. Plain lines never become active.
    pub fn active_line_index(&self, position_secs: f64, user_offset_ms: i64) -> Option<usize> {
        if self.lines.is_empty() || !self.is_synced {
            return None;
        }
        let total_offset_secs = (self.file_offset_ms + user_offset_ms) as f64 / 1000.0;
        let t = position_secs + total_offset_secs;

        let mut active: Option<usize> = None;
        let mut best_start = f64::NEG_INFINITY;
        for (i, line) in self.lines.iter().enumerate() {
            if let Some(start) = line.start_secs {
                if start <= t && start > best_start {
                    best_start = start;
                    active = Some(i);
                }
            }
        }

        // If the chosen line has an explicit end_secs and we're past it, return None
        if let Some(idx) = active {
            if let Some(end) = self.lines[idx].end_secs {
                if t > end {
                    return None;
                }
            }
        }
        active
    }

    /// Returns the active line index for both synced tracks (exact timestamp)
    /// and unsynced embedded lyrics (estimated from playback progress `pos / duration`).
    pub fn active_line_index_with_fallback(
        &self,
        position_secs: f64,
        duration_secs: f64,
        user_offset_ms: i64,
    ) -> Option<usize> {
        if self.lines.is_empty() {
            return None;
        }
        if self.is_synced {
            return self.active_line_index(position_secs, user_offset_ms);
        }
        if duration_secs <= 1.0 {
            return Some(0);
        }
        let non_empty: Vec<usize> = self
            .lines
            .iter()
            .enumerate()
            .filter(|(_, l)| !l.text.trim().is_empty())
            .map(|(i, _)| i)
            .collect();
        if non_empty.is_empty() {
            return None;
        }
        let offset_secs = user_offset_ms as f64 / 1000.0;
        let t = (position_secs + offset_secs).clamp(0.0, duration_secs);
        let frac = (t / duration_secs).clamp(0.0, 0.9999);
        let pick = (frac * non_empty.len() as f64) as usize;
        non_empty.get(pick.min(non_empty.len() - 1)).copied()
    }
}

/// Decode raw bytes with BOM / UTF-8 / EUC-KR(CP949) fallback
pub fn decode_text_bytes(bytes: &[u8]) -> String {
    if bytes.starts_with(&[0xEF, 0xBB, 0xBF]) {
        return String::from_utf8_lossy(&bytes[3..]).into_owned();
    }
    if bytes.starts_with(&[0xFF, 0xFE]) {
        let (cow, _, _) = UTF_16LE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if bytes.starts_with(&[0xFE, 0xFF]) {
        let (cow, _, _) = UTF_16BE.decode(&bytes[2..]);
        return cow.into_owned();
    }
    if let Ok(s) = std::str::from_utf8(bytes) {
        return s.to_string();
    }
    // Fallback for Korean Windows legacy CP949 / EUC-KR subtitle files
    let (cow, _, _) = EUC_KR.decode(bytes);
    cow.into_owned()
}

/// Find sidecar subtitle file (.lrc, .srt, .vtt, .txt) next to an audio file
pub fn find_sidecar_subtitle(audio_path: &Path) -> Option<PathBuf> {
    for ext in SIDECAR_EXTENSIONS {
        let candidate = audio_path.with_extension(ext);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

/// Parse lyrics embedded in file metadata: synced LRC/SRT when timestamps exist,
/// otherwise plain lines. No sidecar or cache involvement.
pub fn parse_embedded_lyrics(text: &str) -> SubtitleTrack {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return SubtitleTrack::default();
    }
    let mut lrc = parse_lrc(trimmed);
    if lrc.is_synced && !lrc.is_empty() {
        lrc.source = SubtitleSource::EmbeddedSynced;
        return lrc;
    }
    let mut srt = parse_srt_or_vtt(trimmed);
    if srt.is_synced && !srt.is_empty() {
        srt.source = SubtitleSource::EmbeddedSynced;
        return srt;
    }
    let plain = parse_plain_lyrics(trimmed);
    if plain.is_empty() {
        return SubtitleTrack::default();
    }
    SubtitleTrack {
        lines: plain,
        is_synced: false,
        source: SubtitleSource::EmbeddedUnsynced,
        file_offset_ms: 0,
    }
}

/// Load subtitles for an audio track: prioritizes sidecar file, then embedded synced lyrics,
/// then cached LRC, then embedded unsynced lyrics.
pub fn load_subtitles_for_track(audio_path: &Path, embedded_lyrics: Option<&str>) -> SubtitleTrack {
    if let Some(sidecar) = find_sidecar_subtitle(audio_path) {
        if let Ok(mut track) = load_subtitle_file(&sidecar, Lang::Ko) {
            track.source = SubtitleSource::SidecarFile(sidecar);
            if !track.is_empty() {
                return track;
            }
        }
    }

    let mut embedded_unsynced: Option<SubtitleTrack> = None;
    if let Some(text) = embedded_lyrics {
        let embedded = parse_embedded_lyrics(text);
        if embedded.is_synced {
            return embedded;
        }
        if !embedded.is_empty() {
            embedded_unsynced = Some(embedded);
        }
    }

    // Check locally cached synced LRC from previous LRCLIB lookups
    let cache_path = lrc_cache_file_for(audio_path);
    if cache_path.is_file() {
        if let Ok(mut track) = load_subtitle_file(&cache_path, Lang::Ko) {
            track.source = SubtitleSource::CachedLrc(cache_path);
            if track.is_synced && !track.is_empty() {
                return track;
            }
        }
    }

    embedded_unsynced.unwrap_or_default()
}

/// Load a subtitle file explicitly from disk (.lrc, .srt, .vtt, .txt)
pub fn load_subtitle_file(path: &Path, lang: Lang) -> Result<SubtitleTrack, String> {
    let bytes =
        std::fs::read(path).map_err(|e| tr(lang, "err_sub_read").replace("{msg}", &e.to_string()))?;
    let content = decode_text_bytes(&bytes);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    let mut track = match ext.as_str() {
        "lrc" => parse_lrc(&content),
        "srt" | "vtt" => parse_srt_or_vtt(&content),
        _ => {
            let lrc = parse_lrc(&content);
            if lrc.is_synced && !lrc.is_empty() {
                lrc
            } else {
                let srt = parse_srt_or_vtt(&content);
                if srt.is_synced && !srt.is_empty() {
                    srt
                } else {
                    SubtitleTrack {
                        lines: parse_plain_lyrics(&content),
                        is_synced: false,
                        source: SubtitleSource::ManualFile(path.to_path_buf()),
                        file_offset_ms: 0,
                    }
                }
            }
        }
    };

    if track.is_empty() && !content.trim().is_empty() {
        track.lines = parse_plain_lyrics(&content);
        track.is_synced = false;
    }
    track.source = SubtitleSource::ManualFile(path.to_path_buf());
    Ok(track)
}

/// Sidecar subtitle extensions recognized next to an audio file.
pub const SIDECAR_EXTENSIONS: [&str; 4] = ["lrc", "srt", "vtt", "txt"];

/// Parse LRC format (supports [mm:ss.xx], [mm:ss.xxx], [mm:ss], multiple tags per line, [offset:ms])
pub fn parse_lrc(content: &str) -> SubtitleTrack {
    let mut lines: Vec<SubtitleLine> = Vec::new();
    let mut file_offset_ms: i64 = 0;

    for raw_line in content.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }

        // Check for [offset:...] metadata tag
        if let Some(rest) = line.strip_prefix("[offset:") {
            if let Some(val_str) = rest.strip_suffix(']') {
                if let Ok(ms) = val_str.trim().parse::<i64>() {
                    file_offset_ms = ms;
                }
            }
            continue;
        }

        let mut timestamps: Vec<f64> = Vec::new();
        let mut cursor = line;

        while cursor.starts_with('[') {
            if let Some(close_idx) = cursor.find(']') {
                let tag = &cursor[1..close_idx];
                if let Some(secs) = parse_lrc_timestamp(tag) {
                    timestamps.push(secs);
                    cursor = &cursor[close_idx + 1..];
                } else {
                    // Non-timestamp tag like [ar:...], [ti:...], skip entire line if no timestamps yet
                    if timestamps.is_empty() {
                        cursor = "";
                    }
                    break;
                }
            } else {
                break;
            }
        }

        if !timestamps.is_empty() {
            let text = strip_enhanced_lrc_tags(cursor.trim());
            for ts in timestamps {
                lines.push(SubtitleLine {
                    start_secs: Some(ts),
                    end_secs: None,
                    text: text.clone(),
                });
            }
        } else if !line.starts_with('[') {
            // Plain lyric line without a timestamp: keep it in its original
            // position (metadata tags like [ar:...] are still skipped above).
            lines.push(SubtitleLine {
                start_secs: None,
                end_secs: None,
                text: line.to_string(),
            });
        }
    }

    // Never reorder: lines are displayed and stored in their original order.
    let is_synced = lines.iter().any(|l| l.start_secs.is_some());
    SubtitleTrack {
        lines,
        is_synced,
        source: SubtitleSource::None,
        file_offset_ms,
    }
}

fn parse_lrc_timestamp(tag: &str) -> Option<f64> {
    let tag = tag.trim();
    let (min_str, sec_part) = tag.split_once(':')?;
    let mins: f64 = min_str.trim().parse().ok()?;
    let sec_part = sec_part.replace(',', ".");
    let secs: f64 = sec_part.trim().parse().ok()?;
    if mins < 0.0 || secs < 0.0 {
        return None;
    }
    Some(mins * 60.0 + secs)
}

/// Remove inline enhanced LRC word timestamps like `<00:12.34>`
fn strip_enhanced_lrc_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut chars = input.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '<' {
            let mut buf = String::new();
            let mut closed = false;
            for inner in chars.by_ref() {
                if inner == '>' {
                    closed = true;
                    break;
                }
                buf.push(inner);
            }
            if closed && parse_lrc_timestamp(&buf).is_some() {
                continue;
            } else {
                out.push('<');
                out.push_str(&buf);
                if closed {
                    out.push('>');
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// Parse SRT and WebVTT subtitle formats
pub fn parse_srt_or_vtt(content: &str) -> SubtitleTrack {
    let mut lines: Vec<SubtitleLine> = Vec::new();
    let normalized = content.replace("\r\n", "\n").replace('\r', "\n");

    for block in normalized.split("\n\n") {
        let block_lines: Vec<&str> = block.lines().map(|l| l.trim()).collect();
        if block_lines.is_empty() {
            continue;
        }

        // Find the line containing `-->`
        let arrow_pos = block_lines.iter().position(|l| l.contains("-->"));
        let Some(idx) = arrow_pos else {
            continue;
        };

        let timing_line = block_lines[idx];
        let Some((start_str, rest)) = timing_line.split_once("-->") else {
            continue;
        };
        // VTT may have cue settings after end timestamp (e.g. `align:start`)
        let end_str = rest.split_whitespace().next().unwrap_or("");

        let (Some(start_secs), Some(end_secs)) = (
            parse_srt_vtt_timestamp(start_str.trim()),
            parse_srt_vtt_timestamp(end_str.trim()),
        ) else {
            continue;
        };

        let text_lines: Vec<String> = block_lines[idx + 1..]
            .iter()
            .filter(|l| !l.is_empty())
            .map(|l| strip_simple_html_tags(l))
            .collect();

        if !text_lines.is_empty() {
            lines.push(SubtitleLine {
                start_secs: Some(start_secs),
                end_secs: Some(end_secs),
                text: text_lines.join("\n"),
            });
        }
    }

    // Never reorder: cues are displayed in their original file order.
    let is_synced = !lines.is_empty();
    SubtitleTrack {
        lines,
        is_synced,
        source: SubtitleSource::None,
        file_offset_ms: 0,
    }
}

fn parse_srt_vtt_timestamp(s: &str) -> Option<f64> {
    let s = s.replace(',', ".");
    let parts: Vec<&str> = s.split(':').collect();
    match parts.len() {
        3 => {
            let h: f64 = parts[0].trim().parse().ok()?;
            let m: f64 = parts[1].trim().parse().ok()?;
            let sec: f64 = parts[2].trim().parse().ok()?;
            Some(h * 3600.0 + m * 60.0 + sec)
        }
        2 => {
            let m: f64 = parts[0].trim().parse().ok()?;
            let sec: f64 = parts[1].trim().parse().ok()?;
            Some(m * 60.0 + sec)
        }
        _ => None,
    }
}

fn strip_simple_html_tags(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_tag = false;
    for c in input.chars() {
        match c {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(c),
            _ => {}
        }
    }
    out
}

fn parse_plain_lyrics(content: &str) -> Vec<SubtitleLine> {
    content
        .lines()
        .map(|l| SubtitleLine {
            start_secs: None,
            end_secs: None,
            text: l.trim_end().to_string(),
        })
        .collect()
}

pub fn format_timestamp(secs: f64) -> String {
    let secs = secs.max(0.0);
    let total_secs = secs as u64;
    let mins = total_secs / 60;
    let rem_secs = total_secs % 60;
    let hundredths = ((secs - total_secs as f64) * 100.0) as u64;
    format!("{:02}:{:02}.{:02}", mins, rem_secs, hundredths)
}

pub fn lrc_cache_file_for(audio_path: &Path) -> PathBuf {
    let mut hasher = DefaultHasher::new();
    audio_path.to_string_lossy().to_lowercase().hash(&mut hasher);
    let hash = hasher.finish();
    if let Ok(appdata) = std::env::var("APPDATA") {
        let dir = PathBuf::from(appdata).join(crate::APPDATA_DIR).join("lrc_cache");
        let _ = std::fs::create_dir_all(&dir);
        return dir.join(format!("{:016x}.lrc", hash));
    }
    PathBuf::from(format!("lrc_cache_{:016x}.lrc", hash))
}

/// Save a synced SubtitleTrack as a `.lrc` file right next to the audio file
pub fn save_lrc_sidecar(
    audio_path: &Path,
    track: &SubtitleTrack,
    lang: Lang,
) -> Result<PathBuf, String> {
    if !track.is_synced || track.lines.is_empty() {
        return Err(tr(lang, "err_no_synced").to_string());
    }
    let out_path = audio_path.with_extension("lrc");
    let mut buf = String::new();
    if track.file_offset_ms != 0 {
        buf.push_str(&format!("[offset:{}]\n", track.file_offset_ms));
    }
    for line in &track.lines {
        match line.start_secs {
            Some(ts) => buf.push_str(&format!("[{}]{}\n", format_timestamp(ts), line.text)),
            None => {
                buf.push_str(&line.text);
                buf.push('\n');
            }
        }
    }
    std::fs::write(&out_path, &buf)
        .map_err(|e| tr(lang, "err_lrc_save").replace("{msg}", &e.to_string()))?;
    // Update cache so stale LRCLIB cache never shadows user edits
    let cache_path = lrc_cache_file_for(audio_path);
    let _ = std::fs::write(&cache_path, &buf);
    Ok(out_path)
}

/// Save either synced `.lrc` or plain `.txt` lyrics sidecar next to the audio file
pub fn save_lyrics_sidecar(
    audio_path: &Path,
    track: &SubtitleTrack,
    lang: Lang,
) -> Result<PathBuf, String> {
    if track.lines.is_empty() {
        return Err(tr(lang, "err_no_lyrics").to_string());
    }
    if track.is_synced {
        return save_lrc_sidecar(audio_path, track, lang);
    }
    let out_path = audio_path.with_extension("txt");
    let body: String = track
        .lines
        .iter()
        .map(|l| l.text.as_str())
        .collect::<Vec<_>>()
        .join("\n");
    std::fs::write(&out_path, body.as_bytes())
        .map_err(|e| tr(lang, "err_lyrics_save").replace("{msg}", &e.to_string()))?;
    Ok(out_path)
}

pub struct LyricsFetchResult {
    pub audio_path: PathBuf,
    pub track: Option<SubtitleTrack>,
    pub message: String,
}

#[derive(Deserialize)]
struct LrcLibRecord {
    #[serde(rename = "syncedLyrics")]
    synced_lyrics: Option<String>,
    duration: Option<f64>,
}

// NetEase Cloud Music unofficial API shapes (verified against the live API).
#[derive(Deserialize)]
struct NetEaseSearchResponse {
    result: Option<NetEaseSearchResult>,
}

#[derive(Deserialize)]
struct NetEaseSearchResult {
    songs: Option<Vec<NetEaseSong>>,
}

#[derive(Deserialize)]
struct NetEaseSong {
    id: i64,
    /// Duration in milliseconds
    duration: Option<i64>,
}

#[derive(Deserialize)]
struct NetEaseLyricResponse {
    lrc: Option<NetEaseLrc>,
}

#[derive(Deserialize)]
struct NetEaseLrc {
    lyric: Option<String>,
}

/// Clean noisy track titles/artists (e.g. "Artist - Album_01 - Song (Feat. X)") for better LRCLIB matching
fn clean_query_part(s: &str) -> String {
    let mut out = s.trim().to_string();
    // Strip common "(Prod. ...)" or "[Explicit]" suffixes
    for marker in ["[Explicit]", "[explicit]", "(Explicit)"] {
        out = out.replace(marker, "");
    }
    out.trim().to_string()
}

/// Fetch millisecond-accurate synced LRC from LRCLIB in a background thread and cache locally
pub fn fetch_synced_lyrics_async(
    audio_path: PathBuf,
    title: String,
    artist: String,
    album: String,
    duration_secs: f64,
    tx: Sender<LyricsFetchResult>,
    lang: Lang,
) {
    std::thread::spawn(move || {
        let clean_title = clean_query_part(&title);
        let clean_artist = clean_query_part(&artist);
        let clean_album = clean_query_part(&album);

        let agent = ureq::AgentBuilder::new()
            .timeout(std::time::Duration::from_secs(8))
            .user_agent("AppleMusicRustPlayer/0.2")
            .build();

        let mut synced_lrc: Option<String> = None;

        // 1. Exact lookup via /api/get when artist & title are available
        if !clean_title.is_empty() && !clean_artist.is_empty() {
            let mut req = agent
                .get("https://lrclib.net/api/get")
                .query("track_name", &clean_title)
                .query("artist_name", &clean_artist);
            if !clean_album.is_empty() {
                req = req.query("album_name", &clean_album);
            }
            if duration_secs > 1.0 {
                req = req.query("duration", &format!("{}", duration_secs.round() as u64));
            }
            if let Ok(resp) = req.call() {
                if let Ok(rec) = resp.into_json::<LrcLibRecord>() {
                    if let Some(lrc) = rec.synced_lyrics {
                        if !lrc.trim().is_empty() {
                            synced_lrc = Some(lrc);
                        }
                    }
                }
            }
        }

        let q = if clean_artist.is_empty() {
            clean_title.clone()
        } else {
            format!("{} {}", clean_artist, clean_title)
        };

        // 2. Fallback search via /api/search picking closest duration match with syncedLyrics
        if synced_lrc.is_none() && !q.trim().is_empty() {
            if let Ok(resp) = agent.get("https://lrclib.net/api/search").query("q", &q).call() {
                if let Ok(list) = resp.into_json::<Vec<LrcLibRecord>>() {
                    let best = list
                        .into_iter()
                        .filter(|r| {
                            r.synced_lyrics
                                .as_ref()
                                .is_some_and(|s| !s.trim().is_empty())
                        })
                        .min_by(|a, b| {
                            let da = a
                                .duration
                                .map(|d| (d - duration_secs).abs())
                                .unwrap_or(9999.0);
                            let db = b
                                .duration
                                .map(|d| (d - duration_secs).abs())
                                .unwrap_or(9999.0);
                            da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                        });
                    if let Some(rec) = best {
                        synced_lrc = rec.synced_lyrics;
                    }
                }
            }
        }

        // 3. Last-resort fallback: NetEase Cloud Music (unofficial API, de facto
        // standard for open-source players; broader K-pop/C-pop coverage). Search,
        // then try synced LRC for the candidates closest to the track's duration.
        if synced_lrc.is_none() && !q.trim().is_empty() {
            let ne_agent = ureq::AgentBuilder::new()
                .timeout(std::time::Duration::from_secs(8))
                .user_agent("Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36")
                .build();
            if let Ok(resp) = ne_agent
                .get("https://music.163.com/api/search/get")
                .query("s", &q)
                .query("type", "1")
                .query("limit", "10")
                .call()
            {
                if let Ok(search) = resp.into_json::<NetEaseSearchResponse>() {
                    let mut songs = search.result.and_then(|r| r.songs).unwrap_or_default();
                    songs.sort_by(|a, b| {
                        let da = a
                            .duration
                            .map(|d| (d as f64 / 1000.0 - duration_secs).abs())
                            .unwrap_or(9999.0);
                        let db = b
                            .duration
                            .map(|d| (d as f64 / 1000.0 - duration_secs).abs())
                            .unwrap_or(9999.0);
                        da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                    });
                    for song in songs.into_iter().take(3) {
                        if let Ok(resp) = ne_agent
                            .get("https://music.163.com/api/song/lyric")
                            .query("id", &song.id.to_string())
                            .query("lv", "-1")
                            .query("kv", "-1")
                            .query("tv", "-1")
                            .call()
                        {
                            if let Ok(lrc_resp) = resp.into_json::<NetEaseLyricResponse>() {
                                if let Some(lrc) = lrc_resp.lrc.and_then(|l| l.lyric) {
                                    if !lrc.trim().is_empty() {
                                        synced_lrc = Some(lrc);
                                        break;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if let Some(raw_lrc) = synced_lrc {
            let mut parsed = parse_lrc(&raw_lrc);
            if parsed.is_synced && !parsed.is_empty() {
                let cache_path = lrc_cache_file_for(&audio_path);
                let _ = std::fs::write(&cache_path, &raw_lrc);
                parsed.source = SubtitleSource::OnlineSynced;
                let count = parsed.lines.len();
                let _ = tx.send(LyricsFetchResult {
                    audio_path,
                    track: Some(parsed),
                    message: tr(lang, "fetch_applied").replace("{count}", &count.to_string()),
                });
                return;
            }
        }

        let _ = tx.send(LyricsFetchResult {
            audio_path,
            track: None,
            message: tr(lang, "fetch_missed").to_string(),
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_lrc_and_lookup() {
        let sample = "[ti:Test]\n[offset:0]\n[00:01.50]첫 번째 줄\n[00:05.00][00:15.00]후렴구\n[00:10.25]<00:10.50>두 번째 줄";
        let track = parse_lrc(sample);
        assert!(track.is_synced);
        assert_eq!(track.lines.len(), 4);
        // Lines keep file order (NOT sorted by timestamp):
        //   idx0 = 1.5s 첫 번째 줄, idx1 = 5.0s 후렴구,
        //   idx2 = 15.0s 후렴구,   idx3 = 10.25s 두 번째 줄
        assert_eq!(track.lines[0].text, "첫 번째 줄");
        assert_eq!(track.lines[2].text, "후렴구");
        assert_eq!(track.lines[3].text, "두 번째 줄");
        // Lookup still follows timestamps: the active line is the one with the
        // greatest start <= t, regardless of its position in the file.
        assert_eq!(track.active_line_index(0.5, 0), None);
        assert_eq!(track.active_line_index(2.0, 0), Some(0));
        assert_eq!(track.active_line_index(6.0, 0), Some(1));
        assert_eq!(track.active_line_index(11.0, 0), Some(3));
        assert_eq!(track.active_line_index(16.0, 0), Some(2));
    }

    #[test]
    fn test_mixed_lrc_keeps_order_and_plain_lines_are_display_only() {
        // User case: plain lines between timestamped lines must keep their
        // original position, never become active, and survive a save round-trip.
        let sample = "[11:12.12]안녕하세요\n아니신가요\n[11:14.12]그래요";
        let track = parse_lrc(sample);
        assert!(track.is_synced);
        assert_eq!(track.lines.len(), 3);
        assert_eq!(track.lines[0].text, "안녕하세요");
        assert_eq!(track.lines[1].start_secs, None);
        assert_eq!(track.lines[1].text, "아니신가요");
        assert_eq!(track.lines[2].text, "그래요");

        // While "안녕하세요" is active, the plain line below it is not.
        assert_eq!(track.active_line_index(672.5, 0), Some(0));
        // Next timestamp jumps straight to "그래요".
        assert_eq!(track.active_line_index(674.5, 0), Some(2));
        // Before any timestamp: nothing active.
        assert_eq!(track.active_line_index(600.0, 0), None);

        // Saving and re-parsing keeps the plain line verbatim, in place.
        let saved = track.to_lrc_string();
        assert_eq!(saved, "[11:12.12]안녕하세요\n아니신가요\n[11:14.12]그래요");
        let reparsed = parse_lrc(&saved);
        assert_eq!(reparsed.lines.len(), 3);
        assert_eq!(reparsed.lines[1].start_secs, None);
        assert_eq!(reparsed.to_editable_text(), saved);
    }

    #[test]
    fn test_unsorted_lrc_is_not_reordered() {
        // Deliberately out-of-order timestamps: display order must stay as written.
        let track = parse_lrc("[00:10.00]두 번째\n[00:05.00]첫 번째");
        assert_eq!(track.lines[0].text, "두 번째");
        assert_eq!(track.lines[1].text, "첫 번째");
        // Lookup follows timestamps, not file position.
        assert_eq!(track.active_line_index(6.0, 0), Some(1));
        assert_eq!(track.active_line_index(11.0, 0), Some(0));
    }

    #[test]
    fn embedded_unsynced_lyrics_load_without_sidecar_or_cache() {
        let p = Path::new("C:\\RustMusicLyricsTest\\no_sidecar_track.flac");
        // No sidecar file exists for this path; no LRC cache either.

        // Plain multi-line lyrics
        let t = load_subtitles_for_track(p, Some("첫 번째 줄\n\n후렴구\n\n두 번째 줄"));
        assert!(!t.is_empty());
        assert!(!t.is_synced);
        assert_eq!(t.source, SubtitleSource::EmbeddedUnsynced);
        assert_eq!(t.lines.len(), 5); // blank lines preserved as separators
        assert!(t.active_line_index_with_fallback(30.0, 200.0, 0).is_some());

        // Lyrics with [Verse]/[Chorus] section headers (not timestamps)
        let t = load_subtitles_for_track(p, Some("[Verse 1]\n가사 one\n[Chorus]\n가사 two"));
        assert!(!t.is_empty(), "section-header lyrics must not vanish");
        assert!(!t.is_synced);

        // Single line
        let t = load_subtitles_for_track(p, Some("한 줄 가사"));
        assert!(!t.is_empty());
        assert!(!t.is_synced);
    }

    #[test]
    fn test_parse_srt() {
        let sample = "1\n00:00:01,000 --> 00:00:04,500\n안녕하세요\n\n2\n00:00:06,000 --> 00:00:09,000\n<i>두 번째</i> 자막\n";
        let track = parse_srt_or_vtt(sample);
        assert!(track.is_synced);
        assert_eq!(track.lines.len(), 2);
        assert_eq!(track.active_line_index(2.0, 0), Some(0));
        assert_eq!(track.active_line_index(5.0, 0), None);
        assert_eq!(track.active_line_index(7.0, 0), Some(1));
        assert_eq!(track.lines[1].text, "두 번째 자막");
    }

    #[test]
    fn netease_fallback_json_shapes_parse() {
        // Shapes captured from the live API (search + song/lyric endpoints).
        let search: NetEaseSearchResponse = serde_json::from_str(
            r#"{"result":{"songs":[{"id":2028319492,"name":"Dynamite (Live)",
                "duration":232124,"artists":[{"name":"BTS"}]}],
                "hasMore":true,"songCount":213},"code":200}"#,
        )
        .unwrap();
        let songs = search.result.unwrap().songs.unwrap();
        assert_eq!(songs[0].id, 2028319492);
        assert_eq!(songs[0].duration, Some(232124));

        let lyric: NetEaseLyricResponse =
            serde_json::from_str(r#"{"lrc":{"version":6,"lyric":"[00:19.43]Cos ah ah"},"code":200}"#)
                .unwrap();
        assert_eq!(lyric.lrc.unwrap().lyric.unwrap(), "[00:19.43]Cos ah ah");

        // Song without synced lyrics: `lrc` missing, or present but empty.
        let missing: NetEaseLyricResponse = serde_json::from_str(r#"{"code":200}"#).unwrap();
        assert!(missing.lrc.is_none());
        let blank: NetEaseLyricResponse =
            serde_json::from_str(r#"{"lrc":{"version":0,"lyric":""}}"#).unwrap();
        assert_eq!(blank.lrc.unwrap().lyric.unwrap(), "");

        // Malformed/partial payloads must not panic the fetch thread.
        let bad: Result<NetEaseSearchResponse, _> = serde_json::from_str(r#"{"code":404}"#);
        assert!(bad.is_ok()); // result: Option => missing field is fine
        assert!(bad.unwrap().result.is_none());
    }
}
