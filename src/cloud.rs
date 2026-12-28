use crate::config::{CloudSourceConfig, CloudSourceKind};
use crate::metadata::{is_supported_audio_file, Track};
pub use crate::metadata::now_unix_secs;
use lofty::config::ParseOptions;
use lofty::file::{AudioFile, TaggedFileExt};
use lofty::probe::Probe;
use lofty::tag::{Accessor, ItemKey};
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashSet, VecDeque};
use std::hash::{Hash, Hasher};
use std::io::{Cursor, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

const HEADER_RANGE_BYTES: u64 = 128 * 1024; // 128 KB initial probe (fewer 2nd round-trips)
const MAX_HEADER_RANGE_BYTES: u64 = 4 * 1024 * 1024; // 4 MB cap for ID3v2 / FLAC PICTURE blocks
const AUDIO_FRAME_PROBE_BYTES: u64 = 16 * 1024; // Trailing audio bytes after tag so lofty finds sync frames
const TAIL_RANGE_BYTES: u64 = 32 * 1024; // 32 KB (ID3v1 / APEv2 fallback)

/// In-memory snapshot of configured cloud sources so background album-art workers
/// can fetch embedded cover art via HTTP Range without threading AppConfig everywhere.
fn active_sources_store() -> &'static Mutex<Vec<CloudSourceConfig>> {
    static STORE: OnceLock<Mutex<Vec<CloudSourceConfig>>> = OnceLock::new();
    STORE.get_or_init(|| Mutex::new(Vec::new()))
}

pub fn set_active_sources(sources: &[CloudSourceConfig]) {
    if let Ok(mut guard) = active_sources_store().lock() {
        *guard = sources.to_vec();
    }
}

fn get_active_source(source_id: &str) -> Option<CloudSourceConfig> {
    active_sources_store()
        .lock()
        .ok()
        .and_then(|g| g.iter().find(|s| s.id == source_id).cloned())
}
const WEBDAV_PREFIX: &str = "webdav://";
const GDRIVE_PREFIX: &str = "gdrive://";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CloudPathRef {
    WebDav {
        source_id: String,
        url_path: String,
    },
    GoogleDrive {
        source_id: String,
        file_id: String,
        filename: String,
    },
}

#[derive(Debug, Clone)]
pub struct CloudEntry {
    pub virtual_path: PathBuf,
    pub filename: String,
    pub file_size: u64,
    pub modified_secs: u64,
    /// Full download URL for WebDAV; Drive file ID for Google Drive.
    pub remote_locator: String,
}

#[derive(Debug, Clone)]
pub struct GDriveTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: u64,
}

pub fn generate_source_id() -> String {
    let mut h = DefaultHasher::new();
    SystemTime::now().hash(&mut h);
    std::process::id().hash(&mut h);
    format!("{:012x}", h.finish() & 0xffff_ffff_ffff)
}

pub fn is_cloud_path(path: &Path) -> bool {
    let s = path.to_string_lossy();
    s.starts_with(WEBDAV_PREFIX) || s.starts_with(GDRIVE_PREFIX)
}

/// Returns true if the OS reports this file as an online-only / evicted cloud placeholder
/// (without reading file contents or triggering a download).
pub fn is_cloud_placeholder(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else {
        return false;
    };
    #[cfg(target_os = "macos")]
    {
        use std::os::macos::fs::MetadataExt;
        // SF_DATALESS (0x40000000): macOS File Provider evicted / online-only file.
        const SF_DATALESS: u32 = 0x4000_0000;
        return (meta.st_flags() & SF_DATALESS) != 0;
    }
    #[cfg(target_os = "windows")]
    {
        use std::os::windows::fs::MetadataExt;
        // Cloud Files API / OneDrive / Drive placeholder attributes.
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        let attrs = meta.file_attributes();
        return (attrs
            & (FILE_ATTRIBUTE_OFFLINE
                | FILE_ATTRIBUTE_RECALL_ON_OPEN
                | FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS))
            != 0;
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        let _ = meta;
        false
    }
}

/// Returns true if `path` resides inside a known OS cloud streaming mount
/// (Google Drive for Desktop, iCloud Drive, OneDrive, Dropbox).
pub fn is_cloud_mount_path(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/").to_lowercase();
    const MARKERS: &[&str] = &[
        "/library/cloudstorage/",
        "/library/mobile documents/",
        "/volumes/googledrive",
        "/google drive/",
        "/my drive/",
        "/내 드라이브/",
        "/onedrive",
        "/icloud drive/",
        "/dropbox/",
    ];
    MARKERS.iter().any(|m| norm.contains(m))
}

/// On Windows, virtual streaming drives like Google Drive for Desktop may not
/// always expose Cloud Files placeholder attributes consistently, whereas
/// OneDrive/iCloud/Dropbox hydrated files clear placeholder flags reliably.
#[cfg(target_os = "windows")]
fn is_virtual_streaming_mount_path(path: &Path) -> bool {
    let norm = path.to_string_lossy().replace('\\', "/").to_lowercase();
    const MARKERS: &[&str] = &["/google drive/", "/my drive/", "/내 드라이브/"];
    MARKERS.iter().any(|m| norm.contains(m))
}

/// Returns true for local-looking files whose contents must NOT be eagerly read
/// during scanning, thumbnailing, or background audio analysis.
pub fn is_deferred_local_file(path: &Path) -> bool {
    if is_cloud_placeholder(path) {
        return true;
    }
    #[cfg(target_os = "windows")]
    {
        is_virtual_streaming_mount_path(path)
    }
    #[cfg(not(target_os = "windows"))]
    {
        is_cloud_mount_path(path)
    }
}

/// Build a lightweight Track stub using only `stat` metadata and path/filename
/// (never opens or reads the file, so OS cloud mounts will NOT download it).
pub fn build_cloud_mount_stub_track(path: &Path) -> Track {
    let (file_size_bytes, modified_secs) = std::fs::metadata(path)
        .map(|m| {
            let mt = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (m.len(), mt)
        })
        .unwrap_or((0, 0));

    let filename = path
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or_default();
    let (artist, title) = filename_to_artist_title(filename);
    let album = path
        .parent()
        .and_then(|p| p.file_name())
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_string();
    let format = format_from_filename(filename);

    let mut track = Track {
        path: path.to_path_buf(),
        format,
        file_size_bytes,
        modified_secs,
        added_secs: now_unix_secs(),
        title,
        artist,
        album,
        album_artist: String::new(),
        genre: String::new(),
        year: None,
        track_number: None,
        disc_number: None,
        composer: String::new(),
        comment: String::new(),
        embedded_lyrics: None,
        has_sidecar_subtitle: false,
        replaygain_gain_db: None,
        duration_secs: 0.0,
        bitrate_kbps: None,
        sample_rate_hz: None,
        bit_depth: None,
        channels: None,
        all_tags: Vec::new(),
        searchable_lyrics: String::new(),
        search_blob: String::new(),
    };
    track.rebuild_search_blob();
    track
}

pub fn make_webdav_path(source_id: &str, url: &str) -> PathBuf {
    PathBuf::from(format!("{WEBDAV_PREFIX}{source_id}/{url}"))
}

pub fn make_gdrive_path(source_id: &str, file_id: &str, filename: &str) -> PathBuf {
    PathBuf::from(format!("{GDRIVE_PREFIX}{source_id}/{file_id}/{filename}"))
}

pub fn parse_cloud_path(path: &Path) -> Option<CloudPathRef> {
    let s = path.to_string_lossy();
    if let Some(rest) = s.strip_prefix(WEBDAV_PREFIX) {
        let (source_id, url_path) = rest.split_once('/')?;
        return Some(CloudPathRef::WebDav {
            source_id: source_id.to_string(),
            url_path: url_path.to_string(),
        });
    }
    if let Some(rest) = s.strip_prefix(GDRIVE_PREFIX) {
        let (source_id, rem) = rest.split_once('/')?;
        let (file_id, filename) = rem.split_once('/')?;
        return Some(CloudPathRef::GoogleDrive {
            source_id: source_id.to_string(),
            file_id: file_id.to_string(),
            filename: filename.to_string(),
        });
    }
    None
}

// ---------------------------------------------------------------------------
// Temp playback cache (wiped on startup and app exit)
// ---------------------------------------------------------------------------

pub fn cloud_temp_dir() -> PathBuf {
    std::env::temp_dir().join("rustmusic_cloud_cache")
}

