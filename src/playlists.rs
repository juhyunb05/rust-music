use crate::i18n::{tr, Lang};
use crate::subtitles::decode_text_bytes;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistFormat {
    Wpl,
    M3u8,
}

#[derive(Debug, Clone)]
pub struct Playlist {
    pub name: String,
    pub path: PathBuf,
    pub format: PlaylistFormat,
    pub tracks: Vec<PathBuf>,
}

/// Compare two filesystem paths reliably across platforms.
pub fn paths_equal(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| -> String {
        #[cfg(target_os = "windows")]
        {
            p.to_string_lossy()
                .replace('/', "\\")
                .trim_end_matches('\\')
                .to_lowercase()
        }
        #[cfg(target_os = "macos")]
        {
            p.to_string_lossy()
                .trim_end_matches('/')
                .to_lowercase()
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            p.to_string_lossy()
                .trim_end_matches('/')
                .to_string()
        }
    };
    norm(a) == norm(b)
}

/// Default playlist folder:
/// - Windows: `%USERPROFILE%\Music\Playlists` (WMP compatible)
/// - macOS / Unix: `$HOME/Music/Playlists`
pub fn default_playlists_dir() -> PathBuf {
    if let Some(music_dir) = crate::user_music_dir() {
        let dir = music_dir.join("Playlists");
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    let dir = crate::app_data_dir().join("Playlists");
    let _ = std::fs::create_dir_all(&dir);
    dir
}

pub fn sanitize_filename(name: &str) -> String {
    let invalid = ['\\', '/', ':', '*', '?', '"', '<', '>', '|'];
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| if invalid.contains(&c) { '_' } else { c })
        .collect();
    if cleaned.is_empty() {
        "Playlist".to_string()
    } else {
        cleaned
    }
}

fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            _ => out.push(c),
        }
    }
    out
}

