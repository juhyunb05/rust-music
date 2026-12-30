//! Musicolet-compatible library backups.
//!
//! One ZIP (`<music folder>/RMData/<timestamp>.zip`) per configured music folder
//! containing only tracks under that folder. Layout mirrors Musicolet 6.x:
//! every entry except `hash` is Blowfish/ECB/PKCS5 encrypted with `JSTMUSIC_2`,
//! `hash` is the lowercase MD5 of the plaintext `0.musicolet.backup` manifest,
//! and the manifest's `md5` map lists each payload's plaintext MD5.

use crate::metadata::Track;
use crate::playlists::Playlist;
use crate::recommend::ListeningHistory;
use blowfish::cipher::{BlockCipherDecrypt, BlockCipherEncrypt, KeyInit};
use blowfish::Blowfish;
use md5::{Digest, Md5};
use rusqlite::{params, Connection, OpenFlags};
use serde::Serialize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipArchive, ZipWriter};

const BLOWFISH_KEY: &[u8] = b"JSTMUSIC_2";
const MANIFEST_NAME: &str = "0.musicolet.backup";
const MANIFEST_VERSION: u32 = 522;
const RM_DATA_DIR: &str = "RMData";
const PREF_NAMES: [&str; 5] = ["PP", "RPN", "SSP", "USP", "OMV"];

const SONGS_SCHEMA: &str = "\
CREATE TABLE android_metadata (locale TEXT);
INSERT INTO android_metadata VALUES ('ko_KR');
CREATE TABLE TABLE_SONGS ( COL_PATH TEXT primary key, COL_TITLE TEXT COLLATE NOCASE, COL_ARTIST TEXT COLLATE NOCASE, COL_ALBUM TEXT COLLATE NOCASE, COL_GENRE TEXT COLLATE NOCASE, COL_COMPOSER TEXT, COL_YEAR INTEGER, COL_DURATION INTEGER, COL_TRACK_NO INTEGER, COL_DATE_ADDED INTEGER, COL_DATE_MODIFIED INTEGER, COL_NUM_PLAYED INTEGER DEFAULT 0, COL_LAST_PLAYED INTEGER DEFAULT 0, COL_LASTPOS INTEGER DEFAULT 0, album_artist TEXT COLLATE NOCASE, COL_NUM_PLAYED_W INTEGER DEFAULT 0, COL_NUM_PLAYED_M INTEGER DEFAULT 0, COL_NUM_PLAYED_Y INTEGER DEFAULT 0, COL_VIS_FLAGS INTEGER DEFAULT 0, COL_RATING INTEGER DEFAULT 0, COL_ENDPOINTS INTEGER DEFAULT 0, COL_GAINS TEXT, COL_LOGPATH TEXT, COL_EIJ TEXT );
";

const DEVICES_SCHEMA: &str = "\
CREATE TABLE android_metadata (locale TEXT);
INSERT INTO android_metadata VALUES ('ko_KR');
CREATE TABLE TABLE_DEVICES ( COL_ID INTEGER PRIMARY KEY AUTOINCREMENT, COL_NAME TEXT NOT NULL COLLATE NOCASE UNIQUE, COL_TYPE INTEGER NOT NULL DEFAULT 0 );
";

#[derive(Debug, Clone)]
pub struct BackupTrack {
    pub path: PathBuf,
    pub title: String,
    pub artist: String,
    pub album: String,
    pub album_artist: String,
    pub genre: String,
    pub composer: String,
    pub year: u32,
    /// 0 when unknown (Musicolet stores `1000 + track_number`).
    pub track_number: u32,
    pub duration_ms: i64,
    pub added_ms: i64,
    pub modified_ms: i64,
    pub plays: i64,
    pub last_played_ms: i64,
}

#[derive(Debug, Clone)]
pub struct BackupPlaylist {
    pub name: String,
    pub tracks: Vec<PathBuf>,
}

#[derive(Debug, Clone, Default)]
pub struct BackupSnapshot {
    pub directories: Vec<PathBuf>,
    pub tracks: Vec<BackupTrack>,
    pub liked_paths: Vec<PathBuf>,
    pub playlists: Vec<BackupPlaylist>,
}