pub fn temp_file_for(virtual_path: &Path) -> PathBuf {
    let mut h = DefaultHasher::new();
    virtual_path.to_string_lossy().hash(&mut h);
    let ext = virtual_path
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase())
        .filter(|s| !s.is_empty() && s.len() <= 8)
        .unwrap_or_else(|| "bin".to_string());
    cloud_temp_dir().join(format!("{:016x}.{ext}", h.finish()))
}

pub fn cleanup_temp_cache() {
    let dir = cloud_temp_dir();
    if dir.exists() {
        let _ = std::fs::remove_dir_all(&dir);
    }
}

// ---------------------------------------------------------------------------
// Minimal RFC 4648 Base64 encoder & URL helpers (no extra crates needed)
// ---------------------------------------------------------------------------

pub fn base64_encode(input: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((input.len() + 2) / 3 * 4);
    for chunk in input.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = if chunk.len() > 1 { chunk[1] as u32 } else { 0 };
        let b2 = if chunk.len() > 2 { chunk[2] as u32 } else { 0 };
        let triple = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((triple >> 18) & 0x3f) as usize] as char);
        out.push(TABLE[((triple >> 12) & 0x3f) as usize] as char);
        if chunk.len() > 1 {
            out.push(TABLE[((triple >> 6) & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
        if chunk.len() > 2 {
            out.push(TABLE[(triple & 0x3f) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

pub fn url_encode_component(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn webdav_auth_header(source: &CloudSourceConfig) -> Option<String> {
    if source.username.is_empty() && source.password.is_empty() {
        None
    } else {
        let creds = format!("{}:{}", source.username, source.password);
        Some(format!("Basic {}", base64_encode(creds.as_bytes())))
    }
}

fn origin_of_url(url: &str) -> String {
    if let Some(scheme_end) = url.find("://") {
        let after_scheme = &url[scheme_end + 3..];
        let path_start = after_scheme.find('/').unwrap_or(after_scheme.len());
        url[..scheme_end + 3 + path_start].to_string()
    } else {
        url.to_string()
    }
}

fn resolve_href(base_url: &str, href: &str) -> String {
    let h = href.trim();
    if h.starts_with("http://") || h.starts_with("https://") {
        h.to_string()
    } else if h.starts_with('/') {
        format!("{}{h}", origin_of_url(base_url))
    } else {
        let base = base_url.trim_end_matches('/');
        format!("{base}/{h}")
    }
}

fn normalize_url_for_dedup(url: &str) -> String {
    url.trim_end_matches('/').to_string()
}

/// Shared HTTP agent with connection pooling / keep-alive across worker threads.
fn agent() -> ureq::Agent {
    static AGENT: OnceLock<ureq::Agent> = OnceLock::new();
    AGENT
        .get_or_init(|| {
            ureq::AgentBuilder::new()
                .timeout_connect(Duration::from_secs(10))
                .timeout_read(Duration::from_secs(20))
                .max_idle_connections(64)
                .max_idle_connections_per_host(32)
                .build()
        })
        .clone()
}

// ---------------------------------------------------------------------------
// WebDAV XML PROPFIND parser (namespace-agnostic)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DavItem {
    href: String,
    is_collection: bool,
    size: u64,
}

fn xml_unescape_basic(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&apos;", "'")
}

/// Extract inner text of the first tag matching local name `local` (ignoring XML prefix).
fn find_xml_tag_value(xml: &str, local: &str) -> Option<String> {
    let lower = xml.to_ascii_lowercase();
    let local_l = local.to_ascii_lowercase();
    let mut pos = 0;
    while let Some(lt) = lower[pos..].find('<') {
        let tag_start = pos + lt;
        let rest = &lower[tag_start + 1..];
        if rest.starts_with('/') || rest.starts_with('!') || rest.starts_with('?') {
            pos = tag_start + 1;
            continue;
        }
        let Some(gt_rel) = rest.find('>') else {
            break;
        };
        let header = &rest[..gt_rel];
        let is_self_closing = header.trim_end().ends_with('/');
        let name_token = header
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let tag_local = name_token.rsplit(':').next().unwrap_or(name_token);
        if tag_local == local_l {
            if is_self_closing {
                return Some(String::new());
            }
            let content_start = tag_start + 1 + gt_rel + 1;
            // Find matching closing tag
            let close_needle = format!("</");
            let mut cpos = content_start;
            while let Some(clt) = lower[cpos..].find(&close_needle) {
                let c_start = cpos + clt;
                let crest = &lower[c_start + 2..];
                let Some(cgt) = crest.find('>') else {
                    break;
                };
                let cname = crest[..cgt].trim();
                let clocal = cname.rsplit(':').next().unwrap_or(cname);
                if clocal == local_l {
                    return Some(xml[content_start..c_start].to_string());
                }
                cpos = c_start + 2 + cgt + 1;
            }
            return None;
        }
        pos = tag_start + 1;
    }
    None
}

fn split_xml_responses(xml: &str) -> Vec<&str> {
    let lower = xml.to_ascii_lowercase();
    let mut items = Vec::new();
    let mut pos = 0;
    while let Some(lt) = lower[pos..].find('<') {
        let tag_start = pos + lt;
        let rest = &lower[tag_start + 1..];
        let Some(gt_rel) = rest.find('>') else {
            break;
        };
        let header = &rest[..gt_rel];
        let name_token = header
            .split(|c: char| c.is_whitespace() || c == '/')
            .next()
            .unwrap_or("");
        let local = name_token.rsplit(':').next().unwrap_or(name_token);
        if local == "response" && !rest.starts_with('/') {
            let content_start = tag_start + 1 + gt_rel + 1;
            // Find closing </...:response>
            let mut cpos = content_start;
            let mut found_end = None;
            while let Some(clt) = lower[cpos..].find("</") {
                let c_start = cpos + clt;
                let crest = &lower[c_start + 2..];
                let Some(cgt) = crest.find('>') else {
                    break;
                };
                let cname = crest[..cgt].trim();
                let clocal = cname.rsplit(':').next().unwrap_or(cname);
                if clocal == "response" {
                    found_end = Some((c_start, c_start + 2 + cgt + 1));
                    break;
                }
                cpos = c_start + 2 + cgt + 1;
            }
            if let Some((end, next_pos)) = found_end {
                items.push(&xml[content_start..end]);
                pos = next_pos;
                continue;
            }
        }
        pos = tag_start + 1;
    }
    items
}

fn parse_propfind_xml(xml: &str) -> Vec<DavItem> {
    let mut out = Vec::new();
    for block in split_xml_responses(xml) {
        let Some(href_raw) = find_xml_tag_value(block, "href") else {
            continue;
        };
        let href = xml_unescape_basic(href_raw.trim());
        let is_collection = find_xml_tag_value(block, "resourcetype")
            .map(|rt| find_xml_tag_value(&rt, "collection").is_some())
            .unwrap_or(false)
            || href.ends_with('/');
        let size = find_xml_tag_value(block, "getcontentlength")
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0);
        out.push(DavItem {
            href,
            is_collection,
            size,
        });
    }
    out
}

pub fn list_webdav_audio(source: &CloudSourceConfig) -> Result<Vec<CloudEntry>, String> {
    let root_url = source.url.trim().trim_end_matches('/').to_string();
    if !root_url.starts_with("http://") && !root_url.starts_with("https://") {
        return Err("WebDAV URL은 http:// 또는 https://로 시작해야 합니다.".to_string());
    }
    let auth = webdav_auth_header(source);
    let client = agent();

    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();
    let mut files = Vec::new();
    queue.push_back(format!("{root_url}/"));
    visited.insert(normalize_url_for_dedup(&root_url));

    let body = r#"<?xml version="1.0" encoding="utf-8" ?>
<D:propfind xmlns:D="DAV:">
  <D:prop>
    <D:resourcetype/>
    <D:getcontentlength/>
  </D:prop>
</D:propfind>"#;

    while let Some(dir_url) = queue.pop_front() {
        let mut req = client
            .request("PROPFIND", &dir_url)
            .set("Depth", "1")
            .set("Content-Type", "application/xml; charset=utf-8");
        if let Some(ref a) = auth {
            req = req.set("Authorization", a);
        }
        let resp = req
            .send_string(body)
            .map_err(|e| format!("WebDAV 연결 실패 ({dir_url}): {e}"))?;
        let xml = resp
            .into_string()
            .map_err(|e| format!("WebDAV 응답 읽기 실패: {e}"))?;

        let cur_norm = normalize_url_for_dedup(&dir_url);
        for item in parse_propfind_xml(&xml) {
            let full_url = resolve_href(&dir_url, &item.href);
            let norm = normalize_url_for_dedup(&full_url);
            if norm == cur_norm {
                continue;
            }
            if item.is_collection {
                if visited.insert(norm) {
                    let next_dir = if full_url.ends_with('/') {
                        full_url
                    } else {
                        format!("{full_url}/")
                    };
                    queue.push_back(next_dir);
                }
            } else {
                let raw_name = full_url.rsplit('/').next().unwrap_or("");
                let filename = percent_decode(raw_name);
                if is_supported_audio_file(Path::new(&filename)) {
                    files.push(CloudEntry {
                        virtual_path: make_webdav_path(&source.id, &full_url),
                        filename,
                        file_size: item.size,
                        modified_secs: 0,
                        remote_locator: full_url,
                    });
                }
            }
        }
    }

    Ok(files)
}

// ---------------------------------------------------------------------------
// Google Drive OAuth 2.0 + REST API v3
// ---------------------------------------------------------------------------

fn open_url_in_browser(url: &str) {
    crate::platform::open_url(url);
}

/// Runs a loopback OAuth 2.0 authorization code flow for Google Drive (read-only scope).
pub fn gdrive_oauth_authorize(
    client_id: &str,
    client_secret: &str,
) -> Result<GDriveTokens, String> {
    let cid = client_id.trim();
    if cid.is_empty() {
        return Err("Google Client ID를 입력하세요.".to_string());
    }
    let listener = TcpListener::bind("127.0.0.1:0")
        .map_err(|e| format!("로컬 콜백 서버 생성 실패: {e}"))?;
    let port = listener
        .local_addr()
        .map_err(|e| format!("포트 확인 실패: {e}"))?
        .port();
    let redirect_uri = format!("http://127.0.0.1:{port}/callback");
    let scope = "https://www.googleapis.com/auth/drive.readonly";
    let auth_url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent",
        url_encode_component(cid),
        url_encode_component(&redirect_uri),
        url_encode_component(scope),
    );

    open_url_in_browser(&auth_url);

    // Wait up to 180 seconds for the browser redirect.
    listener
        .set_nonblocking(false)
        .map_err(|e| format!("리스너 설정 실패: {e}"))?;
    let (mut stream, _) = listener
        .accept()
        .map_err(|e| format!("OAuth 콜백 수신 실패: {e}"))?;
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf = [0u8; 4096];
    let n = stream
        .read(&mut buf)
        .map_err(|e| format!("OAuth 콜백 읽기 실패: {e}"))?;
    let req_str = String::from_utf8_lossy(&buf[..n]);
    let first_line = req_str.lines().next().unwrap_or("");
    let path_and_query = first_line.split_whitespace().nth(1).unwrap_or("");
    let query = path_and_query.split_once('?').map(|x| x.1).unwrap_or("");
    let mut code = None;
    let mut err = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            if k == "code" {
                code = Some(percent_decode(v));
            } else if k == "error" {
                err = Some(percent_decode(v));
            }
        }
    }

    let ok_html = "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<html><body style='font-family:sans-serif;text-align:center;padding:40px'><h2>Rust Music 인증 완료</h2><p>이 창을 닫고 앱으로 돌아가세요.</p></body></html>";
    let fail_html = "HTTP/1.1 400 Bad Request\r\nContent-Type: text/html; charset=utf-8\r\nConnection: close\r\n\r\n<html><body style='font-family:sans-serif;text-align:center;padding:40px'><h2>인증이 취소되었거나 실패했습니다.</h2></body></html>";

    let Some(auth_code) = code else {
        let _ = stream.write_all(fail_html.as_bytes());
        return Err(format!(
            "Google OAuth 실패: {}",
            err.unwrap_or_else(|| "authorization code 없음".to_string())
        ));
    };
    let _ = stream.write_all(ok_html.as_bytes());

    let mut form: Vec<(&str, &str)> = vec![
        ("code", &auth_code),
        ("client_id", cid),
        ("redirect_uri", &redirect_uri),
        ("grant_type", "authorization_code"),
    ];
    let csec = client_secret.trim();
    if !csec.is_empty() {
        form.push(("client_secret", csec));
    }

    let resp = agent()
        .post("https://oauth2.googleapis.com/token")
        .send_form(&form)
        .map_err(|e| format!("토큰 교환 실패: {e}"))?;
    let val: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("토큰 응답 파싱 실패: {e}"))?;
    let access_token = val
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "응답에 access_token이 없습니다.".to_string())?
        .to_string();
    let refresh_token = val
        .get("refresh_token")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string());
    let expires_in = val
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);

    Ok(GDriveTokens {
        access_token,
        refresh_token,
        expires_at: now_unix_secs() + expires_in.saturating_sub(60),
    })
}