fn xml_unescape(s: &str) -> String {
    s.replace("&quot;", "\"")
        .replace("&apos;", "'")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

fn resolve_entry_path(base_dir: &Path, raw: &str) -> PathBuf {
    let trimmed = raw.trim();
    let p = PathBuf::from(trimmed);
    if p.is_absolute() {
        p
    } else {
        let joined = base_dir.join(p);
        normalize_path(&joined)
    }
}

fn normalize_path(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Parse Windows Media Player `.wpl` / `.zpl` XML playlist
pub fn parse_wpl(path: &Path, content: &str) -> Playlist {
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let fallback_name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Playlist".to_string());

    let name = extract_tag_text(content, "title")
        .map(|t| xml_unescape(&t).trim().to_string())
        .filter(|t| !t.is_empty())
        .unwrap_or(fallback_name);

    let mut tracks = Vec::new();
    let mut rest = content;
    while let Some(pos) = rest.find("<media") {
        let after = &rest[pos..];
        let Some(end_tag) = after.find('>') else {
            break;
        };
        let tag = &after[..end_tag];
        if let Some(src) = extract_attr(tag, "src") {
            let unescaped = xml_unescape(&src);
            if !unescaped.trim().is_empty() {
                tracks.push(resolve_entry_path(base_dir, &unescaped));
            }
        }
        rest = &after[end_tag + 1..];
    }

    Playlist {
        name,
        path: path.to_path_buf(),
        format: PlaylistFormat::Wpl,
        tracks,
    }
}

fn extract_tag_text(xml: &str, tag: &str) -> Option<String> {
    let open = format!("<{}>", tag);
    let close = format!("</{}>", tag);
    let s = xml.find(&open)? + open.len();
    let e = xml[s..].find(&close)?;
    Some(xml[s..s + e].to_string())
}

fn extract_attr(tag: &str, attr: &str) -> Option<String> {
    for quote in ['"', '\''] {
        let needle = format!("{}={}", attr, quote);
        if let Some(start) = tag.find(&needle) {
            let val_start = start + needle.len();
            if let Some(end) = tag[val_start..].find(quote) {
                return Some(tag[val_start..val_start + end].to_string());
            }
        }
    }
    None
}

/// Parse `.m3u` / `.m3u8` playlist
pub fn parse_m3u(path: &Path, content: &str) -> Playlist {
    let base_dir = path.parent().unwrap_or_else(|| Path::new("."));
    let name = path
        .file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| "Playlist".to_string());

    let mut tracks = Vec::new();
    for line in content.lines() {
        let l = line.trim();
        if l.is_empty() || l.starts_with('#') {
            continue;
        }
        tracks.push(resolve_entry_path(base_dir, l));
    }

    Playlist {
        name,
        path: path.to_path_buf(),
        format: PlaylistFormat::M3u8,
        tracks,
    }
}

pub fn load_playlist_file(path: &Path, lang: Lang) -> Result<Playlist, String> {
    let bytes =
        std::fs::read(path).map_err(|e| tr(lang, "err_pl_read").replace("{msg}", &e.to_string()))?;
    let text = decode_text_bytes(&bytes);
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();

    match ext.as_str() {
        "wpl" | "zpl" => Ok(parse_wpl(path, &text)),
        "m3u" | "m3u8" => Ok(parse_m3u(path, &text)),
        _ => {
            if text.contains("<smil") || text.contains("<media") {
                Ok(parse_wpl(path, &text))
            } else {
                Ok(parse_m3u(path, &text))
            }
        }
    }
}

/// Save playlist in Windows Media Player `.wpl` or `.m3u8` format
pub fn save_playlist(pl: &Playlist, lang: Lang) -> Result<(), String> {
    if let Some(parent) = pl.path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    match pl.format {
        PlaylistFormat::Wpl => {
            let mut xml = String::new();
            xml.push_str("<?wpl version=\"1.0\"?>\r\n");
            xml.push_str("<smil>\r\n");
            xml.push_str("    <head>\r\n");
            xml.push_str("        <meta name=\"Generator\" content=\"Rust Music\"/>\r\n");
            xml.push_str(&format!(
                "        <meta name=\"ItemCount\" content=\"{}\"/>\r\n",
                pl.tracks.len()
            ));
            xml.push_str(&format!(
                "        <title>{}</title>\r\n",
                xml_escape(&pl.name)
            ));
            xml.push_str("    </head>\r\n");
            xml.push_str("    <body>\r\n");
            xml.push_str("        <seq>\r\n");
            for track_path in &pl.tracks {
                xml.push_str(&format!(
                    "            <media src=\"{}\"/>\r\n",
                    xml_escape(&track_path.to_string_lossy())
                ));
            }
            xml.push_str("        </seq>\r\n");
            xml.push_str("    </body>\r\n");
            xml.push_str("</smil>\r\n");
            std::fs::write(&pl.path, xml.as_bytes())
                .map_err(|e| tr(lang, "err_wpl_save").replace("{msg}", &e.to_string()))
        }
        PlaylistFormat::M3u8 => {
            let mut out = String::from("#EXTM3U\r\n");
            for track_path in &pl.tracks {
                out.push_str(&track_path.to_string_lossy());
                out.push_str("\r\n");
            }
            std::fs::write(&pl.path, out.as_bytes())
                .map_err(|e| tr(lang, "err_m3u8_save").replace("{msg}", &e.to_string()))
        }
    }
}

/// Discover all WMP-compatible playlists (`.wpl`, `.zpl`, `.m3u8`, `.m3u`) in the default WMP Playlists folder.
pub fn load_all_playlists() -> Vec<Playlist> {
    let dir = default_playlists_dir();
    let mut list = Vec::new();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let p = entry.path();
            if !p.is_file() {
                continue;
            }
            let ext = p
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase())
                .unwrap_or_default();
            if matches!(ext.as_str(), "wpl" | "zpl" | "m3u8" | "m3u") {
                if p.file_stem()
                    .and_then(|s| s.to_str())
                    .is_some_and(|s| s.eq_ignore_ascii_case("Favorites"))
                {
                    continue;
                }
                if let Ok(pl) = load_playlist_file(&p, Lang::Ko) {
                    list.push(pl);
                }
            }
        }
    }
    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