impl BackupSnapshot {
    pub fn capture(
        config: &crate::config::AppConfig,
        tracks: &[Track],
        playlists: &[Playlist],
        history: &ListeningHistory,
    ) -> Self {
        let tracks = tracks
            .iter()
            .map(|t| {
                let stat = history.tracks.get(&crate::recommend::path_key(&t.path));
                BackupTrack {
                    path: t.path.clone(),
                    title: t.title.clone(),
                    artist: t.artist.clone(),
                    album: t.album.clone(),
                    album_artist: t.album_artist.clone(),
                    genre: t.genre.clone(),
                    composer: t.composer.clone(),
                    year: t.year.unwrap_or(0),
                    track_number: t.track_number.unwrap_or(0),
                    duration_ms: (t.duration_secs.max(0.0) * 1000.0).round() as i64,
                    added_ms: unix_secs_to_ms(t.effective_added_secs()),
                    modified_ms: unix_secs_to_ms(t.modified_secs),
                    plays: stat.map(|s| s.plays as i64).unwrap_or(0),
                    last_played_ms: stat.map(|s| unix_secs_to_ms(s.last_played_unix)).unwrap_or(0),
                }
            })
            .collect();
        let playlists = playlists
            .iter()
            .map(|p| BackupPlaylist { name: p.name.clone(), tracks: p.tracks.clone() })
            .collect();
        Self {
            directories: config.directories.clone(),
            tracks,
            liked_paths: config.liked_paths.clone(),
            playlists,
        }
    }
}

/// Writes one latest backup per configured music folder. Returns per-folder errors.
pub fn write_all(snapshot: &BackupSnapshot) -> Vec<String> {
    let mut errors = Vec::new();
    for dir in &snapshot.directories {
        if !dir.is_dir() {
            continue;
        }
        if let Err(e) = write_directory_backup(dir, snapshot) {
            errors.push(format!("{}: {e}", dir.display()));
        }
    }
    errors
}

fn unix_secs_to_ms(secs: u64) -> i64 {
    (secs.min(i64::MAX as u64 / 1000) * 1000) as i64
}

fn unknown_if_empty(s: &str) -> String {
    let t = s.trim();
    if t.is_empty() {
        "<unknown>".to_string()
    } else {
        t.to_string()
    }
}

#[derive(Debug, Clone)]
struct SongRow {
    col_path: String,
    title: String,
    artist: String,
    album: String,
    genre: String,
    composer: String,
    year: i64,
    duration_ms: i64,
    track_no: i64,
    date_added_ms: i64,
    date_modified_ms: i64,
    plays: i64,
    last_played_ms: i64,
    album_artist: String,
    log_path: String,
}