pub fn ensure_gdrive_access_token(source: &mut CloudSourceConfig) -> Result<String, String> {
    let now = now_unix_secs();
    if !source.access_token.is_empty() && source.token_expires_at > now + 30 {
        return Ok(source.access_token.clone());
    }
    if source.refresh_token.trim().is_empty() {
        return Err("Google Drive 재인증이 필요합니다.".to_string());
    }
    let mut form: Vec<(&str, &str)> = vec![
        ("refresh_token", source.refresh_token.trim()),
        ("client_id", source.client_id.trim()),
        ("grant_type", "refresh_token"),
    ];
    let csec = source.client_secret.trim();
    if !csec.is_empty() {
        form.push(("client_secret", csec));
    }
    let resp = agent()
        .post("https://oauth2.googleapis.com/token")
        .send_form(&form)
        .map_err(|e| format!("Google 토큰 갱신 실패: {e}"))?;
    let val: serde_json::Value = resp
        .into_json()
        .map_err(|e| format!("토큰 갱신 응답 파싱 실패: {e}"))?;
    let access_token = val
        .get("access_token")
        .and_then(|v| v.as_str())
        .ok_or_else(|| "갱신 응답에 access_token이 없습니다.".to_string())?
        .to_string();
    let expires_in = val
        .get("expires_in")
        .and_then(|v| v.as_u64())
        .unwrap_or(3600);
    source.access_token = access_token.clone();
    source.token_expires_at = now + expires_in.saturating_sub(60);
    Ok(access_token)
}

pub fn list_gdrive_audio(source: &mut CloudSourceConfig) -> Result<Vec<CloudEntry>, String> {
    let token = ensure_gdrive_access_token(source)?;
    let client = agent();

    let root_folder = if source.folder_id.trim().is_empty() {
        "root".to_string()
    } else {
        source.folder_id.trim().to_string()
    };

    let mut queue = VecDeque::new();
    let mut visited = HashSet::new();
    let mut files = Vec::new();
    queue.push_back(root_folder.clone());
    visited.insert(root_folder);

    while let Some(folder_id) = queue.pop_front() {
        let mut page_token: Option<String> = None;
        loop {
            let q = format!("'{}' in parents and trashed = false", folder_id.replace('\'', "\\'"));
            let mut req = client
                .get("https://www.googleapis.com/drive/v3/files")
                .set("Authorization", &format!("Bearer {token}"))
                .query("q", &q)
                .query("pageSize", "1000")
                .query(
                    "fields",
                    "nextPageToken,files(id,name,mimeType,size)",
                )
                .query("supportsAllDrives", "true")
                .query("includeItemsFromAllDrives", "true");
            if let Some(ref pt) = page_token {
                req = req.query("pageToken", pt);
            }
            let resp = req
                .call()
                .map_err(|e| format!("Google Drive 목록 조회 실패: {e}"))?;
            let val: serde_json::Value = resp
                .into_json()
                .map_err(|e| format!("Google Drive 응답 파싱 실패: {e}"))?;

            if let Some(arr) = val.get("files").and_then(|v| v.as_array()) {
                for f in arr {
                    let Some(id) = f.get("id").and_then(|v| v.as_str()) else {
                        continue;
                    };
                    let name = f.get("name").and_then(|v| v.as_str()).unwrap_or("");
                    let mime = f.get("mimeType").and_then(|v| v.as_str()).unwrap_or("");
                    if mime == "application/vnd.google-apps.folder" {
                        if visited.insert(id.to_string()) {
                            queue.push_back(id.to_string());
                        }
                        continue;
                    }
                    if is_supported_audio_file(Path::new(name)) || mime.starts_with("audio/") {
                        let size = f
                            .get("size")
                            .and_then(|v| v.as_str())
                            .and_then(|s| s.parse::<u64>().ok())
                            .unwrap_or(0);
                        files.push(CloudEntry {
                            virtual_path: make_gdrive_path(&source.id, id, name),
                            filename: name.to_string(),
                            file_size: size,
                            modified_secs: 0,
                            remote_locator: id.to_string(),
                        });
                    }
                }
            }

            page_token = val
                .get("nextPageToken")
                .and_then(|v| v.as_str())
                .map(|s| s.to_string());
            if page_token.is_none() {
                break;
            }
        }
    }

    Ok(files)
}

