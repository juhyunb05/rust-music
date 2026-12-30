use crate::i18n::{tr, Lang};
use crate::subtitles::{decode_text_bytes, find_sidecar_subtitle, SIDECAR_EXTENSIONS};
use lofty::config::{ParseOptions, ParsingMode, WriteOptions};
use lofty::file::{AudioFile, TaggedFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey, ItemValue, Tag};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex};
use std::time::UNIX_EPOCH;
use walkdir::WalkDir;

pub const SUPPORTED_EXTENSIONS: &[&str] = &[
    "mp3", "flac", "wav", "ogg", "oga", "opus", "m4a", "aac", "aiff", "aif", "mp4",
];

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Track {
    pub path: PathBuf,
    pub format: String,
    pub file_size_bytes: u64,
    #[serde(default)]
    pub modified_secs: u64,
    /// Unix time when the track first entered the library (0 for old caches).
    #[serde(default)]
    pub added_secs: u64,

    // Standard metadata
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: Option<u32>,
    pub track_number: Option<u32>,
    pub disc_number: Option<u32>,
    pub composer: String,
    pub comment: String,
    pub embedded_lyrics: Option<String>,
    pub has_sidecar_subtitle: bool,
    /// ReplayGain track gain in dB, when tagged. Used for instant normalization
    /// instead of decoding the whole file to scan its peak.
    #[serde(default)]
    pub replaygain_gain_db: Option<f32>,

    // Audio technical properties
    pub duration_secs: f64,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,

    /// Every single metadata tag found in the file (key, value)
    pub all_tags: Vec<(String, String)>,

    /// Lowercased lyrics (embedded + sidecar if present) for fast search
    pub searchable_lyrics: String,
    /// Precomputed lowercased concatenation of ALL metadata for instant full-text search.
    /// Not cached to disk: pure duplication of the other fields, rebuilt after load.
    #[serde(skip)]
    pub search_blob: String,
}

/// Parse the leading decimal number from tag values like "05", "5/12", or "05/".
fn parse_leading_u32(s: &str) -> Option<u32> {
    let digits: String = s
        .trim()
        .trim_start_matches('\u{feff}')
        .chars()
        .take_while(|c| c.is_ascii_digit())
        .collect();
    digits.parse().ok()
}

/// Old cache entries may lack a parsed track/disc number even though the raw
/// tags are cached; derive it without re-reading the file.
fn fill_missing_numbers_from_tags(t: &mut Track) {
    for (k, v) in &t.all_tags {
        if t.track_number.is_none() {
            if k.starts_with("TrackNumber") {
                t.track_number = parse_leading_u32(v);
            } else if k.starts_with("TrackTotal") && v.contains('/') {
                t.track_number = parse_leading_u32(v);
            }
        }
        if t.disc_number.is_none() {
            if k.starts_with("DiscNumber") {
                t.disc_number = parse_leading_u32(v);
            } else if k.starts_with("DiscTotal") && v.contains('/') {
                t.disc_number = parse_leading_u32(v);
            }
        }
        if t.track_number.is_some() && t.disc_number.is_some() {
            break;
        }
    }
}

/// Read a file's tags/properties, falling back to header-only tag parsing when
/// lofty rejects malformed trailing metadata (e.g. a stray duplicate APE footer).
fn read_tagged_file_resilient(path: &Path, read_cover_art: bool) -> Option<TaggedFile> {
    let opts = |cover| {
        ParseOptions::new()
            .read_cover_art(cover)
            .parsing_mode(ParsingMode::Relaxed)
    };
    if let Ok(probe) = Probe::open(path) {
        if let Ok(tagged) = probe.options(opts(read_cover_art)).read() {
            return Some(tagged);
        }
    }

    let head = read_header_tagged_file(path, opts(read_cover_art))?;
    let mut props_file = Probe::open(path).ok().and_then(|probe| {
        probe
            .options(
                ParseOptions::new()
                    .read_tags(false)
                    .read_cover_art(false)
                    .parsing_mode(ParsingMode::Relaxed),
            )
            .read()
            .ok()
    });
    if let Some(ref mut tagged) = props_file {
        for tag in head.tags() {
            tagged.insert_tag(tag.clone());
        }
        return props_file;
    }
    if let Some(tagged) = read_trimmed_tagged_file(path, opts(read_cover_art)) {
        return Some(tagged);
    }
    Some(head)
}

fn read_trimmed_tagged_file(path: &Path, mut parse_opts: ParseOptions) -> Option<TaggedFile> {
    use std::io::Cursor;

    let mut bytes = std::fs::read(path).ok()?;
    let len = bytes.len();
    let mut trim = 0usize;
    if len >= 128 && &bytes[len - 128..len - 125] == b"TAG" {
        trim += 128;
    }
    let footer_end = len - trim;
    if footer_end >= 32 && &bytes[footer_end - 32..footer_end - 24] == b"APETAGEX" {
        trim += 32;
    } else if trim == 0 && len >= 32 && &bytes[len - 32..len - 24] == b"APETAGEX" {
        trim += 32;
    }
    if trim == 0 || trim >= len {
        return None;
    }
    bytes.truncate(len - trim);
    let probe = Probe::new(Cursor::new(bytes)).guess_file_type().ok()?;
    probe
        .options(parse_opts.read_properties(true).parsing_mode(ParsingMode::Relaxed))
        .read()
        .ok()
}

/// Parse only the leading ID3v2 tag (plus a small audio prefix) or, for other
/// formats, a bounded header prefix, so malformed trailing tags are not read.
fn read_header_tagged_file(path: &Path, mut parse_opts: ParseOptions) -> Option<TaggedFile> {
    use std::io::{Cursor, Read, Seek, SeekFrom};

    let mut file = std::fs::File::open(path).ok()?;
    let mut header = [0u8; 10];
    let header_read = file.read(&mut header).ok()?;
    let id3_len = if header_read == 10 && &header[..3] == b"ID3" {
        let size = ((header[6] as usize & 0x7f) << 21)
            | ((header[7] as usize & 0x7f) << 14)
            | ((header[8] as usize & 0x7f) << 7)
            | (header[9] as usize & 0x7f);
        size.saturating_add(10)
    } else {
        0
    };
    let file_len = file.metadata().map(|m| m.len() as usize).unwrap_or(0);
    let read_len = if id3_len > 0 {
        id3_len.saturating_add(4096)
    } else {
        4 * 1024 * 1024
    }
    .min(file_len);
    if read_len == 0 {
        return None;
    }
    file.seek(SeekFrom::Start(0)).ok()?;
    let mut bytes = vec![0u8; read_len];
    file.read_exact(&mut bytes).ok()?;
    let probe = Probe::new(Cursor::new(bytes)).guess_file_type().ok()?;
    probe
        .options(
            parse_opts
                .read_properties(false)
                .parsing_mode(ParsingMode::Relaxed),
        )
        .read()
        .ok()
}

impl Track {
    pub fn has_subtitles(&self) -> bool {
        self.has_sidecar_subtitle
            || self
                .embedded_lyrics
                .as_ref()
                .is_some_and(|s| !s.trim().is_empty())
    }

    /// Album identity: both the album name and its album artist must match.
    pub fn album_identity(&self) -> (&str, &str) {
        (self.album.trim(), self.album_artist.trim())
    }

    /// Timestamped (synced) lyrics present? Looks for LRC `[mm:ss]` / `[offset:]` or SRT `-->`.
    pub fn has_synced_lyrics(&self) -> bool {
        let t = &self.searchable_lyrics;
        if t.contains("-->") || t.contains("[offset:") {
            return true;
        }
        let b = t.as_bytes();
        if b.len() < 6 {
            return false;
        }
        for i in 0..=(b.len() - 6) {
            if b[i] == b'['
                && b[i + 1].is_ascii_digit()
                && b[i + 2].is_ascii_digit()
                && b[i + 3] == b':'
                && b[i + 4].is_ascii_digit()
                && b[i + 5].is_ascii_digit()
            {
                return true;
            }
        }
        false
    }