fn write_directory_backup(dir: &Path, snapshot: &BackupSnapshot) -> Result<(), String> {
    let mut rel_tracks: Vec<(String, &BackupTrack)> = snapshot
        .tracks
        .iter()
        .filter_map(|t| relative_under(dir, &t.path).map(|rel| (rel, t)))
        .collect();
    rel_tracks.sort_by(|a, b| {
        a.0.to_ascii_lowercase()
            .cmp(&b.0.to_ascii_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });

    let rels: Vec<String> = rel_tracks.iter().map(|(r, _)| r.clone()).collect();
    let saf = discover_saf_mapping(dir, &rels);

    let mut rows: Vec<SongRow> = Vec::with_capacity(rel_tracks.len());
    let mut lookup: HashMap<String, usize> = HashMap::with_capacity(rel_tracks.len());
    for (rel, t) in &rel_tracks {
        let (col_path, log_path) = match &saf {
            Some(m) => (
                format!("{}{}", m.uri_prefix, uri_encode(rel)),
                format!("{}{}", m.log_prefix, rel),
            ),
            None => {
                let raw = t.path.to_string_lossy().into_owned();
                (raw.clone(), raw)
            }
        };
        let plays = t.plays.max(0);
        let row = SongRow {
            col_path,
            title: unknown_if_empty(&t.title),
            artist: unknown_if_empty(&t.artist),
            album: unknown_if_empty(&t.album),
            genre: unknown_if_empty(&t.genre),
            composer: unknown_if_empty(&t.composer),
            year: t.year as i64,
            duration_ms: t.duration_ms.max(0),
            track_no: 1000 + t.track_number as i64,
            date_added_ms: t.added_ms.max(0),
            date_modified_ms: t.modified_ms.max(0),
            plays,
            last_played_ms: t.last_played_ms.max(0),
            album_artist: unknown_if_empty(&t.album_artist),
            log_path,
        };
        lookup.insert(crate::recommend::path_key(&t.path), rows.len());
        rows.push(row);
    }

    let mut entries: Vec<(String, Vec<u8>)> = Vec::new();

    // Structured playlists for this folder (only tracks inside this folder).
    let mut playlist_names: Vec<String> = Vec::new();
    let mut playlist_files: Vec<(String, Vec<u8>)> = Vec::new();
    let mut used_names: HashSet<String> = HashSet::new();
    for pl in &snapshot.playlists {
        let mut indices = Vec::new();
        for p in &pl.tracks {
            if let Some(&idx) = lookup.get(&crate::recommend::path_key(p)) {
                if indices.last() != Some(&idx) {
                    indices.push(idx);
                }
            }
        }
        if indices.is_empty() {
            continue;
        }
        let base = unique_playlist_name(&pl.name, &mut used_names);
        let json = serialize_track_list(indices.iter().map(|&i| &rows[i]));
        playlist_names.push(base.clone());
        playlist_files.push((format!("{base}.mpl"), json));
    }

    // Favorites (liked songs inside this folder).
    let fav_indices: Vec<usize> = snapshot
        .liked_paths
        .iter()
        .filter_map(|p| lookup.get(&crate::recommend::path_key(p)).copied())
        .collect();

    entries.push(("0.names".to_string(), java_serialize_string_list(&playlist_names)));
    entries.push(("0.favs".to_string(), serialize_track_list(fav_indices.iter().map(|&i| &rows[i]))));
    entries.extend(playlist_files);
    for name in PREF_NAMES {
        entries.push((name.to_string(), b"[]".to_vec()));
    }

    let songs_db = build_songs_db(&rows)?;
    let devices_db = build_devices_db()?;
    entries.push(("DB_SONGS_LOG".to_string(), songs_db));
    entries.push(("DB_BDN".to_string(), devices_db));
    entries.push(("0.qstk".to_string(), build_queue_json(&rows)));

    let mut md5_map: BTreeMap<String, String> = BTreeMap::new();
    for (name, plain) in &entries {
        md5_map.insert(name.clone(), md5_hex(plain));
    }
    let manifest = Manifest {
        v: MANIFEST_VERSION,
        time: (SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_millis() as i64)
            .unwrap_or(0)),
        md5: md5_map,
        equalizer: Equalizer { bands: 5, low: -1500, high: 1500 },
        db_file: "DB_SONGS_LOG",
        db_bdn: "DB_BDN",
        pcs: Vec::new(),
    };
    let manifest_bytes = serde_json::to_vec(&manifest).map_err(|e| e.to_string())?;
    let hash_bytes = md5_hex(&manifest_bytes).into_bytes();

    let rmdir = dir.join(RM_DATA_DIR);
    std::fs::create_dir_all(&rmdir)
        .map_err(|e| format!("create {}: {e}", rmdir.display()))?;
    let stamp = chrono::Local::now().format("%Y-%m-%d %H-%M-%S").to_string();
    let final_path = rmdir.join(format!("{stamp}.zip"));
    let tmp_path = rmdir.join(format!(".{stamp}.zip.tmp"));

    let write_result = (|| -> Result<(), String> {
        let file = File::create(&tmp_path)
            .map_err(|e| format!("create {}: {e}", tmp_path.display()))?;
        let mut zw = ZipWriter::new(file);
        let opts = SimpleFileOptions::default().compression_method(CompressionMethod::Deflated);
        let mut add = |name: &str, plain: &[u8], encrypt: bool| -> Result<(), String> {
            zw.start_file(name, opts).map_err(|e| e.to_string())?;
            if encrypt {
                let enc = blowfish_ecb_encrypt(plain);
                zw.write_all(&enc).map_err(|e| e.to_string())?;
            } else {
                zw.write_all(plain).map_err(|e| e.to_string())?;
            }
            Ok(())
        };
        for (name, plain) in &entries {
            add(name, plain, true)?;
        }
        add(MANIFEST_NAME, &manifest_bytes, true)?;
        add("hash", &hash_bytes, false)?;
        let finished = zw.finish().map_err(|e| e.to_string())?;
        drop(finished);

        if final_path.exists() {
            let _ = std::fs::remove_file(&final_path);
        }
        std::fs::rename(&tmp_path, &final_path)
            .map_err(|e| format!("rename {}: {e}", final_path.display()))?;
        Ok(())
    })();
    if let Err(e) = write_result {
        let _ = std::fs::remove_file(&tmp_path);
        return Err(e);
    }

    // Keep only the newest backup ZIP in RMData.
    if let Ok(rd) = std::fs::read_dir(&rmdir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path == final_path {
                continue;
            }
            let name = path
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or_default()
                .to_ascii_lowercase();
            if name.ends_with(".zip") || name.ends_with(".zip.tmp") {
                let _ = std::fs::remove_file(path);
            }
        }
    }
    crate::slog(&format!(
        "musicolet backup: {} ({} tracks)",
        final_path.display(),
        rows.len()
    ));
    Ok(())
}