// ---------------------------------------------------------------------------
// HTTP Range download & partial metadata parsing
// ---------------------------------------------------------------------------

fn fetch_range_bytes(
    client: &ureq::Agent,
    url: &str,
    auth_header: Option<&str>,
    start: u64,
    end_inclusive: u64,
) -> Option<Vec<u8>> {
    const BACKOFF_MS: [u64; 2] = [150, 400];
    let max_len = (end_inclusive.saturating_sub(start) + 1) as usize;
    for attempt in 0..=BACKOFF_MS.len() {
        let mut req = client
            .get(url)
            .set("Range", &format!("bytes={start}-{end_inclusive}"));
        if let Some(a) = auth_header {
            req = req.set("Authorization", a);
        }
        match req.call() {
            Ok(resp) => {
                let status = resp.status();
                if status != 206 && status != 200 {
                    return None;
                }
                let mut out = Vec::with_capacity(max_len.min(512 * 1024));
                let _ = resp.into_reader().take(max_len as u64).read_to_end(&mut out);
                return if out.is_empty() { None } else { Some(out) };
            }
            Err(ureq::Error::Status(code, _)) if code == 429 || code >= 500 => {
                if attempt < BACKOFF_MS.len() {
                    std::thread::sleep(Duration::from_millis(BACKOFF_MS[attempt]));
                    continue;
                }
                return None;
            }
            Err(_) => return None,
        }
    }
    None
}

/// Build a lightweight Track stub for a cloud entry without any HTTP Range request.
pub fn build_cloud_entry_stub(source: &CloudSourceConfig, entry: &CloudEntry) -> Track {
    let (artist, title) = filename_to_artist_title(&entry.filename);
    let format = format_from_filename(&entry.filename);
    let mut track = Track {
        path: entry.virtual_path.clone(),
        format,
        file_size_bytes: entry.file_size,
        modified_secs: entry.modified_secs,
        added_secs: now_unix_secs(),
        title,
        artist,
        album: source.name.clone(),
        album_artist: String::new(),
        genre: String::new(),
        year: None,
        track_number: None,
        disc_number: None,
        composer: String::new(),
        comment: String::new(),
        embedded_lyrics: None,
        has_sidecar_subtitle: false,
        replaygain_gain_db: None,
        duration_secs: 0.0,
        bitrate_kbps: None,
        sample_rate_hz: None,
        bit_depth: None,
        channels: None,
        all_tags: Vec::new(),
        searchable_lyrics: String::new(),
        search_blob: String::new(),
    };
    track.rebuild_search_blob();
    track
}

pub fn filename_to_artist_title(filename: &str) -> (String, String) {
    let stem = Path::new(filename)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(filename)
        .trim();
    if let Some((artist, title)) = stem.split_once(" - ") {
        let a = artist.trim();
        let t = title.trim();
        if !a.is_empty() && !t.is_empty() {
            return (a.to_string(), t.to_string());
        }
    }
    (String::new(), stem.to_string())
}

fn format_from_filename(filename: &str) -> String {
    Path::new(filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_uppercase())
        .unwrap_or_else(|| "AUDIO".to_string())
}

/// Repair legacy UTF-8 or Korean CP949/EUC-KR bytes that were mis-decoded as Latin-1
/// (common in ID3v1 / old ID3v2 frames). Leaves valid Unicode (`ROSÉ`, `CRÈME`, Hangul, etc.) untouched.
pub fn fix_korean_mojibake(s: &str) -> String {
    let trimmed = s.trim();
    if trimmed.is_empty() {
        return String::new();
    }
    let has_high_latin = trimmed.chars().any(|c| ('\u{0080}'..='\u{00FF}').contains(&c));
    let all_latin1 = trimmed.chars().all(|c| (c as u32) <= 0xFF);
    if has_high_latin && all_latin1 {
        let raw: Vec<u8> = trimmed.chars().map(|c| c as u8).collect();
        // 1. Try UTF-8 first (fixes `ë\x94± 10cmë§\x8c` -> `딱 10cm만`, `ê¶\x8cì§\x84ì\x95\x84` -> `권진아`).
        if let Ok(utf8) = std::str::from_utf8(&raw) {
            return utf8.trim().to_string();
        }
        // 2. Fallback to legacy Korean CP949/EUC-KR.
        let (decoded, _, had_errors) = encoding_rs::EUC_KR.decode(&raw);
        if !had_errors && decoded.chars().any(|c| ('\u{AC00}'..='\u{D7A3}').contains(&c)) {
            return decoded.trim().to_string();
        }
    }
    trimmed.to_string()
}

fn has_garbled_control_chars(s: &str) -> bool {
    s.chars()
        .any(|c| (c < ' ' && !matches!(c, '\t' | '\n' | '\r')) || ('\u{007F}'..='\u{009F}').contains(&c))
}

/// Compute total ID3v2 tag length (header + payload) if `bytes` starts with `ID3`.
fn id3v2_total_len(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 10 || &bytes[0..3] != b"ID3" {
        return None;
    }
    let synchsafe = ((bytes[6] as u64 & 0x7f) << 21)
        | ((bytes[7] as u64 & 0x7f) << 14)
        | ((bytes[8] as u64 & 0x7f) << 7)
        | (bytes[9] as u64 & 0x7f);
    let footer = if (bytes[5] & 0x10) != 0 { 10 } else { 0 };
    Some(10 + synchsafe + footer)
}

/// Compute the end offset of FLAC metadata blocks from the initial header bytes.
/// When `include_pictures` is false, stops as soon as STREAMINFO + VORBIS_COMMENT are covered.
fn flac_metadata_end(bytes: &[u8], include_pictures: bool) -> Option<u64> {
    if bytes.len() < 8 || &bytes[0..4] != b"fLaC" {
        return None;
    }
    let mut pos: usize = 4;
    let mut needed_end: u64 = 4;
    loop {
        if pos + 4 > bytes.len() {
            return Some(needed_end);
        }
        let hdr = bytes[pos];
        let is_last = (hdr & 0x80) != 0;
        let block_type = hdr & 0x7f;
        let block_len = ((bytes[pos + 1] as usize) << 16)
            | ((bytes[pos + 2] as usize) << 8)
            | (bytes[pos + 3] as usize);
        let block_end = (pos + 4 + block_len) as u64;
        if include_pictures || block_type != 6 {
            needed_end = needed_end.max(block_end);
        }
        if is_last {
            return Some(if include_pictures { block_end } else { needed_end });
        }
        pos = block_end as usize;
        if pos > bytes.len() {
            // Current block extends past buffer; request up to end of it if wanted.
            return Some(if include_pictures || block_type != 6 {
                block_end
            } else {
                needed_end
            });
        }
    }
}

