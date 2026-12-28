use crate::config::CloudSourceConfig;
use crate::metadata::Track;
use crate::playlists::{save_playlist, Playlist, PlaylistFormat};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

pub const SYNC_DIR_NAME: &str = ".rustmusicdata";
pub const INDEX_FILE: &str = "index.json";
pub const LIKES_FILE: &str = "likes.json";
pub const PLAYLISTS_FILE: &str = "playlists.json";
const SYNC_SCHEMA_VERSION: u32 = 1;

/// Portable cross-OS / cross-cloud key for matching the same audio file across
/// Windows paths, macOS mounts, Google Drive API, and WebDAV.
pub fn portable_track_key(filename: &str, file_size_bytes: u64) -> String {
    let name = filename.trim().to_lowercase();
    if file_size_bytes > 0 {
        format!("{name}|{file_size_bytes}")
    } else {
        name
    }
}

pub fn track_filename(path: &Path) -> String {
    path.file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default()
        .to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedTrack {
    pub key: String,
    pub filename: String,
    pub file_size_bytes: u64,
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
    pub replaygain_gain_db: Option<f32>,
    pub duration_secs: f64,
    pub bitrate_kbps: Option<u32>,
    pub sample_rate_hz: Option<u32>,
    pub bit_depth: Option<u8>,
    pub channels: Option<u8>,
    #[serde(default)]
    pub all_tags: Vec<(String, String)>,
}

impl SyncedTrack {
    pub fn from_track(t: &Track) -> Self {
        let filename = track_filename(&t.path);
        let key = portable_track_key(&filename, t.file_size_bytes);
        Self {
            key,
            filename,
            file_size_bytes: t.file_size_bytes,
            title: t.title.clone(),
            artist: t.artist.clone(),
            album: t.album.clone(),
            album_artist: t.album_artist.clone(),
            genre: t.genre.clone(),
            year: t.year,
            track_number: t.track_number,
            disc_number: t.disc_number,
            composer: t.composer.clone(),
            comment: t.comment.clone(),
            embedded_lyrics: t.embedded_lyrics.clone(),
            replaygain_gain_db: t.replaygain_gain_db,
            duration_secs: t.duration_secs,
            bitrate_kbps: t.bitrate_kbps,
            sample_rate_hz: t.sample_rate_hz,
            bit_depth: t.bit_depth,
            channels: t.channels,
            all_tags: t.all_tags.clone(),
        }
    }

    pub fn into_track(self, target_path: PathBuf) -> Track {
        let format = Path::new(&self.filename)
            .extension()
            .and_then(|e| e.to_str())
            .map(|s| s.to_ascii_uppercase())
            .unwrap_or_else(|| "AUDIO".to_string());
        let searchable_lyrics = self
            .embedded_lyrics
            .as_deref()
            .unwrap_or("")
            .to_lowercase();
        let mut t = Track {
            path: target_path,
            format,
            file_size_bytes: self.file_size_bytes,
            modified_secs: 0,
            added_secs: crate::metadata::now_unix_secs(),
            title: self.title,
            artist: self.artist,
            album: self.album,
            album_artist: self.album_artist,
            genre: self.genre,
            year: self.year,
            track_number: self.track_number,
            disc_number: self.disc_number,
            composer: self.composer,
            comment: self.comment,
            embedded_lyrics: self.embedded_lyrics,
            has_sidecar_subtitle: false,
            replaygain_gain_db: self.replaygain_gain_db,
            duration_secs: self.duration_secs,
            bitrate_kbps: self.bitrate_kbps,
            sample_rate_hz: self.sample_rate_hz,
            bit_depth: self.bit_depth,
            channels: self.channels,
            all_tags: self.all_tags,
            searchable_lyrics,
            search_blob: String::new(),
        };
        t.rebuild_search_blob();
        t
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CloudIndex {
    pub version: u32,
    pub updated_at: u64,
    pub tracks: Vec<SyncedTrack>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedLikes {
    pub version: u32,
    pub updated_at: u64,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedPlaylist {
    pub name: String,
    pub keys: Vec<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SyncedPlaylists {
    pub version: u32,
    pub updated_at: u64,
    pub playlists: Vec<SyncedPlaylist>,
}

/// Complete snapshot read from a `.rustmusicdata` folder.
#[derive(Debug, Clone, Default)]
pub struct SyncSnapshot {
    pub index: Option<CloudIndex>,
    pub likes: Option<SyncedLikes>,
    pub playlists: Option<SyncedPlaylists>,
}

fn write_json_atomic(path: &Path, json: &str) -> Result<(), String> {
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, json).map_err(|e| format!("임시 파일 쓰기 실패 ({}): {e}", tmp.display()))?;
    std::fs::rename(&tmp, path).map_err(|e| format!("파일 저장 실패 ({}): {e}", path.display()))?;
    Ok(())
}

/// Export metadata index, likes, and playlists into `<root_dir>/.rustmusicdata/`.
pub fn export_to_local_dir(
    root_dir: &Path,
    tracks: &[Track],
    liked_paths: &[PathBuf],
    playlists: &[Playlist],
) -> Result<(usize, usize, usize), String> {
    let sync_dir = root_dir.join(SYNC_DIR_NAME);
    std::fs::create_dir_all(&sync_dir)
        .map_err(|e| format!(".rustmusicdata 폴더 생성 실패: {e}"))?;

    let now = crate::cloud::now_unix_secs();

    // Build lookup path -> portable key from current library
    let mut path_to_key: HashMap<String, String> = HashMap::with_capacity(tracks.len());
    let mut synced_tracks: Vec<SyncedTrack> = Vec::with_capacity(tracks.len());
    for t in tracks {
        // Only export tracks that have meaningful metadata
        if t.duration_secs > 0.0 || !t.all_tags.is_empty() {
            let st = SyncedTrack::from_track(t);
            path_to_key.insert(crate::recommend::path_key(&t.path), st.key.clone());
            synced_tracks.push(st);
        }
    }

    let resolve_key = |p: &Path| -> String {
        path_to_key
            .get(&crate::recommend::path_key(p))
            .cloned()
            .unwrap_or_else(|| {
                let fname = track_filename(p);
                let sz = std::fs::metadata(p).map(|m| m.len()).unwrap_or(0);
                portable_track_key(&fname, sz)
            })
    };

    let mut liked_keys: Vec<String> = Vec::new();
    let mut seen_likes: HashSet<String> = HashSet::new();
    for p in liked_paths {
        let k = resolve_key(p);
        if !k.is_empty() && seen_likes.insert(k.clone()) {
            liked_keys.push(k);
        }
    }

    let synced_playlists: Vec<SyncedPlaylist> = playlists
        .iter()
        .filter(|pl| !pl.name.eq_ignore_ascii_case("Favorites"))
        .map(|pl| SyncedPlaylist {
            name: pl.name.clone(),
            keys: pl.tracks.iter().map(|p| resolve_key(p)).collect(),
        })
        .collect();

    let index = CloudIndex {
        version: SYNC_SCHEMA_VERSION,
        updated_at: now,
        tracks: synced_tracks,
    };
    let likes = SyncedLikes {
        version: SYNC_SCHEMA_VERSION,
        updated_at: now,
        keys: liked_keys,
    };
    let pls = SyncedPlaylists {
        version: SYNC_SCHEMA_VERSION,
        updated_at: now,
        playlists: synced_playlists,
    };

    let idx_json = serde_json::to_string(&index).map_err(|e| format!("index 직렬화 실패: {e}"))?;
    let likes_json =
        serde_json::to_string_pretty(&likes).map_err(|e| format!("likes 직렬화 실패: {e}"))?;
    let pls_json =
        serde_json::to_string_pretty(&pls).map_err(|e| format!("playlists 직렬화 실패: {e}"))?;

    write_json_atomic(&sync_dir.join(INDEX_FILE), &idx_json)?;
    write_json_atomic(&sync_dir.join(LIKES_FILE), &likes_json)?;
    write_json_atomic(&sync_dir.join(PLAYLISTS_FILE), &pls_json)?;

    Ok((index.tracks.len(), likes.keys.len(), pls.playlists.len()))
}

/// Read `.rustmusicdata/` from a local or OS-mounted directory.
pub fn load_from_local_dir(root_dir: &Path) -> SyncSnapshot {
    let sync_dir = root_dir.join(SYNC_DIR_NAME);
    if !sync_dir.is_dir() {
        return SyncSnapshot::default();
    }
    let index = std::fs::read_to_string(sync_dir.join(INDEX_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let likes = std::fs::read_to_string(sync_dir.join(LIKES_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let playlists = std::fs::read_to_string(sync_dir.join(PLAYLISTS_FILE))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    SyncSnapshot {
        index,
        likes,
        playlists,
    }
}

/// Build a lookup map from portable keys (both `name|size` and `name`) to `SyncedTrack`.
pub fn build_index_map(index: &CloudIndex) -> HashMap<String, SyncedTrack> {
    let mut map = HashMap::with_capacity(index.tracks.len() * 2);
    for st in &index.tracks {
        map.insert(st.key.clone(), st.clone());
        let name_only = st.filename.trim().to_lowercase();
        map.entry(name_only).or_insert_with(|| st.clone());
    }
    map
}

/// Look up a `SyncedTrack` for a file using `name|size` first, then `name`.
pub fn find_in_index<'a>(
    map: &'a HashMap<String, SyncedTrack>,
    filename: &str,
    file_size: u64,
) -> Option<&'a SyncedTrack> {
    let exact = portable_track_key(filename, file_size);
    map.get(&exact)
        .or_else(|| map.get(&filename.trim().to_lowercase()))
}

/// Fetch `.rustmusicdata/` files from a Google Drive or WebDAV source (read-only).
pub fn load_from_cloud_source(source: &mut CloudSourceConfig) -> SyncSnapshot {
    let files = crate::cloud::list_sync_dir_files(source);
    if files.is_empty() {
        return SyncSnapshot::default();
    }
    let index = files
        .get(INDEX_FILE)
        .and_then(|loc| crate::cloud::download_sync_json(source, loc))
        .and_then(|s| serde_json::from_str(&s).ok());
    let likes = files
        .get(LIKES_FILE)
        .and_then(|loc| crate::cloud::download_sync_json(source, loc))
        .and_then(|s| serde_json::from_str(&s).ok());
    let playlists = files
        .get(PLAYLISTS_FILE)
        .and_then(|loc| crate::cloud::download_sync_json(source, loc))
        .and_then(|s| serde_json::from_str(&s).ok());
    SyncSnapshot {
        index,
        likes,
        playlists,
    }
}

/// Merge synced likes & playlists into the local library paths, returning
/// `(added_likes, merged_playlists)`.
pub fn apply_likes_and_playlists(
    tracks: &[Track],
    liked_paths: &mut Vec<PathBuf>,
    existing_playlists: &mut Vec<Playlist>,
    snapshot: &SyncSnapshot,
    lang: crate::i18n::Lang,
) -> (usize, usize) {
    // Map portable key -> Track PathBuf (preferring local over cloud when both exist)
    let mut key_to_path: HashMap<String, PathBuf> = HashMap::with_capacity(tracks.len() * 2);
    for t in tracks {
        let is_cloud = crate::cloud::is_cloud_path(&t.path);
        let fname = track_filename(&t.path);
        let exact = portable_track_key(&fname, t.file_size_bytes);
        let name_only = fname.trim().to_lowercase();
        if !is_cloud || !key_to_path.contains_key(&exact) {
            key_to_path.insert(exact, t.path.clone());
        }
        if !is_cloud || !key_to_path.contains_key(&name_only) {
            key_to_path.insert(name_only, t.path.clone());
        }
    }

    let resolve_path = |k: &str| -> Option<PathBuf> {
        if let Some(p) = key_to_path.get(k) {
            return Some(p.clone());
        }
        let name_only = k.split('|').next().unwrap_or(k);
        key_to_path.get(name_only).cloned()
    };

    let mut added_likes = 0usize;
    if let Some(ref likes) = snapshot.likes {
        let mut existing_keys: HashSet<String> = liked_paths
            .iter()
            .map(|p| crate::recommend::path_key(p))
            .collect();
        for k in &likes.keys {
            if let Some(p) = resolve_path(k) {
                if existing_keys.insert(crate::recommend::path_key(&p)) {
                    liked_paths.push(p);
                    added_likes += 1;
                }
            }
        }
    }

    let mut merged_pls = 0usize;
    if let Some(ref pls) = snapshot.playlists {
        let pl_dir = crate::playlists::default_playlists_dir();
        for sp in &pls.playlists {
            let resolved: Vec<PathBuf> = sp.keys.iter().filter_map(|k| resolve_path(k)).collect();
            if let Some(existing) = existing_playlists
                .iter_mut()
                .find(|p| p.name.eq_ignore_ascii_case(&sp.name))
            {
                let mut seen: HashSet<String> = existing
                    .tracks
                    .iter()
                    .map(|p| crate::recommend::path_key(p))
                    .collect();
                for p in resolved {
                    if seen.insert(crate::recommend::path_key(&p)) {
                        existing.tracks.push(p);
                    }
                }
                let _ = save_playlist(existing, lang);
            } else {
                let safe_name = crate::playlists::sanitize_filename(&sp.name);
                let pl = Playlist {
                    name: sp.name.clone(),
                    path: pl_dir.join(format!("{safe_name}.wpl")),
                    format: PlaylistFormat::Wpl,
                    tracks: resolved,
                };
                let _ = save_playlist(&pl, lang);
                existing_playlists.push(pl);
            }
            merged_pls += 1;
        }
    }

    (added_likes, merged_pls)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_key_normalizes_case_and_size() {
        assert_eq!(
            portable_track_key("IU - Lilac.FLAC", 12345),
            "iu - lilac.flac|12345"
        );
        assert_eq!(portable_track_key("Solo.mp3", 0), "solo.mp3");
    }

    #[test]
    fn local_sync_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rustmusic_sync_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let track = Track {
            path: dir.join("IU - Lilac.flac"),
            format: "FLAC".into(),
            file_size_bytes: 55555,
            modified_secs: 1,
            added_secs: 1,
            title: "라일락".into(),
            artist: "아이유".into(),
            album: "LILAC".into(),
            album_artist: "아이유".into(),
            genre: "K-Pop".into(),
            year: Some(2021),
            track_number: Some(1),
            disc_number: Some(1),
            composer: String::new(),
            comment: String::new(),
            embedded_lyrics: None,
            has_sidecar_subtitle: false,
            replaygain_gain_db: None,
            duration_secs: 214.0,
            bitrate_kbps: Some(1000),
            sample_rate_hz: Some(44100),
            bit_depth: Some(16),
            channels: Some(2),
            all_tags: vec![],
            searchable_lyrics: String::new(),
            search_blob: String::new(),
        };

        let pls = vec![Playlist {
            name: "Night Mix".into(),
            path: dir.join("Night Mix.wpl"),
            format: PlaylistFormat::Wpl,
            tracks: vec![track.path.clone()],
        }];

        let (ti, li, pi) =
            export_to_local_dir(&dir, &[track.clone()], &[track.path.clone()], &pls).unwrap();
        assert_eq!((ti, li, pi), (1, 1, 1));

        let snap = load_from_local_dir(&dir);
        assert_eq!(snap.index.as_ref().unwrap().tracks.len(), 1);
        assert_eq!(snap.likes.as_ref().unwrap().keys, vec!["iu - lilac.flac|55555"]);
        assert_eq!(snap.playlists.as_ref().unwrap().playlists[0].name, "Night Mix");

        let map = build_index_map(snap.index.as_ref().unwrap());
        let hit = find_in_index(&map, "IU - Lilac.flac", 55555).unwrap();
        assert_eq!(hit.title, "라일락");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