fn unique_playlist_name(raw: &str, used: &mut HashSet<String>) -> String {
    let cleaned: String = raw
        .chars()
        .map(|c| if c == '/' || c == '\\' || c == '\0' { '_' } else { c })
        .collect();
    let base = cleaned.trim().trim_end_matches('.').trim();
    let base = if base.is_empty() || base == "." || base == ".." {
        "Playlist"
    } else {
        base
    };
    let mut candidate = base.to_string();
    let mut n = 2;
    while used.contains(&candidate.to_ascii_lowercase()) {
        candidate = format!("{base} ({n})");
        n += 1;
    }
    used.insert(candidate.to_ascii_lowercase());
    candidate
}

#[derive(Serialize)]
struct TrackListJson<'a> {
    #[serde(rename = "S_P")]
    paths: Vec<&'a str>,
    #[serde(rename = "S_T")]
    titles: Vec<&'a str>,
    #[serde(rename = "S_AL")]
    albums: Vec<&'a str>,
    #[serde(rename = "S_AR")]
    artists: Vec<&'a str>,
    #[serde(rename = "S_D")]
    durations_ms: Vec<i64>,
}

fn serialize_track_list<'a>(rows: impl Iterator<Item = &'a SongRow>) -> Vec<u8> {
    let mut list = TrackListJson {
        paths: Vec::new(),
        titles: Vec::new(),
        albums: Vec::new(),
        artists: Vec::new(),
        durations_ms: Vec::new(),
    };
    for row in rows {
        list.paths.push(&row.col_path);
        list.titles.push(&row.title);
        list.albums.push(&row.album);
        list.artists.push(&row.artist);
        list.durations_ms.push(row.duration_ms);
    }
    serde_json::to_vec(&list).unwrap_or_default()
}

fn build_queue_json(rows: &[SongRow]) -> Vec<u8> {
    #[derive(Serialize)]
    struct QueueFile<'a> {
        #[serde(rename = "S0_CPQ")]
        current: usize,
        #[serde(rename = "S0_PQ")]
        queues: Vec<QueueEntry<'a>>,
    }
    #[derive(Serialize)]
    struct QueueEntry<'a> {
        #[serde(rename = "S0_PQ_T")]
        title: &'a str,
        #[serde(rename = "S0_PQ_CPS")]
        current_pos: usize,
        #[serde(rename = "S0_PQ_LKP")]
        last_pos_ms: i64,
        #[serde(rename = "S0_PQ_OQS")]
        order: QueueTracks<'a>,
    }
    #[derive(Serialize)]
    struct QueueTracks<'a> {
        #[serde(rename = "S_P")]
        paths: Vec<&'a str>,
    }
    let queue = QueueEntry {
        title: "Rust Music",
        current_pos: 0,
        last_pos_ms: 0,
        order: QueueTracks { paths: rows.iter().map(|r| r.col_path.as_str()).collect() },
    };
    serde_json::to_vec(&QueueFile { current: 0, queues: vec![queue] }).unwrap_or_default()
}

#[derive(Serialize)]
struct Equalizer {
    #[serde(rename = "numberOfBands")]
    bands: u32,
    #[serde(rename = "bandLevelRange0")]
    low: i32,
    #[serde(rename = "bandLevelRange1")]
    high: i32,
}

#[derive(Serialize)]
struct Manifest {
    v: u32,
    time: i64,
    md5: BTreeMap<String, String>,
    equalizer: Equalizer,
    db_file: &'static str,
    #[serde(rename = "DB_BDN")]
    db_bdn: &'static str,
    pcs: Vec<String>,
}

fn java_serialize_string_list(names: &[String]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&[0xAC, 0xED, 0x00, 0x05, 0x73, 0x72, 0x00, 0x13]);
    out.extend_from_slice(b"java.util.ArrayList");
    out.extend_from_slice(&[0x78, 0x81, 0xD2, 0x1D, 0x99, 0xC7, 0x61, 0x9D]);
    out.extend_from_slice(&[0x03, 0x00, 0x01, 0x49, 0x00, 0x04]);
    out.extend_from_slice(b"size");
    out.extend_from_slice(&[0x78, 0x70]);
    out.extend_from_slice(&(names.len() as i32).to_be_bytes());
    out.extend_from_slice(&[0x77, 0x04]);
    out.extend_from_slice(&(names.len() as i32).to_be_bytes());
    for name in names {
        let encoded = java_modified_utf8(name);
        out.push(0x74);
        out.extend_from_slice(&(encoded.len().min(u16::MAX as usize) as u16).to_be_bytes());
        out.extend_from_slice(&encoded[..encoded.len().min(u16::MAX as usize)]);
    }
    out.push(0x78);
    out
}