/// Parse FLAC STREAMINFO (exact duration/rate/bits/channels) and VORBIS_COMMENT tags
/// directly from a partial header buffer — works even when a huge PICTURE block is truncated!
fn parse_flac_blocks_into_track(bytes: &[u8], track: &mut Track) -> bool {
    if bytes.len() < 8 || &bytes[0..4] != b"fLaC" {
        return false;
    }
    let mut pos: usize = 4;
    let mut found_any = false;
    while pos + 4 <= bytes.len() {
        let hdr = bytes[pos];
        let is_last = (hdr & 0x80) != 0;
        let block_type = hdr & 0x7f;
        let block_len = ((bytes[pos + 1] as usize) << 16)
            | ((bytes[pos + 2] as usize) << 8)
            | (bytes[pos + 3] as usize);
        let data_start = pos + 4;
        let data_end = data_start.saturating_add(block_len);
        if data_end > bytes.len() {
            break;
        }
        let data = &bytes[data_start..data_end];
        if block_type == 0 && data.len() >= 18 {
            // STREAMINFO
            let sample_rate = ((data[10] as u32) << 12)
                | ((data[11] as u32) << 4)
                | ((data[12] as u32) >> 4);
            let channels = ((data[12] >> 1) & 0x07) + 1;
            let bps = (((data[12] & 0x01) << 4) | (data[13] >> 4)) + 1;
            let total_samples = ((data[13] as u64 & 0x0f) << 32)
                | ((data[14] as u64) << 24)
                | ((data[15] as u64) << 16)
                | ((data[16] as u64) << 8)
                | (data[17] as u64);
            if sample_rate > 0 {
                track.sample_rate_hz = Some(sample_rate);
                track.channels = Some(channels);
                track.bit_depth = Some(bps);
                if total_samples > 0 {
                    track.duration_secs = total_samples as f64 / sample_rate as f64;
                    if track.file_size_bytes > 0 {
                        track.bitrate_kbps =
                            Some(((track.file_size_bytes as f64 * 8.0) / track.duration_secs / 1000.0).round() as u32);
                    }
                }
                found_any = true;
            }
        } else if block_type == 4 && data.len() >= 8 {
            // VORBIS_COMMENT (little-endian lengths, UTF-8 KEY=VALUE)
            let vendor_len = u32::from_le_bytes([data[0], data[1], data[2], data[3]]) as usize;
            let mut cp = 4usize.saturating_add(vendor_len);
            if cp + 4 <= data.len() {
                let count =
                    u32::from_le_bytes([data[cp], data[cp + 1], data[cp + 2], data[cp + 3]]) as usize;
                cp += 4;
                for _ in 0..count {
                    if cp + 4 > data.len() {
                        break;
                    }
                    let clen =
                        u32::from_le_bytes([data[cp], data[cp + 1], data[cp + 2], data[cp + 3]]) as usize;
                    cp += 4;
                    if cp + clen > data.len() {
                        break;
                    }
                    let entry_str = String::from_utf8_lossy(&data[cp..cp + clen]);
                    cp += clen;
                    if let Some((k, v)) = entry_str.split_once('=') {
                        let key_u = k.trim().to_ascii_uppercase();
                        let val = fix_korean_mojibake(v);
                        if val.is_empty() {
                            continue;
                        }
                        found_any = true;
                        match key_u.as_str() {
                            "TITLE" => track.title = val.clone(),
                            "ARTIST" => track.artist = val.clone(),
                            "ALBUM" => track.album = val.clone(),
                            "ALBUMARTIST" | "ALBUM ARTIST" => track.album_artist = val.clone(),
                            "GENRE" => track.genre = val.clone(),
                            "DATE" | "YEAR" => {
                                if track.year.is_none() {
                                    track.year = val
                                        .get(..4)
                                        .and_then(|y| y.parse::<u32>().ok())
                                        .or_else(|| val.parse::<u32>().ok());
                                }
                            }
                            "TRACKNUMBER" | "TRACK" => {
                                if track.track_number.is_none() {
                                    track.track_number = val
                                        .split('/')
                                        .next()
                                        .and_then(|n| n.trim().parse::<u32>().ok());
                                }
                            }
                            "DISCNUMBER" | "DISC" => {
                                if track.disc_number.is_none() {
                                    track.disc_number = val
                                        .split('/')
                                        .next()
                                        .and_then(|n| n.trim().parse::<u32>().ok());
                                }
                            }
                            "COMPOSER" => track.composer = val.clone(),
                            "COMMENT" | "DESCRIPTION" => track.comment = val.clone(),
                            "LYRICS" | "UNSYNCEDLYRICS" => {
                                if track.embedded_lyrics.is_none() {
                                    track.searchable_lyrics = val.to_lowercase();
                                    track.embedded_lyrics = Some(val.clone());
                                }
                            }
                            _ => {}
                        }
                        track.all_tags.push((key_u, val));
                    }
                }
            }
        }
        if is_last {
            break;
        }
        pos = data_end;
    }
    found_any
}

/// Parse a single FLAC PICTURE metadata block body (type 6).
/// Returns `(picture_type, image_bytes)` and skips external URL references (`-->`).
fn parse_flac_picture_block(d: &[u8]) -> Option<(u32, Vec<u8>)> {
    if d.len() < 32 {
        return None;
    }
    let pic_type = u32::from_be_bytes([d[0], d[1], d[2], d[3]]);
    let mime_len = u32::from_be_bytes([d[4], d[5], d[6], d[7]]) as usize;
    let p1 = 8usize.checked_add(mime_len)?;
    if p1 + 4 > d.len() {
        return None;
    }
    let mime = std::str::from_utf8(&d[8..p1]).unwrap_or("");
    if mime == "-->" {
        return None;
    }
    let desc_len = u32::from_be_bytes([d[p1], d[p1 + 1], d[p1 + 2], d[p1 + 3]]) as usize;
    let p2 = p1.checked_add(4)?.checked_add(desc_len)?.checked_add(16)?;
    if p2 + 4 > d.len() {
        return None;
    }
    let img_len = u32::from_be_bytes([d[p2], d[p2 + 1], d[p2 + 2], d[p2 + 3]]) as usize;
    let p3 = p2 + 4;
    if img_len > 0 && p3.checked_add(img_len).is_some_and(|end| end <= d.len()) {
        Some((pic_type, d[p3..p3 + img_len].to_vec()))
    } else {
        None
    }
}

/// Extract embedded FLAC PICTURE image bytes from a header buffer, preferring
/// `CoverFront` (picture type 3) when multiple picture blocks exist.
fn extract_flac_picture_bytes(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 8 || &bytes[0..4] != b"fLaC" {
        return None;
    }
    let mut pos: usize = 4;
    let mut fallback: Option<Vec<u8>> = None;
    while pos + 4 <= bytes.len() {
        let hdr = bytes[pos];
        let is_last = (hdr & 0x80) != 0;
        let block_type = hdr & 0x7f;
        let block_len = ((bytes[pos + 1] as usize) << 16)
            | ((bytes[pos + 2] as usize) << 8)
            | (bytes[pos + 3] as usize);
        let data_start = pos + 4;
        let data_end = data_start.saturating_add(block_len);
        if data_end > bytes.len() {
            break;
        }
        if block_type == 6 {
            if let Some((pic_type, img)) = parse_flac_picture_block(&bytes[data_start..data_end]) {
                if pic_type == 3 {
                    return Some(img);
                }
                if fallback.is_none() {
                    fallback = Some(img);
                }
            }
        }
        if is_last {
            break;
        }
        pos = data_end;
    }
    fallback
}

/// Stream only the metadata blocks of a local FLAC file to extract embedded
/// PICTURE payloads without reading audio frames. `CoverFront` (type 3) is
/// ordered first, and external URL (`-->`) pictures are skipped.
pub fn extract_flac_pictures_from_file(path: &Path) -> Vec<Vec<u8>> {
    use std::io::{Seek, SeekFrom};

    const MAX_PICTURE_BLOCK_BYTES: usize = 32 * 1024 * 1024;
    let Ok(mut file) = std::fs::File::open(path) else {
        return Vec::new();
    };
    let mut magic = [0u8; 4];
    if file.read_exact(&mut magic).is_err() || &magic != b"fLaC" {
        return Vec::new();
    }
    let mut front: Vec<Vec<u8>> = Vec::new();
    let mut others: Vec<Vec<u8>> = Vec::new();
    loop {
        let mut hdr = [0u8; 4];
        if file.read_exact(&mut hdr).is_err() {
            break;
        }
        let is_last = (hdr[0] & 0x80) != 0;
        let block_type = hdr[0] & 0x7f;
        let block_len = ((hdr[1] as usize) << 16) | ((hdr[2] as usize) << 8) | (hdr[3] as usize);
        if block_type == 6 && block_len > 0 && block_len <= MAX_PICTURE_BLOCK_BYTES {
            let mut buf = vec![0u8; block_len];
            if file.read_exact(&mut buf).is_err() {
                break;
            }
            if let Some((pic_type, img)) = parse_flac_picture_block(&buf) {
                if pic_type == 3 {
                    front.push(img);
                } else {
                    others.push(img);
                }
            }
        } else if file.seek(SeekFrom::Current(block_len as i64)).is_err() {
            break;
        }
        if is_last {
            break;
        }
    }
    front.extend(others);
    front
}