    pub fn display_duration(&self) -> String {
        format_duration(self.duration_secs)
    }

    /// Date added to the library; older cache entries fall back to file mtime.
    pub fn effective_added_secs(&self) -> u64 {
        if self.added_secs > 0 {
            self.added_secs
        } else {
            self.modified_secs
        }
    }

    /// Canonical file stem from tags: "{album_artist} - {artist} - {album}_{nn} - {title}".
    /// Returns None when nothing usable remains after sanitizing.
    pub fn canonical_file_stem(&self) -> Option<String> {
        let no = self
            .track_number
            .map(|n| format!("{:02}", n.min(999)))
            .unwrap_or_else(|| "00".to_string());
        let raw = [
            self.album_artist.trim(),
            self.artist.trim(),
            self.album.trim(),
            self.title.trim(),
        ];
        let parts: Vec<String> = raw.iter().map(|s| sanitize_filename_part(s)).collect();
        if parts.iter().all(|s| s.is_empty()) {
            return None;
        }
        Some(format!(
            "{} - {} - {}_{} - {}",
            parts[0], parts[1], parts[2], no, parts[3]
        ))
    }

    pub fn from_path(path: &Path) -> Self {
        let file_name = path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let file_stem = path
            .file_stem()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name.clone());
        let format = path
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_else(|| "AUDIO".to_string());

        let (file_size_bytes, modified_secs) = file_stat(path);

        let mut title = file_stem;
        let mut artist = String::new();
        let mut album = String::new();
        let mut album_artist = String::new();
        let mut genre = String::new();
        let mut year = None;
        let mut track_number = None;
        let mut disc_number = None;
        let mut composer = String::new();
        let mut comment = String::new();
        let mut embedded_lyrics: Option<String> = None;
        let mut replaygain_gain_db: Option<f32> = None;

        let mut duration_secs = 0.0;
        let mut bitrate_kbps = None;
        let mut sample_rate_hz = None;
        let mut bit_depth = None;
        let mut channels = None;
        let mut all_tags: Vec<(String, String)> = Vec::new();

        // Skip cover art decoding & use Relaxed mode so slightly non-standard ID3/MP3 tags still parse
        if let Some(tagged_file) = read_tagged_file_resilient(path, false) {
                let props = tagged_file.properties();
                duration_secs = props.duration().as_secs_f64();
                bitrate_kbps = props.audio_bitrate().or_else(|| props.overall_bitrate());
                sample_rate_hz = props.sample_rate();
                bit_depth = props.bit_depth();
                channels = props.channels();

                if let Some(primary) = tagged_file.primary_tag().or_else(|| tagged_file.first_tag())
                {
                    if let Some(t) = primary.title() {
                        let s = t.trim();
                        if !s.is_empty() {
                            title = s.to_string();
                        }
                    }
                    if let Some(a) = primary.artist() {
                        artist = a.trim().to_string();
                    }
                    if let Some(al) = primary.album() {
                        album = al.trim().to_string();
                    }
                    if let Some(g) = primary.genre() {
                        genre = g.trim().to_string();
                    }
                    year = primary.year();
                    track_number = primary.track();
                    disc_number = primary.disk();
                    if let Some(c) = primary.comment() {
                        comment = c.trim().to_string();
                    }
                }

                // Collect EVERY tag item across ALL tags in the file
                let mut seen_pairs: HashSet<(String, String)> = HashSet::new();
                for tag in tagged_file.tags() {
                    let tag_type_label = format!("{:?}", tag.tag_type());
                    for item in tag.items() {
                        let key_str = format_item_key(item.key());
                        let val_str = match item.value() {
                            ItemValue::Text(s) => s.trim().to_string(),
                            ItemValue::Locator(s) => s.trim().to_string(),
                            ItemValue::Binary(b) => format!("<Binary {} bytes>", b.len()),
                        };
                        if val_str.is_empty() {
                            continue;
                        }

                        match item.key() {
                            ItemKey::AlbumArtist if album_artist.is_empty() => {
                                album_artist = val_str.clone();
                            }
                            ItemKey::Composer if composer.is_empty() => {
                                composer = val_str.clone();
                            }
                            ItemKey::TrackNumber if track_number.is_none() => {
                                track_number = parse_leading_u32(&val_str);
                            }
                            ItemKey::TrackTotal if track_number.is_none() && val_str.contains('/') => {
                                track_number = parse_leading_u32(&val_str);
                            }
                            ItemKey::DiscNumber if disc_number.is_none() => {
                                disc_number = parse_leading_u32(&val_str);
                            }
                            ItemKey::DiscTotal if disc_number.is_none() && val_str.contains('/') => {
                                disc_number = parse_leading_u32(&val_str);
                            }
                            ItemKey::Lyrics => {
                                if embedded_lyrics
                                    .as_ref()
                                    .is_none_or(|l| l.len() < val_str.len())
                                {
                                    embedded_lyrics = Some(val_str.clone());
                                }
                            }
                            ItemKey::Unknown(raw_k) => {
                                let kl = raw_k.to_ascii_lowercase();
                                if is_lyrics_tag_key(&kl) {
                                    if embedded_lyrics
                                        .as_ref()
                                        .is_none_or(|l| l.len() < val_str.len())
                                    {
                                        embedded_lyrics = Some(val_str.clone());
                                    }
                                }
                                if replaygain_gain_db.is_none() {
                                    // "-3.50 dB" / "-350" (R128 centibels) / "-6.3 dB"
                                    if kl == "replaygain_track_gain" {
                                        replaygain_gain_db = parse_replaygain_db(&val_str);
                                    } else if kl == "r128_track_gain" {
                                        if let Ok(cb) = val_str.trim().parse::<i32>() {
                                            replaygain_gain_db = Some(cb as f32 / 100.0);
                                        }
                                    }
                                }
                            }
                            _ => {}
                        }

                        let display_key = if tagged_file.tags().len() > 1 {
                            format!("{} [{}]", key_str, tag_type_label)
                        } else {
                            key_str
                        };

                        if seen_pairs.insert((display_key.clone(), val_str.clone())) {
                            all_tags.push((display_key, val_str));
                        }
                    }
                }
        }

        // Check sidecar subtitle file and also index its text for full metadata/lyrics search
        let sidecar_path = find_sidecar_subtitle(path);
        let has_sidecar_subtitle = sidecar_path.is_some();
        let mut lyrics_parts: Vec<String> = Vec::new();
        if let Some(ref emb) = embedded_lyrics {
            lyrics_parts.push(emb.clone());
        }
        if let Some(ref sp) = sidecar_path {
            if let Ok(bytes) = std::fs::read(sp) {
                if bytes.len() <= 512 * 1024 {
                    lyrics_parts.push(decode_text_bytes(&bytes));
                }
            }
        }
        let searchable_lyrics = lyrics_parts.join("\n").to_lowercase();