fn java_modified_utf8(s: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for unit in s.encode_utf16() {
        match unit {
            0x0001..=0x007F => out.push(unit as u8),
            0x0000 | 0x0080..=0x07FF => {
                out.push(0xC0 | ((unit >> 6) as u8));
                out.push(0x80 | ((unit & 0x3F) as u8));
            }
            _ => {
                out.push(0xE0 | ((unit >> 12) as u8));
                out.push(0x80 | (((unit >> 6) & 0x3F) as u8));
                out.push(0x80 | ((unit & 0x3F) as u8));
            }
        }
    }
    out
}

fn md5_hex(data: &[u8]) -> String {
    let digest = Md5::digest(data);
    let mut out = String::with_capacity(32);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(out, "{b:02x}");
    }
    out
}

fn temp_db_path(tag: &str) -> PathBuf {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    std::env::temp_dir().join(format!(
        "rustmusic_musicolet_{tag}_{}_{n}_{nanos}.db",
        std::process::id()
    ))
}

fn build_songs_db(rows: &[SongRow]) -> Result<Vec<u8>, String> {
    let path = temp_db_path("songs");
    let build = (|| -> Result<(), String> {
        let mut conn = Connection::open(&path).map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA page_size=4096; PRAGMA auto_vacuum=1; PRAGMA journal_mode=DELETE;")
            .map_err(|e| e.to_string())?;
        conn.execute_batch(SONGS_SCHEMA).map_err(|e| e.to_string())?;
        let tx = conn.transaction().map_err(|e| e.to_string())?;
        {
            let mut stmt = tx
                .prepare(
                    "INSERT INTO TABLE_SONGS VALUES (?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,?12,?13,?14,?15,?16,?17,?18,?19,?20,?21,?22,?23,?24)",
                )
                .map_err(|e| e.to_string())?;
            for r in rows {
                stmt.execute(params![
                    r.col_path,
                    r.title,
                    r.artist,
                    r.album,
                    r.genre,
                    r.composer,
                    r.year,
                    r.duration_ms,
                    r.track_no,
                    r.date_added_ms,
                    r.date_modified_ms,
                    r.plays,
                    r.last_played_ms,
                    0i64,
                    r.album_artist,
                    r.plays,
                    r.plays,
                    r.plays,
                    3073i64,
                    0i64,
                    0i64,
                    "",
                    r.log_path,
                    Option::<String>::None,
                ])
                .map_err(|e| e.to_string())?;
            }
        }
        tx.commit().map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA user_version=8; VACUUM;").map_err(|e| e.to_string())?;
        drop(conn);
        Ok(())
    })();
    let result = build.and_then(|()| std::fs::read(&path).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-journal"));
    result
}

fn build_devices_db() -> Result<Vec<u8>, String> {
    let path = temp_db_path("devices");
    let build = (|| -> Result<(), String> {
        let conn = Connection::open(&path).map_err(|e| e.to_string())?;
        conn.execute_batch("PRAGMA page_size=4096; PRAGMA auto_vacuum=1; PRAGMA journal_mode=DELETE;")
            .map_err(|e| e.to_string())?;
        conn.execute_batch(DEVICES_SCHEMA).map_err(|e| e.to_string())?;
        conn.execute_batch("VACUUM;").map_err(|e| e.to_string())?;
        drop(conn);
        Ok(())
    })();
    let result = build.and_then(|()| std::fs::read(&path).map_err(|e| e.to_string()));
    let _ = std::fs::remove_file(&path);
    let _ = std::fs::remove_file(path.with_extension("db-journal"));
    result
}

type BlowfishCipher = Blowfish<byteorder::BE>;

fn blowfish_ecb_encrypt(plain: &[u8]) -> Vec<u8> {
    let cipher: BlowfishCipher =
        Blowfish::new_from_slice(BLOWFISH_KEY).expect("fixed Blowfish key");
    let pad = 8 - (plain.len() % 8);
    let mut buf = Vec::with_capacity(plain.len() + pad);
    buf.extend_from_slice(plain);
    buf.resize(plain.len() + pad, pad as u8);
    for chunk in buf.chunks_exact_mut(8) {
        let mut block = blowfish::cipher::Block::<BlowfishCipher>::default();
        block.copy_from_slice(chunk);
        cipher.encrypt_block(&mut block);
        chunk.copy_from_slice(&block);
    }
    buf
}

#[allow(dead_code)]
fn blowfish_ecb_decrypt(encrypted: &[u8]) -> Option<Vec<u8>> {
    if encrypted.is_empty() || encrypted.len() % 8 != 0 {
        return None;
    }
    let cipher: BlowfishCipher = Blowfish::new_from_slice(BLOWFISH_KEY).ok()?;
    let mut buf = encrypted.to_vec();
    for chunk in buf.chunks_exact_mut(8) {
        let mut block = blowfish::cipher::Block::<BlowfishCipher>::default();
        block.copy_from_slice(chunk);
        cipher.decrypt_block(&mut block);
        chunk.copy_from_slice(&block);
    }
    let pad = *buf.last()? as usize;
    if pad == 0 || pad > 8 || buf.len() < pad || !buf[buf.len() - pad..].iter().all(|&b| b == pad as u8) {
        return None;
    }
    buf.truncate(buf.len() - pad);
    Some(buf)
}

/// Android `Uri.encode` compatible percent encoding for a relative `/`-separated path.
fn uri_encode(rel: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(rel.len());
    for &b in rel.as_bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'!' | b'~' | b'\'' | b'(' | b')' | b'*') {
            out.push(b as char);
        } else {
            out.push('%');
            out.push(HEX[(b >> 4) as usize] as char);
            out.push(HEX[(b & 0x0F) as usize] as char);
        }
    }
    out
}