/// Compute the end offset of the MP4/M4A `moov` atom when it appears before `mdat`
/// (faststart / typical Apple Music & iTunes M4A layout).
fn mp4_moov_end(bytes: &[u8]) -> Option<u64> {
    if bytes.len() < 12 || &bytes[4..8] != b"ftyp" {
        return None;
    }
    let mut pos: usize = 0;
    while pos + 8 <= bytes.len() {
        let len32 =
            u32::from_be_bytes([bytes[pos], bytes[pos + 1], bytes[pos + 2], bytes[pos + 3]]) as u64;
        let box_type = &bytes[pos + 4..pos + 8];
        let box_len = if len32 == 1 {
            if pos + 16 > bytes.len() {
                return None;
            }
            u64::from_be_bytes([
                bytes[pos + 8],
                bytes[pos + 9],
                bytes[pos + 10],
                bytes[pos + 11],
                bytes[pos + 12],
                bytes[pos + 13],
                bytes[pos + 14],
                bytes[pos + 15],
            ])
        } else {
            len32
        };
        if box_len < 8 {
            return None;
        }
        let end = (pos as u64).saturating_add(box_len);
        if box_type == b"moov" {
            return Some(end);
        }
        if box_type == b"mdat" {
            // `moov` is past `mdat` (at end of file); handled by tail fallback.
            return None;
        }
        pos = end as usize;
    }
    None
}

/// Smart header-aware HTTP Range fetch:
/// grabs 128KB first, then if ID3v2 / FLAC / MP4 `moov` extends beyond 128KB
/// (up to `MAX_HEADER_RANGE_BYTES`), fetches only the exact remaining bytes.
fn fetch_header_bytes(
    client: &ureq::Agent,
    url: &str,
    auth: Option<&str>,
    file_size: u64,
    include_pictures: bool,
) -> Option<Vec<u8>> {
    let head_end = if file_size > 0 {
        file_size.saturating_sub(1).min(HEADER_RANGE_BYTES - 1)
    } else {
        HEADER_RANGE_BYTES - 1
    };
    let mut buf = fetch_range_bytes(client, url, auth, 0, head_end)?;

    let desired_len = id3v2_total_len(&buf)
        .or_else(|| flac_metadata_end(&buf, include_pictures))
        .or_else(|| mp4_moov_end(&buf));

    if let Some(target_len) = desired_len {
        // Include a small slice of audio frames past the tag so lofty's MPEG/FLAC
        // parsers can validate sync headers instead of failing at exact EOF.
        let with_audio = target_len.saturating_add(AUDIO_FRAME_PROBE_BYTES);
        let capped = with_audio
            .min(MAX_HEADER_RANGE_BYTES)
            .min(if file_size > 0 { file_size } else { with_audio });
        if capped > buf.len() as u64 {
            if let Some(rest) = fetch_range_bytes(client, url, auth, buf.len() as u64, capped - 1) {
                buf.extend_from_slice(&rest);
            }
        }
    }
    Some(buf)
}

/// Fetch embedded cover art bytes directly from a cloud track via HTTP Range
/// without downloading the full audio file.
pub fn fetch_cloud_cover_art_bytes(virtual_path: &Path) -> Option<Vec<u8>> {
    let parsed = parse_cloud_path(virtual_path)?;
    let (source_id, url, ext) = match parsed {
        CloudPathRef::WebDav { source_id, url_path } => {
            let ext = Path::new(&url_path)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            (source_id, url_path, ext)
        }
        CloudPathRef::GoogleDrive {
            source_id,
            file_id,
            filename,
        } => {
            let ext = Path::new(&filename)
                .extension()
                .and_then(|e| e.to_str())
                .map(|s| s.to_ascii_lowercase());
            (
                source_id,
                format!("https://www.googleapis.com/drive/v3/files/{file_id}?alt=media"),
                ext,
            )
        }
    };
    let mut source = get_active_source(&source_id)?;
    let auth = match source.kind {
        CloudSourceKind::WebDav => webdav_auth_header(&source),
        CloudSourceKind::GoogleDrive => {
            let token = ensure_gdrive_access_token(&mut source).ok()?;
            Some(format!("Bearer {token}"))
        }
    };
    let client = agent();
    let bytes = fetch_header_bytes(&client, &url, auth.as_deref(), 0, true)?;
    // Fast direct FLAC PICTURE extractor works even if trailing blocks/audio were capped.
    if bytes.len() >= 4 && &bytes[0..4] == b"fLaC" {
        if let Some(pic) = extract_flac_picture_bytes(&bytes) {
            return Some(pic);
        }
    }
    let mut probe = Probe::new(Cursor::new(bytes.as_slice()));
    if let Some(e) = ext.as_deref() {
        if let Some(ft) = lofty::file::FileType::from_ext(e) {
            probe = probe.set_file_type(ft);
        } else {
            probe = probe.guess_file_type().ok()?;
        }
    } else {
        probe = probe.guess_file_type().ok()?;
    }
    let tagged = probe
        .options(
            ParseOptions::new()
                .read_cover_art(true)
                .parsing_mode(lofty::config::ParsingMode::Relaxed),
        )
        .read()
        .ok()?;
    tagged
        .primary_tag()
        .and_then(|t| t.pictures().first())
        .or_else(|| tagged.tags().iter().find_map(|t| t.pictures().first()))
        .map(|pic| pic.data().to_vec())
}

fn try_parse_partial_tags(bytes: &[u8], file_ext: Option<&str>) -> Option<lofty::file::TaggedFile> {
    let cursor = Cursor::new(bytes);
    let mut probe = Probe::new(cursor);
    if let Some(ext) = file_ext {
        if let Some(ft) = lofty::file::FileType::from_ext(ext) {
            probe = probe.set_file_type(ft);
        } else {
            probe = probe.guess_file_type().ok()?;
        }
    } else {
        probe = probe.guess_file_type().ok()?;
    }
    probe
        .options(
            ParseOptions::new()
                .read_cover_art(false)
                .parsing_mode(lofty::config::ParsingMode::Relaxed),
        )
        .read()
        .ok()
}