        // Build comprehensive lowercased search blob covering EVERY metadata attribute
        let mut track = Track {
            path: path.to_path_buf(),
            format,
            file_size_bytes,
            modified_secs,
            added_secs: now_unix_secs(),
            title,
            artist,
            album,
            album_artist,
            genre,
            year,
            track_number,
            disc_number,
            composer,
            comment,
            embedded_lyrics,
            has_sidecar_subtitle,
            replaygain_gain_db,
            duration_secs,
            bitrate_kbps,
            sample_rate_hz,
            bit_depth,
            channels,
            all_tags,
            searchable_lyrics,
            search_blob: String::new(),
        };
        track.rebuild_search_blob();
        track
    }

    /// (Re)build the lowercased full-text search blob from all other fields.
    pub fn rebuild_search_blob(&mut self) {
        let mut blob_parts: Vec<String> = Vec::with_capacity(self.all_tags.len() + 16);
        blob_parts.push(self.title.clone());
        blob_parts.push(self.artist.clone());
        blob_parts.push(self.album.clone());
        blob_parts.push(self.album_artist.clone());
        blob_parts.push(self.genre.clone());
        if let Some(y) = self.year {
            blob_parts.push(y.to_string());
        }
        if let Some(tn) = self.track_number {
            blob_parts.push(tn.to_string());
        }
        if let Some(dn) = self.disc_number {
            blob_parts.push(dn.to_string());
        }
        blob_parts.push(self.composer.clone());
        blob_parts.push(self.comment.clone());
        blob_parts.push(self.format.clone());
        if let Some(name) = self.path.file_name() {
            blob_parts.push(name.to_string_lossy().into_owned());
        }
        blob_parts.push(self.path.to_string_lossy().into_owned());
        if let Some(br) = self.bitrate_kbps {
            blob_parts.push(format!("{}kbps", br));
        }
        if let Some(sr) = self.sample_rate_hz {
            blob_parts.push(format!("{}hz", sr));
        }
        for (k, v) in &self.all_tags {
            blob_parts.push(k.clone());
            blob_parts.push(v.clone());
        }
        if !self.searchable_lyrics.is_empty() {
            blob_parts.push(self.searchable_lyrics.clone());
        }
        self.search_blob = blob_parts.join(" ").to_lowercase();
    }

    /// Match a query against one logical field, keeping the same token/field-prefix syntax as matches_query.
    pub fn matches_title_query(&self, query: &str) -> bool {
        matches_text_query(query, &[&self.title], &["title", "제목"])
    }

    pub fn matches_album_query(&self, query: &str) -> bool {
        matches_text_query(query, &[&self.album], &["album", "앨범"])
    }

    /// Match a search query against ALL metadata fields.
    pub fn matches_query(&self, query: &str) -> bool {
        let tokens = tokenize_query(query);
        if tokens.is_empty() {
            return true;
        }

        for token in tokens {
            let token_lower = token.to_lowercase();
            if let Some((field, val)) = token_lower.split_once(':') {
                if val.is_empty() {
                    continue;
                }
                let matched = match field {
                    "title" | "제목" => self.title.to_lowercase().contains(val),
                    "artist" | "아티스트" | "가수" => {
                        self.artist.to_lowercase().contains(val)
                            || self.album_artist.to_lowercase().contains(val)
                    }
                    "album" | "앨범" => self.album.to_lowercase().contains(val),
                    "albumartist" => self.album_artist.to_lowercase().contains(val),
                    "genre" | "장르" => self.genre.to_lowercase().contains(val),
                    "year" | "연도" => self
                        .year
                        .map(|y| y.to_string().contains(val))
                        .unwrap_or(false),
                    "composer" | "작곡" => self.composer.to_lowercase().contains(val),
                    "comment" | "코멘트" => self.comment.to_lowercase().contains(val),
                    "lyrics" | "lyric" | "sub" | "자막" | "가사" => {
                        self.searchable_lyrics.contains(val)
                    }
                    "format" | "ext" | "형식" => self.format.to_lowercase().contains(val),
                    "path" | "경로" | "file" => {
                        self.path.to_string_lossy().to_lowercase().contains(val)
                    }
                    "bitrate" => self
                        .bitrate_kbps
                        .map(|b| format!("{}kbps", b).contains(val))
                        .unwrap_or(false),
                    "tag" | "meta" => self.all_tags.iter().any(|(k, v)| {
                        k.to_lowercase().contains(val) || v.to_lowercase().contains(val)
                    }),
                    other => {
                        let specific_tag = self.all_tags.iter().any(|(k, v)| {
                            k.to_lowercase().contains(other) && v.to_lowercase().contains(val)
                        });
                        specific_tag || self.search_blob.contains(&token_lower)
                    }
                };
                if !matched {
                    return false;
                }
            } else if !self.search_blob.contains(&token_lower) {
                return false;
            }
        }
        true
    }
}

pub fn now_unix_secs() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

fn file_stat(path: &Path) -> (u64, u64) {
    if let Ok(meta) = std::fs::metadata(path) {
        let size = meta.len();
        let mtime = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map(|d| d.as_secs())
            .unwrap_or(0);
        (size, mtime)
    } else {
        (0, 0)
    }
}

pub fn matches_text_query(query: &str, texts: &[&str], field_names: &[&str]) -> bool {
    let tokens = tokenize_query(query);
    if tokens.is_empty() {
        return true;
    }
    let lowered: Vec<String> = texts.iter().map(|t| t.to_lowercase()).collect();
    for token in tokens {
        let token_lower = token.to_lowercase();
        if let Some((field, val)) = token_lower.split_once(':') {
            if val.is_empty() {
                continue;
            }
            if !field_names.contains(&field) || !lowered.iter().any(|t| t.contains(val)) {
                return false;
            }
        } else if !lowered.iter().any(|t| t.contains(&token_lower)) {
            return false;
        }
    }
    true
}

fn tokenize_query(query: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut in_quotes = false;

    for c in query.chars() {
        match c {
            '"' => {
                in_quotes = !in_quotes;
            }
            ch if ch.is_whitespace() && !in_quotes => {
                if !current.is_empty() {
                    tokens.push(std::mem::take(&mut current));
                }
            }
            ch => current.push(ch),
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Does a lowercased tag key hold lyrics? "UNSYNCEDLYRICS", "LYRICS", "lyrics-xxx",
/// "USLT", "SYLT" qualify; "LYRICIST" (the writer's name) does not.
fn is_lyrics_tag_key(lowered_key: &str) -> bool {
    (lowered_key.contains("lyric") || lowered_key == "uslt" || lowered_key == "sylt")
        && !lowered_key.contains("lyricist")
}

/// Tracks cached before the scanner read lyrics from unknown tag keys keep
/// `embedded_lyrics: None` forever while size/mtime stay unchanged, so force a
/// one-time re-parse for any cached track whose tags clearly hold lyrics.
fn cached_track_needs_lyrics_reparse(t: &Track) -> bool {
    t.embedded_lyrics.is_none()
        && t.all_tags.iter().any(|(k, v)| {
            !v.trim().is_empty() && is_lyrics_tag_key(&k.to_ascii_lowercase())
        })
}

fn format_item_key(key: &ItemKey) -> String {
    match key {
        ItemKey::Unknown(raw) => raw.clone(),
        other => format!("{:?}", other),
    }
}

pub fn is_supported_audio_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|ext| {
            let lower = ext.to_ascii_lowercase();
            SUPPORTED_EXTENSIONS.contains(&lower.as_str())
        })
        .unwrap_or(false)
}

pub fn format_duration(secs: f64) -> String {
    if !secs.is_finite() || secs < 0.0 {
        return "00:00".to_string();
    }
    let total = secs.round() as u64;
    let hours = total / 3600;
    let mins = (total % 3600) / 60;
    let s = total % 60;
    if hours > 0 {
        format!("{:02}:{:02}:{:02}", hours, mins, s)
    } else {
        format!("{:02}:{:02}", mins, s)
    }
}

pub fn library_cache_path() -> PathBuf {
    crate::app_data_dir().join("library_cache.json")
}

/// Stream-parse the library cache, sending each batch of tracks as soon as it is
/// parsed, so a 60MB+ library appears in the UI within milliseconds.
pub fn load_library_cache_streaming(tx: Sender<Vec<Track>>) {
    let Ok(data) = std::fs::read(library_cache_path()) else {
        crate::slog("cache read FAILED");
        return;
    };
    crate::slog(&format!("cache file read done ({} MB)", data.len() / 1_000_000));
    struct Batcher(Sender<Vec<Track>>);
    impl<'de> serde::de::Visitor<'de> for Batcher {
        type Value = ();
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an array of tracks")
        }
        fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
            let mut batch = Vec::with_capacity(seq.size_hint().unwrap_or(1024));
            while let Some(mut t) = seq.next_element::<Track>()? {
                if t.added_secs == 0 {
                    t.added_secs = t.modified_secs;
                }
                fill_missing_numbers_from_tags(&mut t);
                // search_blob is not cached; rebuild it from the parsed fields.
                t.rebuild_search_blob();
                batch.push(t);
                if batch.len() >= 512 {
                    if self.0.send(std::mem::take(&mut batch)).is_err() {
                        return Ok(());
                    }
                    batch = Vec::with_capacity(512);
                }
            }
            if !batch.is_empty() {
                let _ = self.0.send(batch);
            }
            crate::slog("cache parse done");
            Ok(())
        }
    }
    let _ = serde::de::Deserializer::deserialize_seq(
        &mut serde_json::Deserializer::from_slice(&data),
        Batcher(tx),
    );
}