fn normalized_component(c: Component<'_>) -> String {
    let s = c.as_os_str().to_string_lossy().replace('\\', "/");
    #[cfg(windows)]
    {
        s.to_lowercase()
    }
    #[cfg(not(windows))]
    {
        s
    }
}

/// Relative `/`-separated path of `path` inside `dir`, matching case-insensitively on Windows.
fn relative_under(dir: &Path, path: &Path) -> Option<String> {
    let dir_parts: Vec<String> = dir
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(normalized_component)
        .collect();
    let path_parts: Vec<String> = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .map(normalized_component)
        .collect();
    if path_parts.len() <= dir_parts.len() || !path_parts.starts_with(&dir_parts) {
        return None;
    }
    let rel_components: Vec<String> = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .skip(dir_parts.len())
        .map(|c| c.as_os_str().to_string_lossy().replace('\\', "/"))
        .collect();
    Some(rel_components.join("/"))
}

struct SafMapping {
    uri_prefix: String,
    log_prefix: String,
}

/// Musicolet stores Android SAF content URIs, which cannot be derived from a PC path.
/// Learn the device's storage prefix from a nearby `Musicolet Backup/*.zip` if present;
/// returns `None` (plain paths are used) when no matching backup exists.
fn discover_saf_mapping(dir: &Path, rels: &[String]) -> Option<SafMapping> {
    if rels.is_empty() {
        return None;
    }
    let zip_path = find_musicolet_backup_zip(dir)?;
    let device_rows = read_musicolet_song_paths(&zip_path)?;
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for rel in rels {
        let enc = uri_encode(rel);
        for (uri, log) in &device_rows {
            if uri.len() < enc.len() {
                continue;
            }
            let tail = &uri[uri.len() - enc.len()..];
            if !tail.eq_ignore_ascii_case(&enc) {
                continue;
            }
            let Some(log) = log else { continue };
            if log.len() < rel.len() || !log[log.len() - rel.len()..].eq_ignore_ascii_case(rel) {
                continue;
            }
            let uri_prefix = uri[..uri.len() - enc.len()].to_string();
            let log_prefix = log[..log.len() - rel.len()].to_string();
            *counts.entry((uri_prefix, log_prefix)).or_insert(0) += 1;
            break;
        }
    }
    counts
        .into_iter()
        .max_by_key(|(_, count)| *count)
        .map(|((uri_prefix, log_prefix), _)| SafMapping { uri_prefix, log_prefix })
}

fn find_musicolet_backup_zip(dir: &Path) -> Option<PathBuf> {
    let mut best: Option<(SystemTime, PathBuf)> = None;
    for ancestor in dir.ancestors().take(4) {
        let candidate = ancestor.join("Musicolet Backup");
        let Ok(entries) = std::fs::read_dir(&candidate) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let is_zip = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            if !is_zip {
                continue;
            }
            let modified = entry
                .metadata()
                .and_then(|m| m.modified())
                .unwrap_or(UNIX_EPOCH);
            if best.as_ref().is_none_or(|(best_time, _)| modified > *best_time) {
                best = Some((modified, path));
            }
        }
    }
    best.map(|(_, path)| path)
}