pub fn parse_cloud_track_metadata(
    source: &CloudSourceConfig,
    entry: &CloudEntry,
) -> Track {
    let (url, auth) = match source.kind {
        CloudSourceKind::WebDav => (entry.remote_locator.clone(), webdav_auth_header(source)),
        CloudSourceKind::GoogleDrive => (
            format!(
                "https://www.googleapis.com/drive/v3/files/{}?alt=media",
                entry.remote_locator
            ),
            if source.access_token.is_empty() {
                None
            } else {
                Some(format!("Bearer {}", source.access_token))
            },
        ),
    };

    let (fallback_artist, fallback_title) = filename_to_artist_title(&entry.filename);
    let format = format_from_filename(&entry.filename);
    let ext = Path::new(&entry.filename)
        .extension()
        .and_then(|e| e.to_str())
        .map(|s| s.to_ascii_lowercase());

    let mut track = Track {
        path: entry.virtual_path.clone(),
        format,
        file_size_bytes: entry.file_size,
        modified_secs: entry.modified_secs,
        added_secs: now_unix_secs(),
        title: fallback_title,
        artist: fallback_artist,
        album: source.name.clone(),
        album_artist: String::new(),
        genre: String::new(),
        year: None,
        track_number: None,
        disc_number: None,
        composer: String::new(),
        comment: String::new(),
        embedded_lyrics: None,
        has_sidecar_subtitle: false,
        replaygain_gain_db: None,
        duration_secs: 0.0,
        bitrate_kbps: None,
        sample_rate_hz: None,
        bit_depth: None,
        channels: None,
        all_tags: Vec::new(),
        searchable_lyrics: String::new(),
        search_blob: String::new(),
    };

    let client = agent();
    let head_bytes = fetch_header_bytes(&client, &url, auth.as_deref(), entry.file_size, false);
    // Direct FLAC parser reads STREAMINFO + VORBIS_COMMENT without downloading huge PICTURE blocks.
    if let Some(ref bytes) = head_bytes {
        if bytes.len() >= 4 && &bytes[0..4] == b"fLaC" && parse_flac_blocks_into_track(bytes, &mut track) {
            track.rebuild_search_blob();
            return track;
        }
    }
    let mut parsed = head_bytes
        .as_deref()
        .and_then(|bytes| try_parse_partial_tags(bytes, ext.as_deref()));

    // Some files keep ID3v1/APEv2 tags at the tail; try reading tail if head had no tag.
    if parsed.as_ref().and_then(|p| p.primary_tag()).is_none()
        && entry.file_size > HEADER_RANGE_BYTES + TAIL_RANGE_BYTES
    {
        let start = entry.file_size - TAIL_RANGE_BYTES;
        if let Some(tail) = fetch_range_bytes(
            &client,
            &url,
            auth.as_deref(),
            start,
            entry.file_size - 1,
        ) {
            if let Some(p) = try_parse_partial_tags(&tail, ext.as_deref()) {
                parsed = Some(p);
            }
        }
    }

    if let Some(tagged) = parsed {
        let props = tagged.properties();
        track.duration_secs = props.duration().as_secs_f64();
        track.bitrate_kbps = props.audio_bitrate();
        track.sample_rate_hz = props.sample_rate();
        track.bit_depth = props.bit_depth();
        track.channels = props.channels();

        if let Some(tag) = tagged.primary_tag().or_else(|| tagged.first_tag()) {
            let clean_tag = |raw: &str| -> Option<String> {
                let s = fix_korean_mojibake(raw);
                if s.is_empty()
                    || s.contains("??")
                    || s.contains('\u{FFFD}')
                    || has_garbled_control_chars(&s)
                {
                    None
                } else {
                    Some(s)
                }
            };
            if let Some(s) = tag.title().as_deref().and_then(clean_tag) {
                track.title = s;
            }
            if let Some(s) = tag.artist().as_deref().and_then(clean_tag) {
                track.artist = s;
            }
            if let Some(s) = tag.album().as_deref().and_then(clean_tag) {
                track.album = s;
            }
            if let Some(s) = tag.get_string(&ItemKey::AlbumArtist).and_then(clean_tag) {
                track.album_artist = s;
            }
            if let Some(s) = tag.genre().as_deref().and_then(clean_tag) {
                track.genre = s;
            }
            track.year = tag.year();
            track.track_number = tag.track();
            track.disc_number = tag.disk();
            if let Some(s) = tag.get_string(&ItemKey::Composer).and_then(clean_tag) {
                track.composer = s;
            }
            if let Some(s) = tag.comment().as_deref().and_then(clean_tag) {
                track.comment = s;
            }
            if let Some(v) = tag.get_string(&ItemKey::Lyrics) {
                let s = fix_korean_mojibake(v);
                if !s.is_empty() {
                    track.embedded_lyrics = Some(s.clone());
                    track.searchable_lyrics = s.to_lowercase();
                }
            }
            for item in tag.items() {
                if let Some(val) = item.value().text() {
                    track
                        .all_tags
                        .push((format!("{:?}", item.key()), fix_korean_mojibake(val)));
                }
            }
        }
    }

    // Partial HTTP Range buffers often make MP3/AAC duration look tiny (e.g. 0.8s).
    // When file_size is large relative to the computed duration, recompute from bitrate.
    if let (Some(kbps), size) = (track.bitrate_kbps, track.file_size_bytes) {
        if kbps > 0 && size > 0 {
            let approx = (size as f64 * 8.0) / (kbps as f64 * 1000.0);
            if track.duration_secs <= 0.0 || (approx > 10.0 && track.duration_secs < approx * 0.25) {
                track.duration_secs = approx;
            }
        }
    }

    track.rebuild_search_blob();
    track
}

/// List JSON files inside `<source_root>/.rustmusicdata/` (returns filename -> URL/file_id).
pub fn list_sync_dir_files(
    source: &mut CloudSourceConfig,
) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    match source.kind {
        CloudSourceKind::WebDav => {
            let root = source.url.trim().trim_end_matches('/');
            if !root.starts_with("http://") && !root.starts_with("https://") {
                return out;
            }
            for name in [
                crate::cloud_sync::INDEX_FILE,
                crate::cloud_sync::LIKES_FILE,
                crate::cloud_sync::PLAYLISTS_FILE,
            ] {
                out.insert(
                    name.to_string(),
                    format!("{root}/{}/{name}", crate::cloud_sync::SYNC_DIR_NAME),
                );
            }
        }
        CloudSourceKind::GoogleDrive => {
            let Ok(token) = ensure_gdrive_access_token(source) else {
                return out;
            };
            let client = agent();
            let parent = if source.folder_id.trim().is_empty() {
                "root".to_string()
            } else {
                source.folder_id.trim().to_string()
            };
            let q = format!(
                "'{}' in parents and name = '{}' and mimeType = 'application/vnd.google-apps.folder' and trashed = false",
                parent.replace('\'', "\\'"),
                crate::cloud_sync::SYNC_DIR_NAME,
            );
            let Ok(resp) = client
                .get("https://www.googleapis.com/drive/v3/files")
                .set("Authorization", &format!("Bearer {token}"))
                .query("q", &q)
                .query("pageSize", "10")
                .query("fields", "files(id,name)")
                .query("supportsAllDrives", "true")
                .query("includeItemsFromAllDrives", "true")
                .call()
            else {
                return out;
            };
            let Ok(val) = resp.into_json::<serde_json::Value>() else {
                return out;
            };
            let Some(sync_folder_id) = val
                .get("files")
                .and_then(|v| v.as_array())
                .and_then(|a| a.first())
                .and_then(|f| f.get("id"))
                .and_then(|v| v.as_str())
                .map(|s| s.to_string())
            else {
                return out;
            };

            let q2 = format!(
                "'{}' in parents and trashed = false",
                sync_folder_id.replace('\'', "\\'")
            );
            let Ok(resp2) = client
                .get("https://www.googleapis.com/drive/v3/files")
                .set("Authorization", &format!("Bearer {token}"))
                .query("q", &q2)
                .query("pageSize", "50")
                .query("fields", "files(id,name)")
                .query("supportsAllDrives", "true")
                .query("includeItemsFromAllDrives", "true")
                .call()
            else {
                return out;
            };
            if let Ok(val2) = resp2.into_json::<serde_json::Value>() {
                if let Some(arr) = val2.get("files").and_then(|v| v.as_array()) {
                    for f in arr {
                        if let (Some(id), Some(name)) = (
                            f.get("id").and_then(|v| v.as_str()),
                            f.get("name").and_then(|v| v.as_str()),
                        ) {
                            out.insert(name.to_string(), id.to_string());
                        }
                    }
                }
            }
        }
    }
    out
}

/// Download a JSON file from `.rustmusicdata/` into memory.
pub fn download_sync_json(source: &mut CloudSourceConfig, locator: &str) -> Option<String> {
    let (url, auth) = match source.kind {
        CloudSourceKind::WebDav => (locator.to_string(), webdav_auth_header(source)),
        CloudSourceKind::GoogleDrive => {
            let token = ensure_gdrive_access_token(source).ok()?;
            (
                format!("https://www.googleapis.com/drive/v3/files/{locator}?alt=media"),
                Some(format!("Bearer {token}")),
            )
        }
    };
    let mut req = agent().get(&url);
    if let Some(ref a) = auth {
        req = req.set("Authorization", a);
    }
    let resp = req.call().ok()?;
    if resp.status() != 200 {
        return None;
    }
    resp.into_string().ok()
}