pub fn save_library_cache_async(tracks: Vec<Track>) {
    std::thread::spawn(move || {
        let path = library_cache_path();
        if let Ok(json) = serde_json::to_string(&tracks) {
            let _ = std::fs::write(path, json);
        }
    });
}

pub enum ScanMessage {
    Started { total: usize },
    /// Stage 1: filename-based stubs for newly discovered cloud tracks so
    /// the full list becomes visible and playable immediately.
    CloudStubs { tracks: Vec<Track> },
    Batch {
        tracks: Vec<Track>,
        scanned: usize,
        total: usize,
    },
    /// Emitted when a cloud source encounters an error or updates OAuth tokens.
    CloudNotice(String),
    CloudTokenUpdated {
        source_id: String,
        access_token: String,
        expires_at: u64,
    },
    Finished { total: usize },
}

/// Parallel streaming directory & cloud-source scanner:
/// - Reuses unchanged cached tracks instantly
/// - Uses multiple worker threads with `parse_cover_art(false)`
/// - Uses HTTP Range partial downloads for cloud tracks
/// - Streams batches of tracks to the UI immediately so songs appear right away!
pub fn scan_directories_async(
    dirs: Vec<PathBuf>,
    cloud_sources: Vec<crate::config::CloudSourceConfig>,
    existing_tracks: Vec<Track>,
    tx: Sender<ScanMessage>,
) {
    std::thread::spawn(move || {
        let mut cache_map: HashMap<PathBuf, Track> = HashMap::with_capacity(existing_tracks.len());
        for t in existing_tracks {
            cache_map.insert(t.path.clone(), t);
        }

        let mut audio_paths: Vec<PathBuf> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();

        for dir in &dirs {
            if !dir.exists() {
                continue;
            }
            for entry in WalkDir::new(dir).follow_links(true).into_iter().flatten() {
                let p = entry.path();
                if p.is_file() && is_supported_audio_file(p) {
                    let pb = p.to_path_buf();
                    if seen.insert(pb.clone()) {
                        audio_paths.push(pb);
                    }
                }
            }
        }

        // Load any `.rustmusicdata/index.json` found in local/mounted folders first
        // so cloud tracks can match metadata in memory with 0 HTTP Range requests.
        let mut sync_index_map: HashMap<String, crate::cloud_sync::SyncedTrack> = HashMap::new();
        for dir in &dirs {
            let snap = crate::cloud_sync::load_from_local_dir(dir);
            if let Some(idx) = snap.index {
                let m = crate::cloud_sync::build_index_map(&idx);
                crate::slog(&format!(
                    "sync index loaded from {}: {} tracks",
                    dir.display(),
                    idx.tracks.len()
                ));
                sync_index_map.extend(m);
            }
        }

        // Discover remote audio entries from configured cloud sources
        let mut cloud_entries: Vec<(crate::config::CloudSourceConfig, crate::cloud::CloudEntry)> =
            Vec::new();
        for mut src in cloud_sources {
            // Also check `<cloud_source>/.rustmusicdata/index.json`
            let cloud_snap = crate::cloud_sync::load_from_cloud_source(&mut src);
            if let Some(idx) = cloud_snap.index {
                crate::slog(&format!(
                    "sync index loaded from cloud [{}]: {} tracks",
                    src.name,
                    idx.tracks.len()
                ));
                sync_index_map.extend(crate::cloud_sync::build_index_map(&idx));
            }
            let res = match src.kind {
                crate::config::CloudSourceKind::WebDav => crate::cloud::list_webdav_audio(&src),
                crate::config::CloudSourceKind::GoogleDrive => {
                    let old_tok = src.access_token.clone();
                    let r = crate::cloud::list_gdrive_audio(&mut src);
                    if src.access_token != old_tok && !src.access_token.is_empty() {
                        let _ = tx.send(ScanMessage::CloudTokenUpdated {
                            source_id: src.id.clone(),
                            access_token: src.access_token.clone(),
                            expires_at: src.token_expires_at,
                        });
                    }
                    r
                }
            };
            match res {
                Ok(entries) => {
                    crate::slog(&format!(
                        "cloud [{}] listed {} audio files",
                        src.name,
                        entries.len()
                    ));
                    for e in entries {
                        if seen.insert(e.virtual_path.clone()) {
                            cloud_entries.push((src.clone(), e));
                        }
                    }
                }
                Err(msg) => {
                    crate::slog(&format!("cloud [{}] error: {msg}", src.name));
                    let _ = tx.send(ScanMessage::CloudNotice(format!("[{}] {msg}", src.name)));
                }
            }
        }

        let total = audio_paths.len() + cloud_entries.len();
        let _ = tx.send(ScanMessage::Started { total });
        if total == 0 {
            let _ = tx.send(ScanMessage::Finished { total: 0 });
            return;
        }

        // Split local paths into cached (unchanged) vs paths needing fresh metadata parse
        let mut cached_hits: Vec<Track> = Vec::new();
        let mut to_parse: Vec<PathBuf> = Vec::new();
        for p in audio_paths {
            if let Some(cached) = cache_map.get(&p) {
                let (sz, mt) = file_stat(&p);
                if sz == cached.file_size_bytes
                    && mt == cached.modified_secs
                    && mt != 0
                    && (cached.duration_secs > 0.0 || crate::cloud::is_deferred_local_file(&p))
                    && !cached_track_needs_lyrics_reparse(cached)
                {
                    cached_hits.push(cached.clone());
                    continue;
                }
            }
            // Fast path: match OS-mounted cloud files against `.rustmusicdata/index.json`
            if crate::cloud::is_deferred_local_file(&p) && !sync_index_map.is_empty() {
                let (sz, _) = file_stat(&p);
                let fname = crate::cloud_sync::track_filename(&p);
                if let Some(st) = crate::cloud_sync::find_in_index(&sync_index_map, &fname, sz) {
                    let mut track = st.clone().into_track(p.clone());
                    if let Some(prev) = cache_map.get(&p) {
                        let prev_added = prev.effective_added_secs();
                        if prev_added > 0 {
                            track.added_secs = prev_added;
                        }
                    }
                    cached_hits.push(track);
                    continue;
                }
            }
            to_parse.push(p);
        }

        // Split cloud entries into cached / sync-index hits vs entries needing HTTP Range parse
        let mut cloud_to_parse: Vec<(crate::config::CloudSourceConfig, crate::cloud::CloudEntry)> =
            Vec::new();
        let mut index_hits = 0usize;
        for (src, entry) in cloud_entries {
            if let Some(cached) = cache_map.get(&entry.virtual_path) {
                let has_moji = |s: &str| {
                    let all_l1 = s.chars().all(|c| (c as u32) <= 0xFF);
                    let has_ctrl = s.chars().any(|c| {
                        (c < ' ' && !matches!(c, '\t' | '\n' | '\r'))
                            || ('\u{007F}'..='\u{009F}').contains(&c)
                    });
                    has_ctrl
                        || (all_l1
                            && s.chars().any(|c| ('\u{0080}'..='\u{00FF}').contains(&c))
                            && s.len() >= 3
                            && {
                                let raw: Vec<u8> = s.chars().map(|c| c as u8).collect();
                                std::str::from_utf8(&raw).is_ok()
                            })
                };
                let looks_broken = cached.duration_secs <= 0.0
                    || cached.duration_secs > 18_000.0
                    || (entry.file_size > 200_000 && cached.duration_secs < 5.0)
                    || cached.title.contains("??")
                    || cached.artist.contains("??")
                    || cached.album.contains("??")
                    || cached.title.contains('\u{FFFD}')
                    || cached.artist.contains('\u{FFFD}')
                    || cached.album.contains('\u{FFFD}')
                    || (cached.title.contains(" - ") && cached.title.contains('_'))
                    || has_moji(&cached.title)
                    || has_moji(&cached.artist)
                    || has_moji(&cached.album);
                if entry.file_size > 0 && entry.file_size == cached.file_size_bytes && !looks_broken
                {
                    cached_hits.push(cached.clone());
                    continue;
                }
            }
            if !sync_index_map.is_empty() {
                if let Some(st) = crate::cloud_sync::find_in_index(
                    &sync_index_map,
                    &entry.filename,
                    entry.file_size,
                ) {
                    let mut track = st.clone().into_track(entry.virtual_path.clone());
                    if let Some(prev) = cache_map.get(&entry.virtual_path) {
                        let prev_added = prev.effective_added_secs();
                        if prev_added > 0 {
                            track.added_secs = prev_added;
                        }
                    }
                    cached_hits.push(track);
                    index_hits += 1;
                    continue;
                }
            }
            cloud_to_parse.push((src, entry));
        }
        if index_hits > 0 {
            crate::slog(&format!(
                "sync index matched {index_hits} cloud tracks (skipped HTTP Range)"
            ));
        }

        let scanned = Arc::new(AtomicUsize::new(0));
        if !cached_hits.is_empty() {
            let n = cached_hits.len();
            scanned.fetch_add(n, Ordering::Relaxed);
            let _ = tx.send(ScanMessage::Batch {
                tracks: cached_hits,
                scanned: n,
                total,
            });
        }

        if !to_parse.is_empty() {
            let num_workers = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 8))
                .unwrap_or(4);
            let queue = Arc::new(Mutex::new(to_parse.into_iter()));

            std::thread::scope(|s| {
                for _ in 0..num_workers {
                    let q = Arc::clone(&queue);
                    let sc = Arc::clone(&scanned);
                    let tx_w = tx.clone();
                    let cache_ref = &cache_map;
                    s.spawn(move || {
                        let mut local_batch: Vec<Track> = Vec::with_capacity(32);
                        loop {
                            let next_path = {
                                let mut guard = q.lock().unwrap();
                                guard.next()
                            };
                            let Some(path) = next_path else {
                                break;
                            };
                            let mut track = if crate::cloud::is_deferred_local_file(&path) {
                                crate::cloud::build_cloud_mount_stub_track(&path)
                            } else {
                                Track::from_path(&path)
                            };
                            if let Some(prev) = cache_ref.get(&path) {
                                let prev_added = prev.effective_added_secs();
                                if prev_added > 0 {
                                    track.added_secs = prev_added;
                                }
                            }
                            local_batch.push(track);
                            let done = sc.fetch_add(1, Ordering::Relaxed) + 1;

                            if local_batch.len() >= 25 {
                                let batch = std::mem::take(&mut local_batch);
                                if tx_w
                                    .send(ScanMessage::Batch {
                                        tracks: batch,
                                        scanned: done,
                                        total,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        if !local_batch.is_empty() {
                            let done = sc.load(Ordering::Relaxed);
                            let _ = tx_w.send(ScanMessage::Batch {
                                tracks: local_batch,
                                scanned: done,
                                total,
                            });
                        }
                    });
                }
            });
        }

        // Stage 1: immediately emit lightweight stubs for cloud tracks needing Range parsing
        // so the full library is visible & searchable right away (e.g. ~14s for 10,000+ tracks).
        if !cloud_to_parse.is_empty() {
            let stubs: Vec<Track> = cloud_to_parse
                .iter()
                .map(|(src, entry)| {
                    let mut track = crate::cloud::build_cloud_entry_stub(src, entry);
                    if let Some(prev) = cache_map.get(&entry.virtual_path) {
                        let prev_added = prev.effective_added_secs();
                        if prev_added > 0 {
                            track.added_secs = prev_added;
                        }
                    }
                    track
                })
                .collect();
            let _ = tx.send(ScanMessage::CloudStubs { tracks: stubs });
        }

        // Stage 2: Parse cloud tracks via HTTP Range (keep-alive pooled across 24 workers)
        if !cloud_to_parse.is_empty() {
            let queue = Arc::new(Mutex::new(cloud_to_parse.into_iter()));
            std::thread::scope(|s| {
                for _ in 0..24 {
                    let q = Arc::clone(&queue);
                    let sc = Arc::clone(&scanned);
                    let tx_w = tx.clone();
                    let cache_ref = &cache_map;
                    s.spawn(move || {
                        let mut batch: Vec<Track> = Vec::with_capacity(8);
                        loop {
                            let next = {
                                let mut guard = q.lock().unwrap();
                                guard.next()
                            };
                            let Some((src, entry)) = next else {
                                break;
                            };
                            let mut track = crate::cloud::parse_cloud_track_metadata(&src, &entry);
                            if let Some(prev) = cache_ref.get(&entry.virtual_path) {
                                let prev_added = prev.effective_added_secs();
                                if prev_added > 0 {
                                    track.added_secs = prev_added;
                                }
                            }
                            batch.push(track);
                            let done = sc.fetch_add(1, Ordering::Relaxed) + 1;
                            if batch.len() >= 5 {
                                let out = std::mem::take(&mut batch);
                                if tx_w
                                    .send(ScanMessage::Batch {
                                        tracks: out,
                                        scanned: done,
                                        total,
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                        }
                        if !batch.is_empty() {
                            let done = sc.load(Ordering::Relaxed);
                            let _ = tx_w.send(ScanMessage::Batch {
                                tracks: batch,
                                scanned: done,
                                total,
                            });
                        }
                    });
                }
            });
        }

        let _ = tx.send(ScanMessage::Finished { total });
    });
}

/// Disk cache file for a decoded cover image, keyed by path + mtime + size
/// so edited files and different sizes never collide. `size == 0` means
/// original resolution: cached as lossless PNG instead of JPEG.
fn art_cache_file(path: &Path, size: u32) -> PathBuf {
    use std::hash::{Hash, Hasher};
    let (sz, mt) = file_stat(path);
    let mut h = std::collections::hash_map::DefaultHasher::new();
    path.hash(&mut h);
    sz.hash(&mut h);
    mt.hash(&mut h);
    size.hash(&mut h);
    let dir = crate::app_data_dir().join("art_cache");
    let _ = std::fs::create_dir_all(&dir);
    // JPEG for thumbnails (covers are opaque photos, ~5x smaller than PNG);
    // lossless PNG for original-resolution (size 0) loads.
    let ext = if size == 0 { "png" } else { "jpg" };
    dir.join(format!("{:016x}.{ext}", h.finish()))
}

/// Load embedded album cover art (or sidecar cover image in the same folder) as RGBA bytes.
/// `target_size == 0` returns the original resolution (for the expanded view).
/// Results are cached on disk so repeat loads skip re-parsing the audio file.
pub fn load_album_art_rgba(path: &Path, target_size: u32) -> Option<(usize, usize, Vec<u8>)> {
    load_album_art_rgba_inner(path, target_size, false)
}

/// Like [`load_album_art_rgba`], but allows reading deferred OS cloud mount files
/// (used for the currently playing track, which playback has already opened).
pub fn load_playing_album_art_rgba(
    path: &Path,
    target_size: u32,
) -> Option<(usize, usize, Vec<u8>)> {
    load_album_art_rgba_inner(path, target_size, true)
}

fn load_album_art_rgba_inner(
    path: &Path,
    target_size: u32,
    allow_deferred: bool,
) -> Option<(usize, usize, Vec<u8>)> {
    let cache_file = art_cache_file(path, target_size);
    if let Ok(bytes) = std::fs::read(&cache_file) {
        if let Ok(img) = image::load_from_memory(&bytes) {
            let rgba = img.to_rgba8();
            let (w, h) = rgba.dimensions();
            return Some((w as usize, h as usize, rgba.into_raw()));
        }
    }

    let mut decoded: Option<image::DynamicImage> = None;

    if crate::cloud::is_cloud_path(path) {
        let temp = crate::cloud::temp_file_for(path);
        if temp.exists() {
            return load_album_art_rgba_inner(&temp, target_size, true);
        }
        if let Some(bytes) = crate::cloud::fetch_cloud_cover_art_bytes(path) {
            decoded = image::load_from_memory(&bytes).ok();
        }
    } else {
        // Never trigger an OS cloud download just to render an uncached thumbnail.
        if !allow_deferred && crate::cloud::is_deferred_local_file(path) {
            return None;
        }

        // 1. Try embedded cover art from audio file tags (CoverFront first, then all others)
        if let Some(tagged) = read_tagged_file_resilient(path, true) {
                let primary = tagged.primary_tag();
                let mut front_pics = Vec::new();
                let mut other_pics = Vec::new();
                if let Some(pt) = primary {
                    for pic in pt.pictures() {
                        if pic.data().is_empty() {
                            continue;
                        }
                        if pic.pic_type() == lofty::picture::PictureType::CoverFront {
                            front_pics.push(pic.data());
                        } else {
                            other_pics.push(pic.data());
                        }
                    }
                }
                for tag in tagged.tags() {
                    if primary.is_some_and(|p| std::ptr::eq(p, tag)) {
                        continue;
                    }
                    for pic in tag.pictures() {
                        if pic.data().is_empty() {
                            continue;
                        }
                        if pic.pic_type() == lofty::picture::PictureType::CoverFront {
                            front_pics.push(pic.data());
                        } else {
                            other_pics.push(pic.data());
                        }
                    }
                }
                for data in front_pics.into_iter().chain(other_pics) {
                    if let Ok(img) = image::load_from_memory(data) {
                        decoded = Some(img);
                        break;
                    }
                }
        }

        // 2. Fallback: direct FLAC PICTURE metadata block parser for files lofty skipped/failed on
        if decoded.is_none()
            && path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("flac"))
        {
            for data in crate::cloud::extract_flac_pictures_from_file(path) {
                if let Ok(img) = image::load_from_memory(&data) {
                    decoded = Some(img);
                    break;
                }
            }
        }
    }

    // 3. Fallback: look for cover image file in the same directory
    if decoded.is_none() {
        if let Some(dir) = path.parent() {
            let names = [
                "cover.jpg",
                "cover.jpeg",
                "cover.png",
                "cover.webp",
                "folder.jpg",
                "folder.png",
                "album.jpg",
                "album.png",
                "front.jpg",
                "front.png",
            ];
            for name in names {
                let candidate = dir.join(name);
                if candidate.is_file()
                    && (allow_deferred || !crate::cloud::is_deferred_local_file(&candidate))
                {
                    if let Ok(bytes) = std::fs::read(&candidate) {
                        if let Ok(img) = image::load_from_memory(&bytes) {
                            decoded = Some(img);
                            break;
                        }
                    }
                }
            }
        }
    }

    let img = decoded?;
    let thumb = if target_size == 0 {
        // Original resolution. Cap pathological huge images so one cover
        // can't blow up GPU memory; real covers are far below this.
        if img.width() > 4096 || img.height() > 4096 {
            img.thumbnail(4096, 4096)
        } else {
            img
        }
    } else {
        let size = target_size.max(64);
        img.resize_to_fill(size, size, image::imageops::FilterType::Triangle)
    };
    let save_res = if target_size == 0 {
        thumb.save(&cache_file)
    } else {
        // JPEG does not support alpha channels (e.g. RGBA PNG covers).
        thumb.to_rgb8().save(&cache_file)
    };
    if save_res.is_err() {
        let _ = std::fs::remove_file(&cache_file);
    }
    let rgba = thumb.to_rgba8();
    let (w, h) = rgba.dimensions();
    Some((w as usize, h as usize, rgba.into_raw()))
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EditableMetadata {
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub year: String,
    pub track_number: String,
    pub composer: String,
    pub comment: String,
}

impl EditableMetadata {
    pub fn from_track(t: &Track) -> Self {
        Self {
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            album_artist: t.album_artist.clone(),
            genre: t.genre.clone(),
            year: t.year.map(|y| y.to_string()).unwrap_or_default(),
            track_number: t.track_number.map(|n| n.to_string()).unwrap_or_default(),
            composer: t.composer.clone(),
            comment: t.comment.clone(),
        }
    }
}

/// Write updated metadata tags back to the audio file while preserving embedded cover art.
fn sanitize_filename_part(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            '<' | '>' | ':' | '"' | '/' | '\\' | '|' | '?' | '*' => '_',
            c if (c as u32) < 32 => '_',
            c => c,
        })
        .collect::<String>()
        .trim()
        .trim_end_matches(['.', ' '])
        .to_string()
}

/// Rename the audio file (and any sidecar lyrics) to the canonical tag-based name.
/// Returns the final audio path — unchanged when the file already has that name.
pub fn rename_track_files(old_audio: &Path, track: &Track, lang: Lang) -> Result<PathBuf, String> {
    let fail = |msg: String| tr(lang, "err_rename").replace("{msg}", &msg);
    let ext = old_audio
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_string();
    let Some(stem) = track.canonical_file_stem() else {
        return Ok(old_audio.to_path_buf());
    };
    let parent = old_audio.parent();
    let mut dest = match parent {
        Some(dir) if !ext.is_empty() => dir.join(format!("{stem}.{ext}")),
        Some(dir) => dir.join(&stem),
        None if !ext.is_empty() => PathBuf::from(format!("{stem}.{ext}")),
        None => PathBuf::from(&stem),
    };
    if dest == old_audio {
        return Ok(dest);
    }
    if dest.exists() {
        let mut n = 1u32;
        loop {
            let cand = match parent {
                Some(dir) if !ext.is_empty() => dir.join(format!("{stem} ({n}).{ext}")),
                Some(dir) => dir.join(format!("{stem} ({n})")),
                None if !ext.is_empty() => PathBuf::from(format!("{stem} ({n}).{ext}")),
                None => PathBuf::from(format!("{stem} ({n})")),
            };
            if !cand.exists() {
                dest = cand;
                break;
            }
            n += 1;
            if n > 99 {
                return Err(fail(dest.to_string_lossy().into_owned()));
            }
        }
    }
    std::fs::rename(old_audio, &dest).map_err(|e| fail(e.to_string()))?;
    for sub_ext in SIDECAR_EXTENSIONS {
        let old_side = old_audio.with_extension(sub_ext);
        if old_side.exists() {
            let _ = std::fs::rename(&old_side, dest.with_extension(sub_ext));
        }
    }
    Ok(dest)
}

pub fn save_track_metadata(
    path: &Path,
    meta: &EditableMetadata,
    lang: Lang,
) -> Result<Track, String> {
    let year_val = if meta.year.trim().is_empty() {
        None
    } else {
        Some(
            meta.year
                .trim()
                .parse::<u32>()
                .map_err(|_| tr(lang, "err_year").to_string())?,
        )
    };
    let track_val = if meta.track_number.trim().is_empty() {
        None
    } else {
        Some(
            meta.track_number
                .trim()
                .parse::<u32>()
                .map_err(|_| tr(lang, "err_trackno").to_string())?,
        )
    };

    let parse_opts = ParseOptions::new()
        .read_cover_art(true)
        .parsing_mode(ParsingMode::Relaxed);
    let mut tagged_file = Probe::open(path)
        .map_err(|e| tr(lang, "err_open").replace("{msg}", &e.to_string()))?
        .options(parse_opts)
        .read()
        .map_err(|e| tr(lang, "err_tag_read").replace("{msg}", &e.to_string()))?;

    if tagged_file.primary_tag().is_none() {
        let tt = tagged_file.primary_tag_type();
        tagged_file.insert_tag(Tag::new(tt));
    }

    let tag = tagged_file
        .primary_tag_mut()
        .ok_or_else(|| tr(lang, "err_tag_unsupported").to_string())?;

    let set_or_remove = |tag: &mut Tag, val: &str, setter: fn(&mut Tag, String), remover: fn(&mut Tag)| {
        let trimmed = val.trim();
        if trimmed.is_empty() {
            remover(tag);
        } else {
            setter(tag, trimmed.to_string());
        }
    };

    set_or_remove(tag, &meta.title, |t, v| t.set_title(v), |t| t.remove_title());
    set_or_remove(tag, &meta.artist, |t, v| t.set_artist(v), |t| t.remove_artist());
    set_or_remove(tag, &meta.album, |t, v| t.set_album(v), |t| t.remove_album());
    set_or_remove(tag, &meta.genre, |t, v| t.set_genre(v), |t| t.remove_genre());
    set_or_remove(tag, &meta.comment, |t, v| t.set_comment(v), |t| t.remove_comment());

    if let Some(y) = year_val {
        tag.set_year(y);
    } else {
        tag.remove_year();
    }
    if let Some(tn) = track_val {
        tag.set_track(tn);
    } else {
        tag.remove_track();
    }

    let aa = meta.album_artist.trim();
    if aa.is_empty() {
        tag.remove_key(&ItemKey::AlbumArtist);
    } else {
        tag.insert_text(ItemKey::AlbumArtist, aa.to_string());
    }

    let comp = meta.composer.trim();
    if comp.is_empty() {
        tag.remove_key(&ItemKey::Composer);
    } else {
        tag.insert_text(ItemKey::Composer, comp.to_string());
    }

    tagged_file
        .save_to_path(path, WriteOptions::default())
        .map_err(|e| tr(lang, "err_meta_save").replace("{msg}", &e.to_string()))?;

    Ok(Track::from_path(path))
}

/// Write lyrics (plain or LRC-formatted) directly into the audio file's embedded Lyrics tag
/// while preserving existing embedded cover art.
pub fn save_embedded_lyrics(path: &Path, lyrics_text: &str, lang: Lang) -> Result<Track, String> {
    let parse_opts = ParseOptions::new()
        .read_cover_art(true)
        .parsing_mode(ParsingMode::Relaxed);
    let mut tagged_file = Probe::open(path)
        .map_err(|e| tr(lang, "err_open").replace("{msg}", &e.to_string()))?
        .options(parse_opts)
        .read()
        .map_err(|e| tr(lang, "err_tag_read").replace("{msg}", &e.to_string()))?;

    if tagged_file.primary_tag().is_none() {
        let tt = tagged_file.primary_tag_type();
        tagged_file.insert_tag(Tag::new(tt));
    }

    let tag = tagged_file
        .primary_tag_mut()
        .ok_or_else(|| tr(lang, "err_lyrics_unsupported").to_string())?;

    tag.remove_key(&ItemKey::Lyrics);
    if !lyrics_text.trim().is_empty() {
        tag.insert_text(ItemKey::Lyrics, lyrics_text.to_string());
    }

    tagged_file
        .save_to_path(path, WriteOptions::default())
        .map_err(|e| tr(lang, "err_lyrics_meta_save").replace("{msg}", &e.to_string()))?;

    Ok(Track::from_path(path))
}

/// Parse a ReplayGain value like "-3.50 dB", "+2.1 dB" or plain "-6.3" into dB.
fn parse_replaygain_db(s: &str) -> Option<f32> {
    let s = s.trim().trim_end_matches("dB").trim();
    s.parse::<f32>().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_track() -> Track {
        let mut t = Track {
            path: PathBuf::from("C:\\Music\\IU\\Lilac.flac"),
            format: "FLAC".to_string(),
            file_size_bytes: 30_000_000,
            modified_secs: 1700000000,
            added_secs: 1700000001,
            title: "라일락 (LILAC)".to_string(),
            artist: "아이유 (IU)".to_string(),
            album: "IU 5th Album 'LILAC'".to_string(),
            album_artist: "IU".to_string(),
            genre: "K-Pop".to_string(),
            year: Some(2021),
            track_number: Some(1),
            disc_number: Some(1),
            composer: "임수호".to_string(),
            comment: "Mastered 24bit".to_string(),
            embedded_lyrics: Some("나리는 꽃가루에 눈이 따끔해".to_string()),
            has_sidecar_subtitle: true,
            replaygain_gain_db: None,
            duration_secs: 214.0,
            bitrate_kbps: Some(1024),
            sample_rate_hz: Some(44100),
            bit_depth: Some(16),
            channels: Some(2),
            all_tags: vec![
                ("Publisher".to_string(), "EDAM Entertainment".to_string()),
                ("BPM".to_string(), "115".to_string()),
            ],
            searchable_lyrics: "나리는 꽃가루에 눈이 따끔해".to_string(),
            search_blob: String::new(),
        };
        t.search_blob = format!(
            "{} {} {} {} {} 2021 {} {} {} publisher edam entertainment bpm 115 {}",
            t.title,
            t.artist,
            t.album,
            t.genre,
            t.composer,
            t.comment,
            t.format,
            t.path.to_string_lossy(),
            t.searchable_lyrics
        )
        .to_lowercase();
        t
    }

    #[test]
    fn stale_cache_tracks_with_lyrics_tags_get_reparsed() {
        // FLAC "UNSYNCEDLYRICS" / ID3v2 "LYRICS" arrive as unknown tag keys;
        // tracks cached before the scanner read them must be re-parsed once.
        let mut t = sample_track();
        t.embedded_lyrics = None;
        t.all_tags = vec![("UNSYNCEDLYRICS".to_string(), "가사 줄들".to_string())];
        assert!(cached_track_needs_lyrics_reparse(&t));

        t.all_tags = vec![("Lyrics [Id3v2]".to_string(), "가사".to_string())];
        assert!(cached_track_needs_lyrics_reparse(&t));

        // Already has embedded lyrics, or no lyrics tag: reuse cache.
        t.embedded_lyrics = Some("가사".to_string());
        assert!(!cached_track_needs_lyrics_reparse(&t));
        t.embedded_lyrics = None;
        t.all_tags = vec![("Publisher".to_string(), "EDAM".to_string())];
        assert!(!cached_track_needs_lyrics_reparse(&t));

        // "LYRICIST" holds the writer's name, not lyrics: never re-parses.
        t.all_tags = vec![("Lyricist".to_string(), "Junny".to_string())];
        assert!(!cached_track_needs_lyrics_reparse(&t));

        assert!(is_lyrics_tag_key("unsyncedlyrics"));
        assert!(is_lyrics_tag_key("lyrics-xxx"));
        assert!(is_lyrics_tag_key("uslt"));
        assert!(!is_lyrics_tag_key("lyricist"));
    }

    #[test]
    fn test_all_metadata_search() {
        let t = sample_track();
        assert!(t.matches_query("라일락"));
        assert!(t.matches_query("edam"));
        assert!(t.matches_query("꽃가루"));
        assert!(t.matches_query("artist:아이유 year:2021 format:flac"));
        assert!(t.matches_query("lyrics:꽃가루"));
        assert!(t.matches_query("tag:115"));
        assert!(t.matches_query("bpm:115"));
        assert!(!t.matches_query("artist:아이유 year:2020"));
    }

    #[test]
    fn test_subject_field_search_priority() {
        let t = sample_track();
        assert!(t.matches_title_query("라일락"));
        assert!(!t.matches_title_query("IU"));
        assert!(t.matches_album_query("lilac"));
        assert!(!t.matches_album_query("라일락"));
        assert!(matches_text_query("아이유", &[t.artist.as_str()], &["artist", "아티스트", "가수"]));
        assert!(matches_text_query("title:라일락", &["라일락"], &["title"]));
        assert!(!matches_text_query("album:라일락", &["라일락"], &["title"]));
    }

    #[test]
    fn test_parse_replaygain_db() {
        assert_eq!(parse_replaygain_db("-3.50 dB"), Some(-3.5));
        assert_eq!(parse_replaygain_db("+2.1 dB"), Some(2.1));
        assert_eq!(parse_replaygain_db("-6.3"), Some(-6.3));
        assert_eq!(parse_replaygain_db("loud"), None);
    }

    #[test]
    fn test_album_art_disk_cache_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rustmusic_art_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_audio = dir.join("song.mp3"); // intentionally nonexistent

        // Prime the disk cache with a 64x64 PNG; the hit path must not need the audio file.
        let cache = art_cache_file(&fake_audio, 192);
        image::DynamicImage::new_rgb8(64, 64).save(&cache).unwrap();
        let (w, h, rgba) = load_album_art_rgba(&fake_audio, 192).unwrap();
        assert_eq!((w, h), (64, 64));
        assert_eq!(rgba.len(), 64 * 64 * 4);

        // A different size is a different cache key: miss + no audio file => None.
        assert!(load_album_art_rgba(&fake_audio, 512).is_none());

        let _ = std::fs::remove_file(&cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn size_zero_loads_original_resolution_and_caches_png() {
        let dir = std::env::temp_dir().join(format!("rustmusic_art_orig_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_audio = dir.join("song.mp3"); // intentionally nonexistent
        // Sidecar cover: non-square, bigger than any thumbnail size.
        image::DynamicImage::new_rgb8(300, 200)
            .save(dir.join("cover.png"))
            .unwrap();

        // size 0 keeps the original resolution ...
        let (w, h, _) = load_album_art_rgba(&fake_audio, 0).unwrap();
        assert_eq!((w, h), (300, 200));
        // ... and caches it losslessly under its own key.
        let cache = art_cache_file(&fake_audio, 0);
        assert!(cache.to_string_lossy().ends_with(".png"));
        assert!(cache.is_file());

        // The thumbnail path is unchanged: squared to the target size.
        let (w, h, _) = load_album_art_rgba(&fake_audio, 192).unwrap();
        assert_eq!((w, h), (192, 192));

        let _ = std::fs::remove_file(cache);
        let _ = std::fs::remove_file(art_cache_file(&fake_audio, 192));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn rgba_png_cover_caches_to_jpeg_thumbnail() {
        let dir = std::env::temp_dir().join(format!("rustmusic_art_rgba_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let fake_audio = dir.join("song.mp3");
        let cover_path = dir.join("cover.png");
        image::DynamicImage::new_rgba8(128, 128)
            .save(&cover_path)
            .unwrap();

        let (w, h, _) = load_album_art_rgba(&fake_audio, 192).unwrap();
        assert_eq!((w, h), (192, 192));

        let cache = art_cache_file(&fake_audio, 192);
        assert!(cache.to_string_lossy().ends_with(".jpg"));
        assert!(std::fs::metadata(&cache).unwrap().len() > 0);

        // Removing the sidecar must still hit the JPEG disk cache.
        std::fs::remove_file(&cover_path).unwrap();
        let (w2, h2, _) = load_album_art_rgba(&fake_audio, 192).unwrap();
        assert_eq!((w2, h2), (192, 192));

        let _ = std::fs::remove_file(cache);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn album_identity_requires_same_album_artist() {
        let t = sample_track();
        let mut same = t.clone();
        same.album_artist = format!(" {} ", t.album_artist);
        assert_eq!(t.album_identity(), same.album_identity());

        let mut other = t.clone();
        other.album_artist = "Other Artist".to_string();
        assert_ne!(t.album_identity(), other.album_identity());

        other.album = "Other Album".to_string();
        assert_ne!(t.album_identity(), other.album_identity());
    }

    #[test]
    fn id3v2_4_track_number_with_empty_total_parses() {
        let dir = std::env::temp_dir().join(format!("rustmusic_trck_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("empty_total.mp3");

        let mut frames = Vec::new();
        // ID3v2.4 TRCK "05/" (encoding + text + trailing NUL), as seen in real files.
        frames.extend_from_slice(b"TRCK");
        frames.extend_from_slice(&5u32.to_be_bytes());
        frames.extend_from_slice(&[0, 0]);
        frames.extend_from_slice(&[0, b'0', b'5', b'/', 0]);

        let mut tit2 = vec![3u8]; // UTF-8
        tit2.extend_from_slice("Track Test".as_bytes());
        frames.extend_from_slice(b"TIT2");
        frames.extend_from_slice(&(tit2.len() as u32).to_be_bytes());
        frames.extend_from_slice(&[0, 0]);
        frames.extend_from_slice(&tit2);

        let tag_size = frames.len() as u32;
        let mut bytes = b"ID3\x04\x00\x00".to_vec();
        bytes.extend_from_slice(&[
            ((tag_size >> 21) & 0x7f) as u8,
            ((tag_size >> 14) & 0x7f) as u8,
            ((tag_size >> 7) & 0x7f) as u8,
            (tag_size & 0x7f) as u8,
        ]);
        bytes.extend_from_slice(&frames);
        let frame_len = 144 * 128_000 / 44_100;
        for _ in 0..50 {
            let mut frame = vec![0u8; frame_len];
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
            bytes.extend_from_slice(&frame);
        }
        std::fs::write(&path, &bytes).unwrap();

        let track = Track::from_path(&path);
        assert_eq!(track.title, "Track Test");
        assert_eq!(track.track_number, Some(5));

        let mut cached = track.clone();
        cached.track_number = None;
        fill_missing_numbers_from_tags(&mut cached);
        assert_eq!(cached.track_number, Some(5));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_trailing_ape_tag_falls_back_to_id3v2() {
        let dir = std::env::temp_dir().join(format!("rustmusic_bad_ape_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("bad_ape.mp3");

        let mut frames = Vec::new();
        for (id, text) in [("TIT2", "Fallback Title"), ("TPE1", "Fallback Artist"), ("TALB", "Fallback Album")] {
            frames.extend_from_slice(id.as_bytes());
            frames.extend_from_slice(&(text.len() as u32 + 1).to_be_bytes());
            frames.extend_from_slice(&[0, 0]);
            frames.push(3); // UTF-8
            frames.extend_from_slice(text.as_bytes());
        }
        let tag_size = frames.len() as u32;
        let synchsafe = [
            ((tag_size >> 21) & 0x7f) as u8,
            ((tag_size >> 14) & 0x7f) as u8,
            ((tag_size >> 7) & 0x7f) as u8,
            (tag_size & 0x7f) as u8,
        ];
        let mut bytes = b"ID3\x03\x00\x00".to_vec();
        bytes.extend_from_slice(&synchsafe);
        bytes.extend_from_slice(&frames);

        // 100 valid 128kbps/44.1kHz MPEG-1 Layer III frames.
        let frame_len = 144 * 128_000 / 44_100;
        for _ in 0..100 {
            let mut frame = vec![0u8; frame_len];
            frame[..4].copy_from_slice(&[0xff, 0xfb, 0x90, 0x00]);
            bytes.extend_from_slice(&frame);
        }
        // Junk body for the stray APE footer (declared size 136773) with an
        // impossible item value size, followed by ID3v1.
        let mut filler = vec![0u8; 136_773];
        filler[..4].copy_from_slice(&[0xff, 0xff, 0xff, 0x7f]);
        bytes.extend_from_slice(&filler);
        let mut ape_footer = b"APETAGEX".to_vec();
        ape_footer.extend_from_slice(&2000u32.to_le_bytes());
        ape_footer.extend_from_slice(&136_773u32.to_le_bytes());
        ape_footer.extend_from_slice(&12u32.to_le_bytes());
        ape_footer.extend_from_slice(&0x8000_0000u32.to_le_bytes());
        ape_footer.extend_from_slice(&[0u8; 8]);
        bytes.extend_from_slice(&ape_footer);
        bytes.extend_from_slice(b"TAG");
        bytes.extend_from_slice(&[0u8; 125]);
        std::fs::write(&path, &bytes).unwrap();
        let direct = Probe::open(&path)
            .unwrap()
            .options(
                ParseOptions::new()
                    .read_cover_art(false)
                    .parsing_mode(ParsingMode::Relaxed),
            )
            .read();
        assert!(direct.is_err(), "fixture must fail direct lofty read");

        let track = Track::from_path(&path);
        assert_eq!(track.title, "Fallback Title");
        assert_eq!(track.artist, "Fallback Artist");
        assert_eq!(track.album, "Fallback Album");
        assert!(track.duration_secs > 1.0);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