/// Create a new Windows Media Player `.wpl` playlist
pub fn create_wpl_playlist(name: &str, lang: Lang) -> Result<Playlist, String> {
    let clean_name = name.trim();
    if clean_name.is_empty() {
        return Err(tr(lang, "err_pl_name").to_string());
    }
    let dir = default_playlists_dir();
    let file_stem = sanitize_filename(clean_name);
    let mut path = dir.join(format!("{}.wpl", file_stem));
    let mut n = 2usize;
    while path.exists() {
        path = dir.join(format!("{} ({}).wpl", file_stem, n));
        n += 1;
    }
    let pl = Playlist {
        name: clean_name.to_string(),
        path,
        format: PlaylistFormat::Wpl,
        tracks: Vec::new(),
    };
    save_playlist(&pl, lang)?;
    Ok(pl)
}

pub fn delete_playlist_file(path: &Path, lang: Lang) -> Result<(), String> {
    if path.exists() {
        std::fs::remove_file(path)
            .map_err(|e| tr(lang, "err_pl_delete").replace("{msg}", &e.to_string()))?;
    }
    Ok(())
}

/// Sync Liked songs into `%USERPROFILE%\Music\Playlists\Favorites.wpl` for Windows Media Player compatibility
pub fn sync_favorites_wpl(liked_paths: &[PathBuf]) {
    let path = default_playlists_dir().join("Favorites.wpl");
    let pl = Playlist {
        name: "Favorites".to_string(),
        path,
        format: PlaylistFormat::Wpl,
        tracks: liked_paths.to_vec(),
    };
    let _ = save_playlist(&pl, Lang::Ko);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_wpl_roundtrip() {
        let dir = std::env::temp_dir();
        let path = dir.join("test_playlist_roundtrip.wpl");
        #[cfg(target_os = "windows")]
        let tracks = vec![
            PathBuf::from(r"C:\Music\Artist\Track & 1.mp3"),
            PathBuf::from(r"C:\Music\夜桜.flac"),
        ];
        #[cfg(not(target_os = "windows"))]
        let tracks = vec![
            PathBuf::from("/Music/Artist/Track & 1.mp3"),
            PathBuf::from("/Music/夜桜.flac"),
        ];
        let pl = Playlist {
            name: "Night & Chill <Mix>".to_string(),
            path: path.clone(),
            format: PlaylistFormat::Wpl,
            tracks,
        };
        save_playlist(&pl, Lang::Ko).expect("save wpl");
        let loaded = load_playlist_file(&path, Lang::Ko).expect("load wpl");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.name, pl.name);
        assert_eq!(loaded.format, PlaylistFormat::Wpl);
        assert_eq!(loaded.tracks.len(), 2);
        assert!(paths_equal(&loaded.tracks[0], &pl.tracks[0]));
        assert!(paths_equal(&loaded.tracks[1], &pl.tracks[1]));
    }

    #[test]
    fn test_m3u_roundtrip() {
        let dir = std::env::temp_dir();
        let path = dir.join("test_playlist_roundtrip.m3u8");
        #[cfg(target_os = "windows")]
        let tracks = vec![PathBuf::from(r"C:\Music\SongA.mp3")];
        #[cfg(not(target_os = "windows"))]
        let tracks = vec![PathBuf::from("/Music/SongA.mp3")];
        let pl = Playlist {
            name: "test_playlist_roundtrip".to_string(),
            path: path.clone(),
            format: PlaylistFormat::M3u8,
            tracks,
        };
        save_playlist(&pl, Lang::Ko).expect("save m3u8");
        let loaded = load_playlist_file(&path, Lang::Ko).expect("load m3u8");
        let _ = std::fs::remove_file(&path);
        assert_eq!(loaded.format, PlaylistFormat::M3u8);
        assert_eq!(loaded.tracks.len(), 1);
        assert!(paths_equal(&loaded.tracks[0], &pl.tracks[0]));
    }
}