/// Download a cloud track fully to the temp cache file (streaming, atomic rename).
pub fn download_cloud_track_to_temp(
    source: &mut CloudSourceConfig,
    virtual_path: &Path,
) -> Result<PathBuf, String> {
    let parsed = parse_cloud_path(virtual_path)
        .ok_or_else(|| "클라우드 경로 형식이 올바르지 않습니다.".to_string())?;
    let (url, auth) = match (source.kind, parsed) {
        (CloudSourceKind::WebDav, CloudPathRef::WebDav { url_path, .. }) => {
            (url_path, webdav_auth_header(source))
        }
        (CloudSourceKind::GoogleDrive, CloudPathRef::GoogleDrive { file_id, .. }) => {
            let token = ensure_gdrive_access_token(source)?;
            (
                format!("https://www.googleapis.com/drive/v3/files/{file_id}?alt=media"),
                Some(format!("Bearer {token}")),
            )
        }
        _ => return Err("클라우드 소스 유형이 일치하지 않습니다.".to_string()),
    };

    let dest = temp_file_for(virtual_path);
    if let Some(parent) = dest.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let tmp = dest.with_extension("part");

    let mut req = agent().get(&url);
    if let Some(ref a) = auth {
        req = req.set("Authorization", a);
    }
    let resp = req
        .call()
        .map_err(|e| format!("다운로드 실패: {e}"))?;
    let mut reader = resp.into_reader();
    let mut file = std::fs::File::create(&tmp)
        .map_err(|e| format!("임시 파일 생성 실패: {e}"))?;
    std::io::copy(&mut reader, &mut file)
        .map_err(|e| format!("다운로드 쓰기 실패: {e}"))?;
    file.flush()
        .map_err(|e| format!("임시 파일 flush 실패: {e}"))?;
    drop(file);
    std::fs::rename(&tmp, &dest)
        .map_err(|e| format!("임시 파일 이동 실패: {e}"))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_encodes_rfc4648() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foo"), "Zm9v");
        assert_eq!(base64_encode(b"user:pass"), "dXNlcjpwYXNz");
    }

    #[test]
    fn cloud_uri_roundtrip() {
        let wd = make_webdav_path("abc123", "https://nas.local/music/song.flac");
        assert!(is_cloud_path(&wd));
        assert_eq!(
            parse_cloud_path(&wd),
            Some(CloudPathRef::WebDav {
                source_id: "abc123".into(),
                url_path: "https://nas.local/music/song.flac".into(),
            })
        );

        let gd = make_gdrive_path("drv1", "1a2b3c", "Track.mp3");
        assert!(is_cloud_path(&gd));
        assert_eq!(
            parse_cloud_path(&gd),
            Some(CloudPathRef::GoogleDrive {
                source_id: "drv1".into(),
                file_id: "1a2b3c".into(),
                filename: "Track.mp3".into(),
            })
        );
    }

    #[test]
    fn parses_webdav_propfind_xml() {
        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<D:multistatus xmlns:D="DAV:">
  <D:response>
    <D:href>/music/</D:href>
    <D:propstat><D:prop><D:resourcetype><D:collection/></D:resourcetype></D:prop></D:propstat>
  </D:response>
  <d:response>
    <d:href>/music/IU%20-%20Lilac.flac</d:href>
    <d:propstat><d:prop><d:resourcetype/><d:getcontentlength>34567890</d:getcontentlength></d:prop></d:propstat>
  </d:response>
</D:multistatus>"#;
        let items = parse_propfind_xml(xml);
        assert_eq!(items.len(), 2);
        assert!(items[0].is_collection);
        assert!(!items[1].is_collection);
        assert_eq!(items[1].size, 34567890);
        assert_eq!(percent_decode("IU%20-%20Lilac.flac"), "IU - Lilac.flac");
    }

    #[test]
    fn filename_fallback_splits_artist_title() {
        assert_eq!(
            filename_to_artist_title("IU - Lilac.flac"),
            ("IU".into(), "Lilac".into())
        );
        assert_eq!(
            filename_to_artist_title("SoloTrack.mp3"),
            ("".into(), "SoloTrack".into())
        );
    }

    #[test]
    fn detects_os_cloud_mount_paths() {
        assert!(is_cloud_mount_path(Path::new(
            "/Users/test/Library/CloudStorage/GoogleDrive-me@gmail.com/My Drive/Music"
        )));
        assert!(is_cloud_mount_path(Path::new(
            "/Users/test/Library/Mobile Documents/com~apple~CloudDocs/Music"
        )));
        assert!(is_cloud_mount_path(Path::new(
            r"G:\내 드라이브\Music\IU - Lilac.flac"
        )));
        assert!(is_cloud_mount_path(Path::new(
            r"C:\Users\me\OneDrive\Music"
        )));
        assert!(!is_cloud_mount_path(Path::new("/Users/test/Music/Albums")));
    }

    #[test]
    fn builds_stub_track_from_cloud_mount_path() {
        let p = Path::new("/Users/test/Library/CloudStorage/GoogleDrive-a@b.com/My Drive/LILAC/IU - Lilac.flac");
        let t = build_cloud_mount_stub_track(p);
        assert_eq!(t.artist, "IU");
        assert_eq!(t.title, "Lilac");
        assert_eq!(t.album, "LILAC");
        assert_eq!(t.format, "FLAC");
        assert_eq!(t.duration_secs, 0.0);
    }

    #[test]
    fn fixes_latin1_misdecoded_korean_cp949() {
        // "아이유" encoded in EUC-KR/CP949 bytes mis-interpreted as Latin-1 chars
        let (bytes, _, _) = encoding_rs::EUC_KR.encode("아이유");
        let mojibake: String = bytes.iter().map(|&b| b as char).collect();
        assert_eq!(fix_korean_mojibake(&mojibake), "아이유");
        // "딱 10cm만" encoded in UTF-8 bytes mis-interpreted as Latin-1 chars
        let utf8_moji: String = "딱 10cm만".as_bytes().iter().map(|&b| b as char).collect();
        assert_eq!(fix_korean_mojibake(&utf8_moji), "딱 10cm만");
        // Valid UTF-8 accents & Hangul stay untouched
        assert_eq!(fix_korean_mojibake("ROSÉ"), "ROSÉ");
        assert_eq!(fix_korean_mojibake("라일락"), "라일락");
    }

    #[test]
    fn parses_id3v2_synchsafe_length() {
        let mut hdr = [0u8; 10];
        hdr[0..3].copy_from_slice(b"ID3");
        hdr[3] = 4;
        // 510933 = 0x1F << 14 | 0x17 << 7 | 0x55
        let sz: u32 = 510_933;
        hdr[6] = ((sz >> 21) & 0x7f) as u8;
        hdr[7] = ((sz >> 14) & 0x7f) as u8;
        hdr[8] = ((sz >> 7) & 0x7f) as u8;
        hdr[9] = (sz & 0x7f) as u8;
        assert_eq!(id3v2_total_len(&hdr), Some(510_943));
    }

    #[test]
    fn parses_mp4_moov_end() {
        let mut mp4 = Vec::new();
        mp4.extend_from_slice(&32u32.to_be_bytes());
        mp4.extend_from_slice(b"ftyp");
        mp4.extend_from_slice(&[0u8; 24]);
        mp4.extend_from_slice(&199_089u32.to_be_bytes());
        mp4.extend_from_slice(b"moov");
        mp4.extend_from_slice(&[0u8; 8]);
        assert_eq!(mp4_moov_end(&mp4), Some(199_121));
    }

    #[cfg(target_os = "windows")]
    #[test]
    fn deferred_local_file_allows_hydrated_onedrive_on_windows() {
        let dir = std::env::temp_dir()
            .join(format!("rustmusic_onedrive_test_{}", std::process::id()))
            .join("OneDrive")
            .join("Music");
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("song.flac");
        std::fs::write(&file, b"dummy").unwrap();

        assert!(is_cloud_mount_path(&file));
        assert!(!is_deferred_local_file(&file));
        assert!(is_deferred_local_file(Path::new(
            r"G:\내 드라이브\Music\IU - Lilac.flac"
        )));

        let _ = std::fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn extracts_flac_cover_front_and_skips_url_picture() {
        fn make_picture_block(pic_type: u32, mime: &str, data: &[u8], is_last: bool) -> Vec<u8> {
            let mut body = Vec::new();
            body.extend_from_slice(&pic_type.to_be_bytes());
            body.extend_from_slice(&(mime.len() as u32).to_be_bytes());
            body.extend_from_slice(mime.as_bytes());
            body.extend_from_slice(&0u32.to_be_bytes()); // desc_len
            body.extend_from_slice(&[0u8; 16]); // width, height, depth, colors
            body.extend_from_slice(&(data.len() as u32).to_be_bytes());
            body.extend_from_slice(data);

            let len = body.len();
            let mut block = Vec::with_capacity(4 + len);
            block.push(if is_last { 0x86 } else { 0x06 });
            block.push(((len >> 16) & 0xff) as u8);
            block.push(((len >> 8) & 0xff) as u8);
            block.push((len & 0xff) as u8);
            block.extend_from_slice(&body);
            block
        }

        let mut flac = Vec::new();
        flac.extend_from_slice(b"fLaC");
        flac.extend_from_slice(&make_picture_block(3, "-->", b"https://example.com/a.jpg", false));
        flac.extend_from_slice(&make_picture_block(0, "image/jpeg", b"OTHER_IMG", false));
        flac.extend_from_slice(&make_picture_block(3, "image/png", b"FRONT_IMG", true));

        let dir = std::env::temp_dir().join(format!("rustmusic_flac_pic_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("test.flac");
        std::fs::write(&path, &flac).unwrap();

        let pics = extract_flac_pictures_from_file(&path);
        assert_eq!(pics, vec![b"FRONT_IMG".to_vec(), b"OTHER_IMG".to_vec()]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