fn read_musicolet_song_paths(zip_path: &Path) -> Option<Vec<(String, Option<String>)>> {
    let file = File::open(zip_path).ok()?;
    let mut archive = ZipArchive::new(file).ok()?;
    let mut encrypted = Vec::new();
    {
        let mut entry = archive.by_name("DB_SONGS_LOG").ok()?;
        entry.read_to_end(&mut encrypted).ok()?;
    }
    drop(archive);
    let plain = blowfish_ecb_decrypt(&encrypted)?;
    let db_path = temp_db_path("probe");
    if std::fs::write(&db_path, &plain).is_err() {
        return None;
    }
    let query = (|| -> Option<Vec<(String, Option<String>)>> {
        let conn = Connection::open_with_flags(
            &db_path,
            OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
        )
        .ok()?;
        let mut stmt = conn.prepare("SELECT COL_PATH, COL_LOGPATH FROM TABLE_SONGS").ok()?;
        let rows = stmt
            .query_map([], |row| Ok((row.get::<_, String>(0)?, row.get::<_, Option<String>>(1)?)))
            .ok()?
            .filter_map(|r| r.ok())
            .collect();
        Some(rows)
    })();
    let _ = std::fs::remove_file(&db_path);
    query
}

#[cfg(test)]
mod tests {
    use super::*;

    fn unique_test_dir(tag: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        std::env::temp_dir().join(format!("rustmusic_test_{tag}_{}_{nanos}", std::process::id()))
    }

    #[test]
    fn uri_encode_matches_android_rules() {
        assert_eq!(uri_encode("a b#(x).mp3"), "a%20b%23(x).mp3");
        assert_eq!(uri_encode("sub/한글.flac"), "sub%2F%ED%95%9C%EA%B8%80.flac");
    }

    #[test]
    fn java_list_bytes_match_musicolet() {
        let bytes = java_serialize_string_list(&["a".to_string()]);
        assert_eq!(&bytes[..4], &[0xAC, 0xED, 0x00, 0x05]);
        assert_eq!(*bytes.last().unwrap(), 0x78);
    }

    #[test]
    fn discovers_android_saf_prefix_from_nearby_backup() {
        let root = unique_test_dir("saf");
        let music_dir = root.join("Music");
        let backup_dir = root.join("Musicolet Backup");
        std::fs::create_dir_all(music_dir.join("Artist")).unwrap();
        std::fs::create_dir_all(&backup_dir).unwrap();

        let db_path = temp_db_path("saf_fixture");
        {
            let conn = Connection::open(&db_path).unwrap();
            conn.execute_batch(
                "CREATE TABLE TABLE_SONGS (COL_PATH TEXT, COL_LOGPATH TEXT);",
            )
            .unwrap();
            conn.execute(
                "INSERT INTO TABLE_SONGS VALUES (?1, ?2)",
                params![
                    "content://com.android.externalstorage.documents/tree/VOL%3AMusic/document/VOL%3AMusic%2FMusic%2FArtist%2Fsong.mp3",
                    "Storage/VOL/Music/Music/Artist/song.mp3"
                ],
            )
            .unwrap();
        }
        let db_bytes = std::fs::read(&db_path).unwrap();
        let _ = std::fs::remove_file(&db_path);
        let fixture_zip = backup_dir.join("2026-01-01 00-00-00.zip");
        {
            let mut zw = ZipWriter::new(File::create(&fixture_zip).unwrap());
            zw.start_file("DB_SONGS_LOG", SimpleFileOptions::default()).unwrap();
            zw.write_all(&blowfish_ecb_encrypt(&db_bytes)).unwrap();
            zw.finish().unwrap();
        }

        let mapping = discover_saf_mapping(&music_dir, &["Artist/song.mp3".to_string()]).unwrap();
        assert_eq!(
            mapping.uri_prefix,
            "content://com.android.externalstorage.documents/tree/VOL%3AMusic/document/VOL%3AMusic%2FMusic%2F"
        );
        assert_eq!(mapping.log_prefix, "Storage/VOL/Music/Music/");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn writes_valid_musicolet_backup_and_keeps_latest_only() {
        let root = unique_test_dir("backup");
        let music_dir = root.join("Music");
        std::fs::create_dir_all(&music_dir).unwrap();
        let track_path = music_dir.join("Artist - Album - 01 - Song.mp3");
        let other_path = root.join("Other").join("Other.mp3");
        let snapshot = BackupSnapshot {
            directories: vec![music_dir.clone()],
            tracks: vec![
                BackupTrack {
                    path: track_path.clone(),
                    title: "Song".into(),
                    artist: "Artist".into(),
                    album: "Album".into(),
                    album_artist: "Album Artist".into(),
                    genre: "Pop".into(),
                    composer: String::new(),
                    year: 2020,
                    track_number: 1,
                    duration_ms: 123_456,
                    added_ms: 1_700_000_000_000,
                    modified_ms: 1_700_000_100_000,
                    plays: 4,
                    last_played_ms: 1_710_000_000_000,
                },
                BackupTrack {
                    path: other_path,
                    title: "Other".into(),
                    artist: "Other".into(),
                    album: "Other".into(),
                    album_artist: "Other".into(),
                    genre: String::new(),
                    composer: String::new(),
                    year: 0,
                    track_number: 0,
                    duration_ms: 1000,
                    added_ms: 0,
                    modified_ms: 0,
                    plays: 0,
                    last_played_ms: 0,
                },
            ],
            liked_paths: vec![track_path.clone()],
            playlists: vec![BackupPlaylist {
                name: "Faves".into(),
                tracks: vec![track_path.clone()],
            }],
        };

        let errors = write_all(&snapshot);
        assert!(errors.is_empty(), "{errors:?}");
        let rmdir = music_dir.join(RM_DATA_DIR);
        let zips: Vec<PathBuf> = std::fs::read_dir(&rmdir)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("zip"))
            .collect();
        assert_eq!(zips.len(), 1);
        let zip_path = zips[0].clone();

        let mut archive = ZipArchive::new(File::open(&zip_path).unwrap()).unwrap();
        let mut hash = String::new();
        archive.by_name("hash").unwrap().read_to_string(&mut hash).unwrap();
        let mut enc_manifest = Vec::new();
        archive.by_name(MANIFEST_NAME).unwrap().read_to_end(&mut enc_manifest).unwrap();
        let manifest_plain = blowfish_ecb_decrypt(&enc_manifest).unwrap();
        assert_eq!(hash.trim(), md5_hex(&manifest_plain));
        let manifest: serde_json::Value = serde_json::from_slice(&manifest_plain).unwrap();
        assert_eq!(manifest["v"], MANIFEST_VERSION);
        let md5_map = manifest["md5"].as_object().unwrap();
        assert_eq!(md5_map.len(), 11, "{md5_map:?}");
        for (name, expected) in md5_map {
            let mut enc = Vec::new();
            archive.by_name(name).unwrap().read_to_end(&mut enc).unwrap();
            let plain = blowfish_ecb_decrypt(&enc).unwrap();
            assert_eq!(expected.as_str().unwrap(), md5_hex(&plain), "{name}");
            if name == "0.favs" {
                let favs: serde_json::Value = serde_json::from_slice(&plain).unwrap();
                assert_eq!(favs["S_P"].as_array().unwrap().len(), 1);
                assert_eq!(favs["S_P"][0], track_path.to_string_lossy().as_ref());
                assert_eq!(favs["S_D"][0], 123_456);
            }
            if name == "DB_SONGS_LOG" {
                let db_path = temp_db_path("testcheck");
                std::fs::write(&db_path, &plain).unwrap();
                let conn = Connection::open_with_flags(
                    &db_path,
                    OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
                )
                .unwrap();
                let count: i64 = conn.query_row("SELECT count(*) FROM TABLE_SONGS", [], |r| r.get(0)).unwrap();
                assert_eq!(count, 1);
                let (title, track_no, plays): (String, i64, i64) = conn
                    .query_row(
                        "SELECT COL_TITLE, COL_TRACK_NO, COL_NUM_PLAYED FROM TABLE_SONGS",
                        [],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
                    )
                    .unwrap();
                assert_eq!((title.as_str(), track_no, plays), ("Song", 1001, 4));
                drop(conn);
                let _ = std::fs::remove_file(&db_path);
            }
        }

        // Second run must leave exactly one (newest) zip behind.
        let errors = write_all(&snapshot);
        assert!(errors.is_empty(), "{errors:?}");
        let zips_after = std::fs::read_dir(&rmdir)
            .unwrap()
            .flatten()
            .filter(|e| e.path().extension().and_then(|e| e.to_str()) == Some("zip"))
            .count();
        assert_eq!(zips_after, 1);

        let _ = std::fs::remove_dir_all(&root);
    }
}
