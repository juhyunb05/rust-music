use crate::i18n::{tr, Lang};
use crate::apple_ui::{self as ui_kit, ButtonVariant, Icon, Theme};
use crate::audio::{AudioEngine, PlaybackState};
use crate::config::{
    default_right_panel_width, default_sidebar_width, AppConfig, CloudSourceConfig,
    CloudSourceKind, RepeatMode, ThemeMode,
};
use crate::metadata::{
    format_duration, library_cache_path, load_album_art_rgba, load_library_cache_streaming,
    load_playing_album_art_rgba, matches_text_query, now_unix_secs, rename_track_files,
    save_embedded_lyrics, save_library_cache_async, save_track_metadata,
    scan_directories_async, EditableMetadata, ScanMessage, Track,
};
use crate::playlists::{
    create_wpl_playlist, default_playlists_dir, delete_playlist_file, load_all_playlists,
    load_playlist_file, paths_equal, save_playlist, sync_favorites_wpl, Playlist, PlaylistFormat,
};
use crate::recommend::{
    self, AnalysisJob, AnalysisOutcome, AnalysisStore, HomeData, ListenSession, ListeningHistory,
    RecReason,
};
use crate::subtitles::{
    fetch_synced_lyrics_async, format_timestamp, load_subtitle_file, load_subtitles_for_track,
    lrc_cache_file_for, parse_embedded_lyrics, save_lrc_sidecar, save_lyrics_sidecar,
    LyricsFetchResult, SubtitleLine, SubtitleSource, SubtitleTrack,
};
use egui::{
    Align, Align2, Color32, ColorImage, CornerRadius, FontId, Id, Key, Layout, Pos2, Rect,
    ScrollArea, Sense, Stroke, StrokeKind, TextEdit, TextureHandle, TextureOptions, Ui, Vec2,
    ViewportCommand,
};
#[cfg(not(target_os = "macos"))]
use egui::ResizeDirection;
use rand::Rng;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// Media-key support (Windows): the window procedure stashes the pressed media
// key here; update() drains it and repaints on demand.
#[cfg(target_os = "windows")]
static MEDIA_CMD: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
#[cfg(target_os = "windows")]
static APP_CTX: std::sync::OnceLock<egui::Context> = std::sync::OnceLock::new();
#[cfg(target_os = "windows")]
static OLD_WNDPROC: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);

#[cfg(target_os = "windows")]
fn install_media_key_hook(hwnd: isize, ctx: egui::Context) {
    use std::ffi::c_void;
    use std::sync::atomic::Ordering;

    #[link(name = "user32")]
    extern "system" {
        fn SetWindowLongPtrW(hwnd: *mut c_void, index: i32, value: *mut c_void) -> isize;
        fn CallWindowProcW(
            old: *mut c_void,
            hwnd: *mut c_void,
            msg: u32,
            wp: usize,
            lp: isize,
        ) -> isize;
    }
    const GWLP_WNDPROC: i32 = -4;
    const WM_KEYDOWN: u32 = 0x0100;
    // VK_MEDIA_NEXT_TRACK / PREVIOUS / STOP / PLAY_PAUSE
    const VK_MEDIA_NEXT: usize = 0xB0;
    const VK_MEDIA_PREV: usize = 0xB1;
    const VK_MEDIA_STOP: usize = 0xB2;
    const VK_MEDIA_PLAY_PAUSE: usize = 0xB3;

    unsafe extern "system" fn wnd_proc(hwnd: *mut c_void, msg: u32, wp: usize, lp: isize) -> isize {
        if msg == WM_KEYDOWN {
            let cmd = match wp {
                VK_MEDIA_PLAY_PAUSE => Some(1u8),
                VK_MEDIA_NEXT => Some(2),
                VK_MEDIA_PREV => Some(3),
                VK_MEDIA_STOP => Some(4),
                _ => None,
            };
            if let Some(c) = cmd {
                MEDIA_CMD.store(c, Ordering::Relaxed);
                if let Some(ctx) = APP_CTX.get() {
                    ctx.request_repaint();
                }
                return 0;
            }
        }
        CallWindowProcW(
            OLD_WNDPROC.load(Ordering::Relaxed) as *mut c_void,
            hwnd,
            msg,
            wp,
            lp,
        )
    }

    let _ = APP_CTX.set(ctx);
    unsafe {
        let old = SetWindowLongPtrW(
            hwnd as *mut c_void,
            GWLP_WNDPROC,
            wnd_proc as *mut c_void,
        );
        OLD_WNDPROC.store(old as isize, Ordering::Relaxed);
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ActiveView {
    Home,
    AllSongs,
    Albums,
    AlbumDetail(String, String), // album name, album artist
    Artists,
    ArtistDetail(String),
    Likes,
    RecentAdded,
    Playlist(usize),
    Directories,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AddedWithin {
    Day,
    Week,
    Month,
    Year,
    All,
}

impl AddedWithin {
    const CHOICES: [Self; 5] = [Self::Day, Self::Week, Self::Month, Self::Year, Self::All];

    fn label_key(self) -> &'static str {
        match self {
            Self::Day => "recent_1d",
            Self::Week => "recent_7d",
            Self::Month => "recent_1m",
            Self::Year => "recent_1y",
            Self::All => "recent_all",
        }
    }

    fn includes(self, added_secs: u64, now_secs: u64) -> bool {
        let max_age = match self {
            Self::Day => 24 * 60 * 60,
            Self::Week => 7 * 24 * 60 * 60,
            Self::Month => 30 * 24 * 60 * 60,
            Self::Year => 365 * 24 * 60 * 60,
            Self::All => return true,
        };
        added_secs > 0 && now_secs.saturating_sub(added_secs) <= max_age
    }
}

struct AlbumCard {
    name: String,
    album_artist: String,
    artist: String,
    rep_paths: Vec<PathBuf>,
    count: usize,
    primary: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum RightPanelTab {
    Lyrics,
    Queue,
    Metadata,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SortColumn {
    TrackNum,
    Title,
    Artist,
    Album,
    Duration,
    Format,
    Subtitle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LyricsMode {
    View,
    Edit,
    TapSync,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HistoryOp {
    Push,
    Keep,
}

#[derive(Default)]
struct PlaybackHistory {
    entries: Vec<PathBuf>,
    cursor: Option<usize>,
}

#[allow(dead_code)]
impl PlaybackHistory {
    const MAX_LEN: usize = 200;

    fn push(&mut self, path: PathBuf) {
        if let Some(cur) = self.cursor {
            if self.entries.get(cur) == Some(&path) {
                return;
            }
            self.entries.truncate(cur + 1);
        }
        if self.entries.last() != Some(&path) {
            self.entries.push(path);
            if self.entries.len() > Self::MAX_LEN {
                self.entries.remove(0);
            }
        }
        self.cursor = Some(self.entries.len() - 1);
    }

    fn set_cursor(&mut self, pos: usize) {
        if pos < self.entries.len() {
            self.cursor = Some(pos);
        }
    }

    fn prev_candidate(&self, resolve: impl Fn(&Path) -> Option<usize>) -> Option<(usize, usize)> {
        let cur = self.cursor?;
        for i in (0..cur).rev() {
            if let Some(idx) = resolve(&self.entries[i]) {
                return Some((i, idx));
            }
        }
        None
    }

    fn next_candidate(&self, resolve: impl Fn(&Path) -> Option<usize>) -> Option<(usize, usize)> {
        let cur = self.cursor?;
        for i in (cur + 1)..self.entries.len() {
            if let Some(idx) = resolve(&self.entries[i]) {
                return Some((i, idx));
            }
        }
        None
    }
}

fn path_dedup_key(path: &Path) -> String {
    if cfg!(windows) {
        path.to_string_lossy().to_lowercase()
    } else {
        path.to_string_lossy().into_owned()
    }
}

/// Fixed per-cycle permutation for shuffle playback: once shuffled, tracks play
/// strictly in `order`, each track appears at most once per cycle, and the
/// Queue panel renders `upcoming_paths()` verbatim.
#[derive(Default)]
struct ShuffleQueue {
    order: Vec<PathBuf>,
    cursor: Option<usize>,
}

impl ShuffleQueue {
    fn build(&mut self, paths: Vec<PathBuf>, anchor: Option<&Path>, avoid_first: Option<&Path>) {
        use rand::seq::SliceRandom;

        let mut seen: HashSet<String> = HashSet::with_capacity(paths.len());
        let mut unique: Vec<PathBuf> = Vec::with_capacity(paths.len());
        for p in paths {
            let key = path_dedup_key(&p);
            if seen.insert(key) {
                unique.push(p);
            }
        }

        let mut rng = rand::thread_rng();
        if let Some(a) = anchor {
            unique.retain(|p| !paths_equal(p, a));
            unique.shuffle(&mut rng);
            let mut order = Vec::with_capacity(unique.len() + 1);
            order.push(a.to_path_buf());
            order.extend(unique);
            self.order = order;
            self.cursor = Some(0);
        } else {
            unique.shuffle(&mut rng);
            if let Some(av) = avoid_first {
                if unique.len() > 1 && paths_equal(&unique[0], av) {
                    let swap_idx = rng.gen_range(1..unique.len());
                    unique.swap(0, swap_idx);
                }
            }
            self.cursor = if unique.is_empty() { None } else { Some(0) };
            self.order = unique;
        }
    }

    fn clear(&mut self) {
        self.order.clear();
        self.cursor = None;
    }

    fn is_empty(&self) -> bool {
        self.order.is_empty()
    }

    fn set_cursor(&mut self, pos: usize) {
        if pos < self.order.len() {
            self.cursor = Some(pos);
        }
    }

    fn first_candidate(&self, resolve: impl Fn(&Path) -> Option<usize>) -> Option<(usize, usize)> {
        for (i, p) in self.order.iter().enumerate() {
            if let Some(idx) = resolve(p) {
                return Some((i, idx));
            }
        }
        None
    }

    fn prev_candidate(&self, resolve: impl Fn(&Path) -> Option<usize>) -> Option<(usize, usize)> {
        let cur = self.cursor?;
        for i in (0..cur).rev() {
            if let Some(idx) = resolve(&self.order[i]) {
                return Some((i, idx));
            }
        }
        None
    }

    fn next_candidate(&self, resolve: impl Fn(&Path) -> Option<usize>) -> Option<(usize, usize)> {
        let start = self.cursor.map(|c| c + 1).unwrap_or(0);
        for i in start..self.order.len() {
            if let Some(idx) = resolve(&self.order[i]) {
                return Some((i, idx));
            }
        }
        None
    }

    fn upcoming_start_pos(&self) -> usize {
        self.cursor.map(|c| c + 1).unwrap_or(0)
    }

    fn upcoming_paths(&self) -> &[PathBuf] {
        match self.cursor {
            Some(c) => self.order.get(c + 1..).unwrap_or(&[]),
            None => &self.order,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SettingsTab {
    General,
    Playback,
    Library,
    Lyrics,
    Data,
    About,
}

const MOBILE_BREAKPOINT: f32 = 640.0;
const COMPACT_BREAKPOINT: f32 = 960.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LayoutMode {
    Mobile,
    Compact,
    Desktop,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum MobileExpandedTab {
    Player,
    Lyrics,
}

fn layout_mode_for_width(width: f32) -> LayoutMode {
    if width < MOBILE_BREAKPOINT {
        LayoutMode::Mobile
    } else if width < COMPACT_BREAKPOINT {
        LayoutMode::Compact
    } else {
        LayoutMode::Desktop
    }
}

pub struct MusicPlayerApp {
    #[allow(dead_code)]
    hwnd: Option<isize>,
    #[allow(dead_code)]
    macos_ns_view: Option<usize>,
    config: AppConfig,
    audio: AudioEngine,
    theme: Theme,

    // Library & Playlists
    tracks: Vec<Track>,
    filtered_indices: Vec<usize>,
    playlists: Vec<Playlist>,
    search_query: String,
    last_search_query: String,
    last_view_for_filter: ActiveView,
    sort_col: SortColumn,
    sort_asc: bool,
    // Album opened inside the artist detail page (name, album artist); None = album shelf
    artist_open_album: Option<(String, String)>,
    recent_added_range: AddedWithin,
    recent_added_albums: bool,
    album_detail_from_recent: bool,

    // Selection & playback tracking
    selected_track_idx: Option<usize>,
    playing_track_idx: Option<usize>,
    play_history: PlaybackHistory,
    shuffle_queue: ShuffleQueue,
    selected_dir_idx: Option<usize>,

    // High-res Now Playing cover art
    album_art: Option<TextureHandle>,
    album_art_path: Option<PathBuf>,
    // Original-resolution cover, only loaded for the expanded Now Playing view
    album_art_full: Option<TextureHandle>,
    album_art_full_path: Option<PathBuf>,

    // Async thumbnail cache for Albums / Artists grids
    art_cache: HashMap<PathBuf, Option<TextureHandle>>,
    art_pending: HashSet<PathBuf>,
    art_req_tx: Sender<(PathBuf, u32)>,
    art_res_tx: Sender<(PathBuf, u32, Option<(usize, usize, Vec<u8>)>)>,
    art_res_rx: Receiver<(PathBuf, u32, Option<(usize, usize, Vec<u8>)>)>,

    // Seek bar state
    is_seeking: bool,
    seek_preview_secs: f64,

    // Real-time subtitle, editor & tap-to-sync state
    subtitles: SubtitleTrack,
    subtitle_offset_ms: i64,
    last_active_sub_idx: Option<usize>,
    lyrics_rx: Option<Receiver<LyricsFetchResult>>,
    is_fetching_lyrics: bool,
    show_lyrics_settings: bool,
    lyrics_mode: LyricsMode,
    lyrics_editor_text: String,
    tap_sync_lines: Vec<(Option<f64>, String)>,
    tap_sync_cursor: usize,
    last_tap_sync_cursor: usize,

    // Metadata editing state
    editing_meta_path: Option<PathBuf>,
    meta_draft: EditableMetadata,
    is_editing_meta: bool,

    // Playlist creation modal
    show_new_playlist_modal: bool,
    new_playlist_name: String,
    pending_playlist_track: Option<PathBuf>,
    /// Playlist index awaiting "already contains this track — add anyway?" confirmation
    confirm_dup_pl: Option<usize>,
    show_settings: bool,
    settings_tab: SettingsTab,
    show_eq_window: bool,
    confirm_reset_settings: bool,
    pending_resume_track: bool,

    // Transient toast notification (text, created_at)
    toast: Option<(String, Instant)>,

    // Background directory scan
    scan_rx: Option<Receiver<ScanMessage>>,
    scan_buffer: Vec<Track>,
    is_scanning: bool,
    scan_progress: (usize, usize),

    // Startup background load (cache streamed in batches + playlists)
    library_load_rx: Option<Receiver<StartupMsg>>,
    pending_startup_scan: bool,

    // Home: audio analysis, listening history & recommendations
    analysis: AnalysisStore,
    history: ListeningHistory,
    analysis_tx: Sender<AnalysisJob>,
    analysis_rx: Receiver<AnalysisOutcome>,
    analysis_scheduled: HashSet<String>,
    analysis_last_save: Instant,
    listen_session: ListenSession,
    listen_last_tick: Instant,
    listen_last_save: Instant,
    // Musicolet-compatible backups (<music folder>/RMData)
    musicolet_backup_dirty: bool,
    musicolet_backup_changed_at: Instant,
    musicolet_backup_rx: Option<Receiver<Vec<String>>>,
    home_data: Option<HomeData>,
    home_dirty: bool,
    home_analysis_dirty: bool,
    home_last_build: Instant,

    // UI state
    active_view: ActiveView,
    right_panel_tab: RightPanelTab,
    now_playing_expanded: bool,
    /// Sleep timer: when set, playback stops at this instant.
    sleep_timer_ends: Option<Instant>,
    show_search_help: bool,
    focus_search_requested: bool,
    startup_frames: u32,

    // Cloud storage state
    selected_cloud_idx: Option<usize>,
    show_add_cloud_modal: bool,
    cloud_draft_kind: CloudSourceKind,
    cloud_draft_name: String,
    cloud_draft_url: String,
    cloud_draft_user: String,
    cloud_draft_pass: String,
    cloud_draft_client_id: String,
    cloud_draft_client_secret: String,
    cloud_draft_folder_id: String,
    cloud_oauth_rx: Option<Receiver<Result<crate::cloud::GDriveTokens, String>>>,
    cloud_oauth_pending: bool,
    cloud_dl_rx: Option<
        Receiver<(
            usize,
            HistoryOp,
            Result<(PathBuf, Option<(String, String, u64)>), String>,
        )>,
    >,
    cloud_dl_active: bool,
    meta_hydrate_rx: Option<Receiver<Track>>,
    scan_last_checkpoint: usize,

    // Responsive / mobile layout state
    mobile_drawer_open: bool,
    mobile_lyrics_open: bool,
    mobile_expanded_tab: MobileExpandedTab,
}

enum StartupMsg {
    Batch(Vec<Track>),
    Done(Vec<Playlist>),
}

impl MusicPlayerApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        hwnd: Option<isize>,
        macos_ns_view: Option<usize>,
    ) -> Self {
        let mut config = AppConfig::load();
        let dark_mode = match config.theme_mode {
            Some(ThemeMode::Dark) => true,
            Some(ThemeMode::Light) => false,
            Some(ThemeMode::System) => cc
                .egui_ctx
                .system_theme()
                .map(|t| t == egui::Theme::Dark)
                .unwrap_or(config.dark_mode),
            None => config.dark_mode,
        };
        config.dark_mode = dark_mode;
        let theme = Theme::from_dark(dark_mode);
        ui_kit::apply_style(&cc.egui_ctx, theme);
        cc.egui_ctx.set_zoom_factor(config.ui_scale.clamp(0.8, 1.4));

        let mut audio = AudioEngine::new(config.volume, Lang::from_code(&config.language));
        audio.set_dsp(
            config.eq_enabled,
            config.eq_gains,
            config.eq_q,
            config.eq_preamp,
            config.normalize_volume,
        );
        #[cfg(target_os = "windows")]
        if let Some(h) = hwnd {
            install_media_key_hook(h, cc.egui_ctx.clone());
        }
        let load_tracks = !config.directories.is_empty() || !config.cloud_sources.is_empty();
        crate::cloud::set_active_sources(&config.cloud_sources);
        let pending_startup_scan = load_tracks && config.scan_on_startup;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let playlists = load_all_playlists();
            if load_tracks {
                // Stream cache tracks in batches so the list fills instantly.
                let (btx, brx) = mpsc::channel();
                std::thread::spawn(move || load_library_cache_streaming(btx));
                while let Ok(batch) = brx.recv() {
                    if tx.send(StartupMsg::Batch(batch)).is_err() {
                        return;
                    }
                }
            }
            let _ = tx.send(StartupMsg::Done(playlists));
        });
        let library_load_rx = Some(rx);

        // Parallel worker pool for cover art: grid thumbnails (192px) and the
        // now-playing high-res cover (512px). Disk-cached, so most loads are instant.
        let (art_req_tx, art_req_rx) = mpsc::channel::<(PathBuf, u32)>();
        let (art_res_tx, art_res_rx) =
            mpsc::channel::<(PathBuf, u32, Option<(usize, usize, Vec<u8>)>)>();
        {
            let queue = Arc::new(Mutex::new(art_req_rx));
            let num_workers = std::thread::available_parallelism()
                .map(|n| n.get().clamp(2, 8))
                .unwrap_or(4);
            for _ in 0..num_workers {
                let q = Arc::clone(&queue);
                let rtx = art_res_tx.clone();
                std::thread::spawn(move || {
                    while let Ok((path, size)) = q.lock().unwrap().recv() {
                        let rgba = load_album_art_rgba(&path, size);
                        if rtx.send((path, size, rgba)).is_err() {
                            break;
                        }
                    }
                });
            }
        }

        // Background audio analysis worker (feeds the Home recommendation engine)
        let (analysis_tx, analysis_job_rx) = mpsc::channel::<AnalysisJob>();
        let analysis_rx = recommend::spawn_analysis_worker(analysis_job_rx);
        let analysis = AnalysisStore::load();
        let history = ListeningHistory::load();
        let now = Instant::now();
        let startup_resume_track = config.last_track_path.is_some();
        let startup_subtitle_offset_ms = config.lyrics_sync_offset_ms;

        Self {
            hwnd,
            macos_ns_view,
            config,
            audio,
            theme,
            tracks: Vec::new(),
            filtered_indices: Vec::new(),
            playlists: Vec::new(),
            search_query: String::new(),
            last_search_query: String::new(),
            last_view_for_filter: ActiveView::AllSongs,
            sort_col: SortColumn::Title,
            sort_asc: true,
            artist_open_album: None,
            recent_added_range: AddedWithin::All,
            recent_added_albums: false,
            album_detail_from_recent: false,
            selected_track_idx: None,
            playing_track_idx: None,
            play_history: PlaybackHistory::default(),
            shuffle_queue: ShuffleQueue::default(),
            selected_dir_idx: None,
            album_art: None,
            album_art_path: None,
            album_art_full: None,
            album_art_full_path: None,
            art_cache: HashMap::new(),
            art_pending: HashSet::new(),
            art_req_tx,
            art_res_tx,
            art_res_rx,
            is_seeking: false,
            seek_preview_secs: 0.0,
            subtitles: SubtitleTrack::default(),
            subtitle_offset_ms: startup_subtitle_offset_ms,
            last_active_sub_idx: None,
            lyrics_rx: None,
            is_fetching_lyrics: false,
            show_lyrics_settings: false,
            lyrics_mode: LyricsMode::View,
            lyrics_editor_text: String::new(),
            tap_sync_lines: Vec::new(),
            tap_sync_cursor: 0,
            last_tap_sync_cursor: 0,
            editing_meta_path: None,
            meta_draft: EditableMetadata::default(),
            is_editing_meta: false,
            show_new_playlist_modal: false,
            show_settings: false,
            settings_tab: SettingsTab::General,
            show_eq_window: false,
            confirm_reset_settings: false,
            pending_resume_track: startup_resume_track,
            new_playlist_name: String::new(),
            pending_playlist_track: None,
            confirm_dup_pl: None,
            toast: None,
            scan_rx: None,
            scan_buffer: Vec::new(),
            // Show the scanning/loading state instead of the "empty library" screen
            // while the 60MB+ cache loads in the background.
            is_scanning: pending_startup_scan,
            scan_progress: (0, 0),
            library_load_rx,
            pending_startup_scan,
            analysis,
            history,
            analysis_tx,
            analysis_rx,
            analysis_scheduled: HashSet::new(),
            analysis_last_save: now,
            listen_session: ListenSession::default(),
            listen_last_tick: now,
            listen_last_save: now,
            musicolet_backup_dirty: false,
            musicolet_backup_changed_at: now,
            musicolet_backup_rx: None,
            home_data: None,
            home_dirty: true,
            home_analysis_dirty: false,
            home_last_build: now,
            active_view: ActiveView::Home,
            right_panel_tab: RightPanelTab::Lyrics,
            now_playing_expanded: false,
            sleep_timer_ends: None,
            show_search_help: false,
            focus_search_requested: false,
            startup_frames: 0,
            selected_cloud_idx: None,
            show_add_cloud_modal: false,
            cloud_draft_kind: CloudSourceKind::WebDav,
            cloud_draft_name: String::new(),
            cloud_draft_url: String::new(),
            cloud_draft_user: String::new(),
            cloud_draft_pass: String::new(),
            cloud_draft_client_id: String::new(),
            cloud_draft_client_secret: String::new(),
            cloud_draft_folder_id: String::new(),
            cloud_oauth_rx: None,
            cloud_oauth_pending: false,
            cloud_dl_rx: None,
            cloud_dl_active: false,
            meta_hydrate_rx: None,
            scan_last_checkpoint: 0,
            mobile_drawer_open: false,
            mobile_lyrics_open: false,
            mobile_expanded_tab: MobileExpandedTab::Player,
        }
    }

    fn show_toast(&mut self, msg: impl Into<String>) {
        self.toast = Some((msg.into(), Instant::now()));
    }

    fn apply_theme(&mut self, ctx: &egui::Context, dark: bool) {
        self.config.dark_mode = dark;
        self.theme = Theme::from_dark(dark);
        ui_kit::apply_style(ctx, self.theme);
        if let Some(h) = self.hwnd {
            crate::set_windows_window_border(h, dark);
        }
    }

    fn set_theme_mode(&mut self, ctx: &egui::Context, mode: ThemeMode) {
        self.config.theme_mode = Some(mode);
        let dark = match mode {
            ThemeMode::Dark => true,
            ThemeMode::Light => false,
            ThemeMode::System => ctx
                .system_theme()
                .map(|t| t == egui::Theme::Dark)
                .unwrap_or(self.config.dark_mode),
        };
        self.apply_theme(ctx, dark);
        self.config.save();
    }

    fn lang(&self) -> Lang {
        Lang::from_code(&self.config.language)
    }

    fn tr(&self, key: &str) -> &'static str {
        tr(self.lang(), key)
    }

    fn is_liked(&self, path: &Path) -> bool {
        self.config.liked_paths.iter().any(|p| paths_equal(p, path))
    }

    fn toggle_like(&mut self, path: &Path) {
        if let Some(pos) = self
            .config
            .liked_paths
            .iter()
            .position(|p| paths_equal(p, path))
        {
            self.config.liked_paths.remove(pos);
            self.show_toast(self.tr("like_removed"));
        } else {
            self.config.liked_paths.push(path.to_path_buf());
            self.show_toast(self.tr("like_added"));
        }
        self.config.save();
        if self.config.likes_autosync {
            sync_favorites_wpl(&self.config.liked_paths);
        }
        self.home_dirty = true;
        if self.active_view == ActiveView::Likes {
            self.rebuild_filter();
        }
        self.schedule_musicolet_backup();
    }

    fn add_track_to_playlist(&mut self, pl_idx: usize, track_path: &Path, force: bool) {
        let lang = self.lang();
        let Some(pl) = self.playlists.get_mut(pl_idx) else {
            return;
        };
        let name = pl.name.clone();
        if !force && pl.tracks.iter().any(|p| paths_equal(p, track_path)) {
            self.show_toast(tr(lang, "pl_dup").replace("{name}", &name));
            return;
        }
        pl.tracks.push(track_path.to_path_buf());
        self.home_dirty = true;
        match save_playlist(pl, lang) {
            Ok(()) => {
                self.show_toast(tr(lang, "pl_added").replace("{name}", &name));
                self.schedule_musicolet_backup();
            }
            Err(e) => self.show_toast(e),
        }
    }

    fn remove_track_from_playlist(&mut self, pl_idx: usize, track_path: &Path) {
        let lang = self.lang();
        let Some(pl) = self.playlists.get_mut(pl_idx) else {
            return;
        };
        pl.tracks.retain(|p| !paths_equal(p, track_path));
        self.home_dirty = true;
        let name = pl.name.clone();
        match save_playlist(pl, lang) {
            Ok(()) => {
                self.show_toast(tr(lang, "pl_removed").replace("{name}", &name));
                self.schedule_musicolet_backup();
                if self.active_view == ActiveView::Playlist(pl_idx) {
                    self.rebuild_filter();
                }
            }
            Err(e) => self.show_toast(e),
        }
    }

    fn import_playlist_file(&mut self) {
        if let Some(file) = crate::platform::pick_file(
            self.tr("dlg_import_pl"),
            self.tr("filter_playlist"),
            &["wpl", "zpl", "m3u8", "m3u"],
        ) {
            match load_playlist_file(&file, self.lang()) {
                Ok(mut pl) => {
                    let dir = default_playlists_dir();
                    let dest_name = file
                        .file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_else(|| format!("{}.wpl", pl.name));
                    let dest = dir.join(dest_name);
                    if !paths_equal(&pl.path, &dest) {
                        pl.path = dest;
                        if let Err(e) = save_playlist(&pl, self.lang()) {
                            self.show_toast(e);
                            return;
                        }
                    }
                    self.playlists = load_all_playlists();
                    self.home_dirty = true;
                    if let Some(idx) = self.playlists.iter().position(|p| paths_equal(&p.path, &pl.path)) {
                        self.active_view = ActiveView::Playlist(idx);
                        self.rebuild_filter();
                    }
                    self.show_toast(self.tr("pl_imported").replace("{name}", &pl.name));
                    self.schedule_musicolet_backup();
                }
                Err(e) => self.show_toast(e),
            }
        }
    }

    fn start_rescan(&mut self) {
        let (tx, rx) = mpsc::channel();
        self.scan_rx = Some(rx);
        self.is_scanning = true;
        self.scan_progress = (0, 0);
        self.scan_last_checkpoint = 0;
        let existing = self.tracks.clone();
        crate::cloud::set_active_sources(&self.config.cloud_sources);
        scan_directories_async(
            self.config.directories.clone(),
            self.config.cloud_sources.clone(),
            existing,
            tx,
        );
    }

    fn poll_scan(&mut self) {
        let mut scan_finished = false;
        let mut live_changed = false;
        let mut notices: Vec<String> = Vec::new();
        let mut token_updates: Vec<(String, String, u64)> = Vec::new();
        if let Some(ref rx) = self.scan_rx {
            while let Ok(msg) = rx.try_recv() {
                match msg {
                    ScanMessage::Started { total } => {
                        self.scan_progress = (0, total);
                    }
                    ScanMessage::CloudStubs { tracks: stubs } => {
                        let mut existing: HashSet<PathBuf> =
                            self.tracks.iter().map(|t| t.path.clone()).collect();
                        for t in stubs {
                            if existing.insert(t.path.clone()) {
                                self.tracks.push(t);
                                live_changed = true;
                            }
                        }
                    }
                    ScanMessage::Batch {
                        tracks: batch,
                        scanned,
                        total,
                    } => {
                        // Stream cloud tracks into the visible list live (and upgrade stubs in-place).
                        let has_cloud = batch.iter().any(|t| crate::cloud::is_cloud_path(&t.path));
                        if has_cloud {
                            let mut pos_map: HashMap<PathBuf, usize> = self
                                .tracks
                                .iter()
                                .enumerate()
                                .map(|(i, t)| (t.path.clone(), i))
                                .collect();
                            for t in &batch {
                                if let Some(&idx) = pos_map.get(&t.path) {
                                    let mut incoming = t.clone();
                                    let prev_added = self.tracks[idx].effective_added_secs();
                                    if prev_added > 0 {
                                        incoming.added_secs = prev_added;
                                    }
                                    self.tracks[idx] = incoming;
                                    live_changed = true;
                                } else {
                                    let idx = self.tracks.len();
                                    pos_map.insert(t.path.clone(), idx);
                                    self.tracks.push(t.clone());
                                    live_changed = true;
                                }
                            }
                        }
                        self.scan_buffer.extend(batch);
                        self.scan_progress = (scanned, total);
                        if self.scan_buffer.len() >= self.scan_last_checkpoint + 200 {
                            self.scan_last_checkpoint = self.scan_buffer.len();
                            save_library_cache_async(self.scan_buffer.clone());
                        }
                    }
                    ScanMessage::CloudNotice(msg) => {
                        notices.push(msg);
                    }
                    ScanMessage::CloudTokenUpdated {
                        source_id,
                        access_token,
                        expires_at,
                    } => {
                        token_updates.push((source_id, access_token, expires_at));
                    }
                    ScanMessage::Finished { total } => {
                        self.scan_progress = (total, total);
                        scan_finished = true;
                    }
                }
            }
        }
        if live_changed && !scan_finished {
            self.home_dirty = true;
            self.rebuild_filter();
        }
        if !token_updates.is_empty() {
            for (sid, tok, exp) in token_updates {
                if let Some(src) = self.config.cloud_sources.iter_mut().find(|s| s.id == sid) {
                    src.access_token = tok;
                    src.token_expires_at = exp;
                }
            }
            self.config.save();
            crate::cloud::set_active_sources(&self.config.cloud_sources);
        }
        for n in notices {
            self.show_toast(n);
        }

        if scan_finished {
            self.is_scanning = false;
            self.scan_rx = None;
            crate::slog(&format!("rescan done ({} tracks)", self.scan_buffer.len()));
            self.tracks = std::mem::take(&mut self.scan_buffer);
            self.filtered_indices = (0..self.tracks.len()).collect();
            self.selected_track_idx = None;
            self.playing_track_idx = None;
            self.play_history.cursor = None;
            self.sort_tracks();
            save_library_cache_async(self.tracks.clone());
            self.home_dirty = true;
            self.schedule_analysis();
            self.schedule_musicolet_backup();
            self.try_resume_last_track();
        }
    }

    fn poll_art_thumbs(&mut self, ctx: &egui::Context) {
        let mut updated = false;
        while let Ok((path, size, rgba_opt)) = self.art_res_rx.try_recv() {
            self.art_pending.remove(&path);
            let tex = rgba_opt.map(|(w, h, rgba)| {
                let img = ColorImage::from_rgba_unmultiplied([w, h], &rgba);
                ctx.load_texture(
                    format!("art_{}_{}", path.display(), size),
                    img,
                    TextureOptions::LINEAR,
                )
            });
            if size == 0 {
                // Original-resolution cover for the expanded view: apply only
                // if it's still the current track.
                if self.album_art_path.as_ref() == Some(&path) {
                    self.album_art_full = tex;
                }
            } else if size >= 512 {
                // High-res now-playing cover: apply only if it's still the current track.
                if tex.is_some() && matches!(self.art_cache.get(&path), Some(None)) {
                    self.art_cache.remove(&path);
                }
                if self.album_art_path.as_ref() == Some(&path) {
                    self.album_art = tex;
                }
            } else {
                self.art_cache.insert(path, tex);
            }
            updated = true;
        }
        if updated {
            ctx.request_repaint();
        }
    }

    fn schedule_musicolet_backup(&mut self) {
        if self.config.directories.is_empty() {
            return;
        }
        self.musicolet_backup_dirty = true;
        self.musicolet_backup_changed_at = Instant::now();
    }

    fn poll_musicolet_backup(&mut self, ctx: &egui::Context) {
        let received = self.musicolet_backup_rx.as_ref().map(|rx| rx.try_recv());
        match received {
            Some(Ok(errors)) => {
                self.musicolet_backup_rx = None;
                for err in errors {
                    crate::slog(&format!("musicolet backup failed: {err}"));
                }
            }
            Some(Err(mpsc::TryRecvError::Empty)) => {
                ctx.request_repaint_after(Duration::from_millis(200));
                return;
            }
            Some(Err(mpsc::TryRecvError::Disconnected)) => {
                self.musicolet_backup_rx = None;
            }
            None => {}
        }
        if !self.musicolet_backup_dirty {
            return;
        }
        if self.config.directories.is_empty() {
            self.musicolet_backup_dirty = false;
            return;
        }
        if self.musicolet_backup_rx.is_some() {
            ctx.request_repaint_after(Duration::from_millis(200));
            return;
        }
        const DEBOUNCE: Duration = Duration::from_secs(2);
        let elapsed = self.musicolet_backup_changed_at.elapsed();
        if elapsed < DEBOUNCE {
            ctx.request_repaint_after(DEBOUNCE - elapsed);
            return;
        }
        let snapshot = crate::musicolet_backup::BackupSnapshot::capture(
            &self.config,
            &self.tracks,
            &self.playlists,
            &self.history,
        );
        self.musicolet_backup_dirty = false;
        let (tx, rx) = mpsc::channel();
        self.musicolet_backup_rx = Some(rx);
        std::thread::spawn(move || {
            let errors = crate::musicolet_backup::write_all(&snapshot);
            let _ = tx.send(errors);
        });
        ctx.request_repaint_after(Duration::from_millis(200));
    }

    fn poll_startup_library_load(&mut self) {
        let mut batch_added = false;
        let mut logged_batch = false;
        let mut startup_done = false;
        while let Some(msg) = self.library_load_rx.as_ref().and_then(|rx| rx.try_recv().ok()) {
            match msg {
                StartupMsg::Batch(batch) => {
                    if !logged_batch && self.tracks.is_empty() {
                        logged_batch = true;
                        crate::slog(&format!("first cache batch ({} tracks)", batch.len()));
                    }
                    self.tracks.extend(batch);
                    self.filtered_indices = (0..self.tracks.len()).collect();
                    batch_added = true;
                }
                StartupMsg::Done(playlists) => {
                    crate::slog(&format!(
                        "cache done ({} tracks), starting rescan",
                        self.tracks.len()
                    ));
                    self.library_load_rx = None;
                    self.playlists = playlists;
                    self.schedule_musicolet_backup();
                    if self.pending_startup_scan {
                        self.pending_startup_scan = false;
                        self.start_rescan();
                    } else {
                        startup_done = true;
                    }
                }
            }
        }
        if batch_added {
            self.rebuild_filter();
            self.home_dirty = true;
            self.schedule_analysis();
        }
        if startup_done {
            self.try_resume_last_track();
        }
    }

    fn try_resume_last_track(&mut self) {
        if !self.pending_resume_track {
            return;
        }
        self.pending_resume_track = false;
        let Some(path) = self.config.last_track_path.clone() else {
            return;
        };
        let Some(idx) = self.tracks.iter().position(|t| paths_equal(&t.path, &path)) else {
            return;
        };
        if self.config.resume_last_track {
            self.play_track_index(idx);
        } else {
            // Show the last track in the player bar (cover, info, lyrics) without
            // starting playback; the play button resumes it via selected_track_idx.
            self.playing_track_idx = Some(idx);
            self.selected_track_idx = Some(idx);
            let track = self.tracks[idx].clone();
            self.subtitles =
                load_subtitles_for_track(&track.path, track.embedded_lyrics.as_deref());
            self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
            self.reset_active_lyric();
        }
    }

    /// Queue audio analysis for tracks without a valid cache entry, prioritizing
    /// liked and frequently/recently played songs so taste converges quickly.
    fn schedule_analysis(&mut self) {
        let mut order: Vec<(u8, std::cmp::Reverse<u64>, usize)> = self
            .tracks
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let key = recommend::path_key(&t.path);
                let liked = self.config.liked_paths.iter().any(|p| paths_equal(p, &t.path));
                let last = self
                    .history
                    .tracks
                    .get(&key)
                    .map(|s| s.last_played_unix)
                    .unwrap_or(0);
                let prio = if liked {
                    0
                } else if last > 0 {
                    1
                } else {
                    2
                };
                (prio, std::cmp::Reverse(last), i)
            })
            .collect();
        order.sort_unstable();

        for (_, _, i) in order {
            let track = &self.tracks[i];
            let key = recommend::path_key(&track.path);
            if self.analysis.valid_for(track).is_some()
                || self.analysis_scheduled.contains(&key)
                || crate::cloud::is_cloud_path(&track.path)
                || crate::cloud::is_deferred_local_file(&track.path)
            {
                continue;
            }
            self.analysis_scheduled.insert(key);
            let _ = self.analysis_tx.send(AnalysisJob {
                path: track.path.clone(),
                modified_secs: track.modified_secs,
                file_size_bytes: track.file_size_bytes,
                genre: track.genre.clone(),
                duration_secs: track.duration_secs,
            });
        }
    }

    fn poll_analysis(&mut self, ctx: &egui::Context) {
        let mut updated = false;
        while let Ok(out) = self.analysis_rx.try_recv() {
            self.analysis.insert(out.key, out.analysis);
            updated = true;
        }
        if self.analysis.dirty && self.analysis_last_save.elapsed() >= Duration::from_secs(3) {
            self.analysis.save_if_dirty();
            self.analysis_last_save = Instant::now();
        }
        if updated {
            self.home_analysis_dirty = true;
            ctx.request_repaint();
        }
    }

    /// Accumulate listening time, credit plays after enough listening and track skips.
    fn tick_listening(&mut self) {
        let now = Instant::now();
        if !self.config.record_history {
            self.listen_last_tick = now;
            self.listen_session = ListenSession::default();
            return;
        }
        let now_unix = recommend::now_unix();
        let cur_key = match self.audio.state() {
            PlaybackState::Stopped => None,
            _ => self
                .playing_track_idx
                .and_then(|i| self.tracks.get(i))
                .map(|t| recommend::path_key(&t.path)),
        };

        if self.listen_session.key != cur_key {
            self.finalize_listen_session();
            if let Some(key) = cur_key {
                let stat = self.history.tracks.entry(key.clone()).or_default();
                stat.last_played_unix = now_unix;
                self.history.dirty = true;
                self.home_dirty = true;
                self.listen_session = ListenSession {
                    key: Some(key),
                    secs: 0.0,
                    counted: false,
                };
            }
        }

        let delta = (now - self.listen_last_tick).as_secs_f64().min(1.0);
        self.listen_last_tick = now;
        if let Some(key) = self.listen_session.key.clone() {
            if self.audio.state() == PlaybackState::Playing {
                self.listen_session.secs += delta;
                self.history.total_listened_secs += delta;
                if let Some(stat) = self.history.tracks.get_mut(&key) {
                    stat.listened_secs += delta;
                }
                self.history.dirty = true;
                if !self.listen_session.counted {
                    let dur = self.current_total_secs();
                    let threshold = if dur > 0.0 {
                        (dur * 0.5).clamp(10.0, 30.0)
                    } else {
                        30.0
                    };
                    if self.listen_session.secs >= threshold {
                        self.listen_session.counted = true;
                        self.history.total_plays += 1;
                        if let Some(stat) = self.history.tracks.get_mut(&key) {
                            stat.plays += 1;
                        }
                        self.home_dirty = true;
                        self.schedule_musicolet_backup();
                    }
                }
            }
        }

        if self.history.dirty && (now - self.listen_last_save).as_secs_f64() >= 30.0 {
            self.history.save_if_dirty();
            self.listen_last_save = now;
        }
    }

    fn finalize_listen_session(&mut self) {
        if let Some(key) = self.listen_session.key.take() {
            if !self.listen_session.counted && self.listen_session.secs < 5.0 {
                let dur = self.current_total_secs();
                if dur <= 0.0 || dur > 60.0 {
                    if let Some(stat) = self.history.tracks.get_mut(&key) {
                        stat.skipped += 1;
                    }
                    self.history.dirty = true;
                    self.home_dirty = true;
                }
            }
        }
        self.listen_session.secs = 0.0;
        self.listen_session.counted = false;
        self.history.save_if_dirty();
    }

    fn ensure_home_data(&mut self, ctx: &egui::Context) {
        const THROTTLE: Duration = Duration::from_millis(400);
        if !self.home_dirty && self.home_data.is_some() {
            if !self.home_analysis_dirty {
                return;
            }
            let elapsed = self.home_last_build.elapsed();
            if elapsed < THROTTLE {
                ctx.request_repaint_after(THROTTLE - elapsed);
                return;
            }
        }
        let data = recommend::build_home_data(
            &self.tracks,
            &self.playlists,
            &self.analysis,
            &self.history,
            &self.config.liked_paths,
            24,
            recommend::now_unix(),
        );
        self.home_data = Some(data);
        self.home_dirty = false;
        self.home_analysis_dirty = false;
        self.home_last_build = Instant::now();
    }

    fn fmt_listen_secs(&self, secs: f64) -> String {
        let s = secs.round() as u64;
        if s >= 3600 {
            self.tr("home_hour_min")
                .replace("{h}", &(s / 3600).to_string())
                .replace("{m}", &((s % 3600) / 60).to_string())
        } else if s >= 60 {
            self.tr("home_min").replace("{m}", &(s / 60).to_string())
        } else {
            self.tr("home_sec").replace("{s}", &s.to_string())
        }
    }

    fn reason_text(&self, reason: &RecReason) -> String {
        match reason {
            RecReason::Liked => self.tr("reason_liked").to_string(),
            RecReason::Artist(name) => self.tr("reason_artist").replace("{name}", name),
            RecReason::Genre(name) => self.tr("reason_genre").replace("{name}", name),
            RecReason::Mood(m) => self
                .tr("reason_mood")
                .replace("{name}", self.tr(recommend::mood_label_key(m))),
            RecReason::Similar => self.tr("reason_similar").to_string(),
            RecReason::New => self.tr("reason_new").to_string(),
        }
    }

    fn play_queued(&mut self, indices: Vec<usize>, pos: usize) {
        if let Some(&idx) = indices.get(pos).or_else(|| indices.first()) {
            self.filtered_indices = indices;
            self.play_track_index(idx);
        }
    }

    fn play_mood_mix(&mut self, mood: &str) {
        let indices: Vec<usize> = self
            .tracks
            .iter()
            .enumerate()
            .filter(|(_, t)| recommend::track_mood(t, &self.analysis) == mood)
            .map(|(i, _)| i)
            .collect();
        self.play_queued(indices, 0);
    }

    fn get_or_request_thumb(&mut self, path: &Path) -> Option<TextureHandle> {
        if let Some(entry) = self.art_cache.get(path) {
            return entry.clone();
        }
        if !self.art_pending.contains(path) {
            self.art_pending.insert(path.to_path_buf());
            let _ = self.art_req_tx.send((path.to_path_buf(), 192));
        }
        None
    }

    fn get_or_request_album_thumb(&mut self, paths: &[PathBuf]) -> Option<TextureHandle> {
        for p in paths {
            if let Some(Some(tex)) = self.art_cache.get(p) {
                return Some(tex.clone());
            }
        }
        for p in paths {
            if !matches!(self.art_cache.get(p), Some(None)) {
                return self.get_or_request_thumb(p);
            }
        }
        None
    }

    fn poll_lyrics_fetch(&mut self) {
        let mut completed: Option<LyricsFetchResult> = None;
        if let Some(ref rx) = self.lyrics_rx {
            if let Ok(res) = rx.try_recv() {
                completed = Some(res);
            }
        }
        if let Some(res) = completed {
            self.is_fetching_lyrics = false;
            self.lyrics_rx = None;
            let still_same_track = self
                .playing_track_idx
                .and_then(|i| self.tracks.get(i))
                .is_some_and(|t| t.path == res.audio_path);
            if still_same_track {
                if let Some(synced) = res.track {
                    self.subtitles = synced;
                    self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
                    self.reset_active_lyric();
                }
                self.show_toast(res.message);
            }
        }
    }

    fn trigger_online_lyrics_fetch(&mut self) {
        let Some(track) = self.playing_track_idx.and_then(|i| self.tracks.get(i)).cloned() else {
            return;
        };
        let (tx, rx) = mpsc::channel();
        self.lyrics_rx = Some(rx);
        self.is_fetching_lyrics = true;
        let lang = self.lang();
        fetch_synced_lyrics_async(
            track.path,
            track.title,
            track.artist,
            track.album,
            track.duration_secs,
            tx,
            lang,
        );
    }

    /// Toggle the lyrics view between the online/cached synced version and the
    /// lyrics embedded in the file's metadata (which the edit button then edits).
    fn toggle_embedded_lyrics(&mut self) {
        let Some(track) = self.playing_track_idx.and_then(|i| self.tracks.get(i)).cloned() else {
            return;
        };
        let showing_embedded = matches!(
            self.subtitles.source,
            SubtitleSource::EmbeddedSynced | SubtitleSource::EmbeddedUnsynced
        );
        self.subtitles = if showing_embedded {
            load_subtitles_for_track(&track.path, track.embedded_lyrics.as_deref())
        } else {
            parse_embedded_lyrics(track.embedded_lyrics.as_deref().unwrap_or(""))
        };
        self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
        self.reset_active_lyric();
    }

    fn add_directory(&mut self) {
        if let Some(folder) = crate::platform::pick_folder(self.tr("dlg_pick_folder")) {
            if !self.config.directories.contains(&folder) {
                self.config.directories.push(folder);
                self.config.save();
                self.start_rescan();
            } else {
                self.show_toast(self.tr("toast_folder_dup"));
            }
        }
    }

    fn load_manual_subtitle(&mut self) {
        if let Some(file) = crate::platform::pick_file(
            self.tr("dlg_open_lyrics"),
            self.tr("filter_lyrics"),
            &["lrc", "srt", "vtt", "txt"],
        ) {
            let lang = self.lang();
            match load_subtitle_file(&file, lang) {
                Ok(track) => {
                    let count = track.lines.len();
                    self.subtitles = track;
                    self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
                    self.reset_active_lyric();
                    self.lyrics_mode = LyricsMode::View;
                    self.show_toast(self.tr("toast_lyrics_loaded").replace("{count}", &count.to_string()));
                }
                Err(e) => {
                    self.show_toast(e);
                }
            }
        }
    }

    fn album_label<'a>(name: &'a str, lang: Lang) -> &'a str {
        if name.trim().is_empty() {
            tr(lang, "unknown_album")
        } else {
            name
        }
    }

    fn track_album_label<'a>(t: &'a Track, lang: Lang) -> &'a str {
        Self::album_label(&t.album, lang)
    }

    fn track_artist_label<'a>(t: &'a Track, lang: Lang) -> &'a str {
        if t.artist.trim().is_empty() {
            tr(lang, "unknown_artist")
        } else {
            t.artist.trim()
        }
    }

    /// Split "A, B & C" style artist tags into individual artist names.
    fn split_artists(artist: &str) -> Vec<String> {
        artist
            .split([',', '&'])
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .collect()
    }

    fn rebuild_filter(&mut self) {
        let q = self.search_query.trim();
        let mut indices: Vec<usize> = match &self.active_view {
            ActiveView::Playlist(pl_idx) => {
                if let Some(pl) = self.playlists.get(*pl_idx) {
                    pl.tracks
                        .iter()
                        .filter_map(|p| self.tracks.iter().position(|t| paths_equal(&t.path, p)))
                        .filter(|&i| q.is_empty() || self.tracks[i].matches_query(q))
                        .collect()
                } else {
                    Vec::new()
                }
            }
            ActiveView::Likes => self
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| {
                    self.config.liked_paths.iter().any(|lp| paths_equal(lp, &t.path))
                        && (q.is_empty() || t.matches_query(q))
                })
                .map(|(i, _)| i)
                .collect(),
            ActiveView::RecentAdded => {
                let now = now_unix_secs();
                let mut indices: Vec<usize> = self
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        self.recent_added_range.includes(t.effective_added_secs(), now)
                            && (q.is_empty() || t.matches_query(q))
                    })
                    .map(|(i, _)| i)
                    .collect();
                indices.sort_by(|&a, &b| {
                    let ta = &self.tracks[a];
                    let tb = &self.tracks[b];
                    tb.effective_added_secs()
                        .cmp(&ta.effective_added_secs())
                        .then_with(|| ta.title.to_lowercase().cmp(&tb.title.to_lowercase()))
                });
                indices
            }
            ActiveView::AlbumDetail(album_name, album_artist) => {
                let mut indices: Vec<usize> = self
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        t.album_identity() == (album_name.as_str(), album_artist.as_str())
                            && (q.is_empty() || t.matches_query(q))
                    })
                    .map(|(i, _)| i)
                    .collect();
                indices.sort_by_key(|&i| {
                    let t = &self.tracks[i];
                    (
                        t.disc_number.unwrap_or(1),
                        t.track_number.unwrap_or(u32::MAX),
                    )
                });
                indices
            }
            ActiveView::ArtistDetail(artist_name) => {
                let mut indices: Vec<usize> = self
                    .tracks
                    .iter()
                    .enumerate()
                    .filter(|(_, t)| {
                        Self::split_artists(Self::track_artist_label(t, self.lang()))
                            .iter()
                            .any(|a| a == artist_name.as_str())
                            && self
                                .artist_open_album
                                .as_ref()
                                .is_none_or(|(n, aa)| {
                                    t.album_identity() == (n.as_str(), aa.as_str())
                                })
                            && (q.is_empty() || t.matches_query(q))
                    })
                    .map(|(i, _)| i)
                    .collect();
                if self.artist_open_album.is_some() {
                    indices.sort_by_key(|&i| {
                    let t = &self.tracks[i];
                    (
                        t.disc_number.unwrap_or(1),
                        t.track_number.unwrap_or(u32::MAX),
                    )
                });
                }
                indices
            }
            _ => self
                .tracks
                .iter()
                .enumerate()
                .filter(|(_, t)| q.is_empty() || t.matches_query(q))
                .map(|(i, _)| i)
                .collect(),
        };

        if !q.is_empty()
            && matches!(
                self.active_view,
                ActiveView::AllSongs
                    | ActiveView::Playlist(_)
                    | ActiveView::Likes
            )
        {
            indices.sort_by_key(|&i| !self.tracks[i].matches_title_query(q));
        }
        self.filtered_indices = indices;

        self.last_search_query = self.search_query.clone();
        self.last_view_for_filter = self.active_view.clone();
    }

    fn sort_tracks(&mut self) {
        let playing_path = self
            .playing_track_idx
            .and_then(|i| self.tracks.get(i))
            .map(|t| t.path.clone());
        let selected_path = self
            .selected_track_idx
            .and_then(|i| self.tracks.get(i))
            .map(|t| t.path.clone());

        let col = self.sort_col;
        let asc = self.sort_asc;
        self.tracks.sort_by(|a, b| {
            let ord = match col {
                SortColumn::TrackNum => a.track_number.cmp(&b.track_number),
                SortColumn::Title => a.title.to_lowercase().cmp(&b.title.to_lowercase()),
                SortColumn::Artist => a
                    .artist
                    .to_lowercase()
                    .cmp(&b.artist.to_lowercase())
                    .then_with(|| a.album.to_lowercase().cmp(&b.album.to_lowercase()))
                    .then_with(|| a.track_number.cmp(&b.track_number)),
                SortColumn::Album => a
                    .album
                    .to_lowercase()
                    .cmp(&b.album.to_lowercase())
                    .then_with(|| a.track_number.cmp(&b.track_number)),
                SortColumn::Duration => a
                    .duration_secs
                    .partial_cmp(&b.duration_secs)
                    .unwrap_or(std::cmp::Ordering::Equal),
                SortColumn::Format => a.format.cmp(&b.format),
                SortColumn::Subtitle => a.has_subtitles().cmp(&b.has_subtitles()),
            };
            if asc { ord } else { ord.reverse() }
        });

        self.playing_track_idx =
            playing_path.and_then(|p| self.tracks.iter().position(|t| t.path == p));
        self.selected_track_idx =
            selected_path.and_then(|p| self.tracks.iter().position(|t| t.path == p));
        self.rebuild_filter();
    }

    fn toggle_sort(&mut self, col: SortColumn) {
        if self.sort_col == col {
            self.sort_asc = !self.sort_asc;
        } else {
            self.sort_col = col;
            self.sort_asc = true;
        }
        self.sort_tracks();
    }

    fn find_track_idx_by_path(&self, path: &Path) -> Option<usize> {
        self.tracks.iter().position(|t| t.path == path)
    }

    fn collect_paths_from_indices(&self, indices: &[usize]) -> Vec<PathBuf> {
        indices
            .iter()
            .filter_map(|&i| self.tracks.get(i).map(|t| t.path.clone()))
            .collect()
    }

    fn build_shuffle_queue_from_filtered(
        &mut self,
        anchor: Option<&Path>,
        avoid_first: Option<&Path>,
    ) {
        let paths = self.collect_paths_from_indices(&self.filtered_indices);
        self.shuffle_queue.build(paths, anchor, avoid_first);
    }

    fn ensure_shuffle_queue(&mut self) {
        if self.config.shuffle && self.shuffle_queue.is_empty() && !self.filtered_indices.is_empty()
        {
            let anchor = self
                .playing_track_idx
                .and_then(|i| self.tracks.get(i))
                .map(|t| t.path.clone());
            self.build_shuffle_queue_from_filtered(anchor.as_deref(), None);
        }
    }

    fn start_shuffled_playback(&mut self) {
        if self.filtered_indices.is_empty() {
            return;
        }
        self.config.shuffle = true;
        self.config.save();
        self.build_shuffle_queue_from_filtered(None, None);
        if let Some((pos, idx)) = self
            .shuffle_queue
            .first_candidate(|p| self.find_track_idx_by_path(p))
        {
            self.shuffle_queue.set_cursor(pos);
            self.play_track_with_history(idx, HistoryOp::Push);
        }
    }

    fn play_from_shuffle_queue(&mut self, queue_pos: usize) {
        let Some(path) = self.shuffle_queue.order.get(queue_pos).cloned() else {
            return;
        };
        if let Some(idx) = self.find_track_idx_by_path(&path) {
            self.shuffle_queue.set_cursor(queue_pos);
            self.play_track_with_history(idx, HistoryOp::Push);
        }
    }

    fn play_track_index(&mut self, idx: usize) {
        if self.config.shuffle {
            if let Some(anchor) = self.tracks.get(idx).map(|t| t.path.clone()) {
                self.build_shuffle_queue_from_filtered(Some(&anchor), None);
            }
        }
        self.play_track_with_history(idx, HistoryOp::Push);
    }

    fn play_track_with_history(&mut self, idx: usize, history_op: HistoryOp) {
        let Some(track) = self.tracks.get(idx).cloned() else {
            return;
        };

        if crate::cloud::is_cloud_path(&track.path) {
            let temp_path = crate::cloud::temp_file_for(&track.path);
            if temp_path.exists() {
                self.play_resolved_track(idx, &track, &temp_path, history_op);
                return;
            }
            let Some(parsed) = crate::cloud::parse_cloud_path(&track.path) else {
                self.show_toast(self.tr("toast_play_error").replace("{msg}", "invalid cloud path"));
                return;
            };
            let source_id = match parsed {
                crate::cloud::CloudPathRef::WebDav { source_id, .. }
                | crate::cloud::CloudPathRef::GoogleDrive { source_id, .. } => source_id,
            };
            let Some(mut source) = self
                .config
                .cloud_sources
                .iter()
                .find(|s| s.id == source_id)
                .cloned()
            else {
                self.show_toast(self.tr("cloud_source_missing"));
                return;
            };
            let (tx, rx) = mpsc::channel();
            self.cloud_dl_rx = Some(rx);
            self.cloud_dl_active = true;
            self.show_toast(
                self.tr("cloud_downloading")
                    .replace("{title}", &track.title),
            );
            let virtual_path = track.path.clone();
            let old_tok = source.access_token.clone();
            std::thread::spawn(move || {
                let res = crate::cloud::download_cloud_track_to_temp(&mut source, &virtual_path)
                    .map(|p| {
                        let tok_update = if source.access_token != old_tok
                            && !source.access_token.is_empty()
                        {
                            Some((
                                source.id.clone(),
                                source.access_token.clone(),
                                source.token_expires_at,
                            ))
                        } else {
                            None
                        };
                        (p, tok_update)
                    });
                let _ = tx.send((idx, history_op, res));
            });
            return;
        }

        let local_path = track.path.clone();
        self.play_resolved_track(idx, &track, &local_path, history_op);
    }

    fn play_resolved_track(
        &mut self,
        idx: usize,
        track: &Track,
        audio_path: &Path,
        history_op: HistoryOp,
    ) {
        self.audio.set_replaygain_db(track.replaygain_gain_db);
        match self.audio.play_file(audio_path) {
            Ok(()) => {
                self.playing_track_idx = Some(idx);
                self.selected_track_idx = Some(idx);
                match history_op {
                    HistoryOp::Push => self.play_history.push(track.path.clone()),
                    HistoryOp::Keep => {}
                }
                self.config.last_track_path = Some(track.path.clone());
                self.config.save();
                self.subtitles =
                    load_subtitles_for_track(audio_path, track.embedded_lyrics.as_deref());
                self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
                self.reset_active_lyric();
                self.lyrics_rx = None;
                self.is_fetching_lyrics = false;
                self.lyrics_mode = LyricsMode::View;

                if self.config.auto_fetch_synced_lyrics && !self.subtitles.is_synced {
                    self.trigger_online_lyrics_fetch();
                }

                // If this was a deferred OS-mounted cloud file stub, now that playback
                // materialized the single file, parse its real tags in the background.
                if track.duration_secs <= 0.0
                    && !crate::cloud::is_cloud_path(&track.path)
                    && crate::cloud::is_deferred_local_file(audio_path)
                {
                    let (tx, rx) = mpsc::channel();
                    self.meta_hydrate_rx = Some(rx);
                    let path_clone = audio_path.to_path_buf();
                    std::thread::spawn(move || {
                        let parsed = Track::from_path(&path_clone);
                        let _ = tx.send(parsed);
                    });
                }
            }
            Err(e) => {
                self.show_toast(self.tr("toast_play_error").replace("{msg}", &e));
            }
        }
    }

    fn poll_meta_hydrate(&mut self) {
        let hydrated = if let Some(ref rx) = self.meta_hydrate_rx {
            rx.try_recv().ok()
        } else {
            None
        };
        if let Some(mut parsed) = hydrated {
            self.meta_hydrate_rx = None;
            if let Some(slot) = self.tracks.iter_mut().find(|t| paths_equal(&t.path, &parsed.path)) {
                let prev_added = slot.effective_added_secs();
                if prev_added > 0 {
                    parsed.added_secs = prev_added;
                }
                *slot = parsed.clone();
                self.art_cache.remove(&parsed.path);
                self.art_pending.remove(&parsed.path);
                if self.album_art_path.as_ref() == Some(&parsed.path) && self.album_art.is_none() {
                    self.album_art_path = None;
                }
                if self.subtitles.lines.is_empty() {
                    self.subtitles =
                        load_subtitles_for_track(&parsed.path, parsed.embedded_lyrics.as_deref());
                }
                self.home_dirty = true;
                save_library_cache_async(self.tracks.clone());
            }
        }
    }

    fn poll_cloud_download(&mut self) {
        let msg = if let Some(ref rx) = self.cloud_dl_rx {
            rx.try_recv().ok()
        } else {
            None
        };
        if let Some((idx, history_op, res)) = msg {
            self.cloud_dl_rx = None;
            self.cloud_dl_active = false;
            match res {
                Ok((temp_path, tok_update)) => {
                    if let Some((sid, tok, exp)) = tok_update {
                        if let Some(src) =
                            self.config.cloud_sources.iter_mut().find(|s| s.id == sid)
                        {
                            src.access_token = tok;
                            src.token_expires_at = exp;
                        }
                        self.config.save();
                    }
                    if let Some(track) = self.tracks.get(idx).cloned() {
                        self.play_resolved_track(idx, &track, &temp_path, history_op);
                    }
                }
                Err(e) => {
                    self.show_toast(self.tr("toast_play_error").replace("{msg}", &e));
                }
            }
        }
    }

    fn poll_cloud_oauth(&mut self) {
        let msg = if let Some(ref rx) = self.cloud_oauth_rx {
            rx.try_recv().ok()
        } else {
            None
        };
        if let Some(res) = msg {
            self.cloud_oauth_rx = None;
            self.cloud_oauth_pending = false;
            match res {
                Ok(tokens) => {
                    let name = if self.cloud_draft_name.trim().is_empty() {
                        "Google Drive".to_string()
                    } else {
                        self.cloud_draft_name.trim().to_string()
                    };
                    let src = CloudSourceConfig {
                        id: crate::cloud::generate_source_id(),
                        name,
                        kind: CloudSourceKind::GoogleDrive,
                        url: String::new(),
                        username: String::new(),
                        password: String::new(),
                        client_id: self.cloud_draft_client_id.trim().to_string(),
                        client_secret: self.cloud_draft_client_secret.trim().to_string(),
                        folder_id: self.cloud_draft_folder_id.trim().to_string(),
                        refresh_token: tokens.refresh_token.unwrap_or_default(),
                        access_token: tokens.access_token,
                        token_expires_at: tokens.expires_at,
                    };
                    self.config.cloud_sources.push(src);
                    self.config.save();
                    self.show_add_cloud_modal = false;
                    self.show_toast(self.tr("cloud_added"));
                    self.start_rescan();
                }
                Err(e) => {
                    self.show_toast(e);
                }
            }
        }
    }

    fn play_next(&mut self, auto_advance: bool) {
        if self.filtered_indices.is_empty()
            && !(self.config.shuffle && !self.shuffle_queue.is_empty())
        {
            return;
        }
        if auto_advance && self.config.repeat_mode == RepeatMode::One {
            if let Some(idx) = self.playing_track_idx {
                self.play_track_with_history(idx, HistoryOp::Keep);
                return;
            }
        }
        if self.config.shuffle {
            self.ensure_shuffle_queue();
            if let Some((next_pos, idx)) = self
                .shuffle_queue
                .next_candidate(|p| self.find_track_idx_by_path(p))
            {
                self.shuffle_queue.set_cursor(next_pos);
                self.play_track_with_history(idx, HistoryOp::Push);
                return;
            }
            if self.config.repeat_mode == RepeatMode::All {
                let pool = if !self.shuffle_queue.is_empty() {
                    self.shuffle_queue.order.clone()
                } else {
                    self.collect_paths_from_indices(&self.filtered_indices)
                };
                let current_path = self
                    .playing_track_idx
                    .and_then(|i| self.tracks.get(i))
                    .map(|t| t.path.clone());
                self.shuffle_queue.build(pool, None, current_path.as_deref());
                if let Some((pos, idx)) = self
                    .shuffle_queue
                    .first_candidate(|p| self.find_track_idx_by_path(p))
                {
                    self.shuffle_queue.set_cursor(pos);
                    self.play_track_with_history(idx, HistoryOp::Push);
                } else {
                    self.audio.stop();
                }
            } else {
                self.audio.stop();
            }
            return;
        }
        let current_pos = self
            .playing_track_idx
            .and_then(|pi| self.filtered_indices.iter().position(|&i| i == pi));

        match current_pos {
            Some(pos) if pos + 1 < self.filtered_indices.len() => {
                self.play_track_index(self.filtered_indices[pos + 1]);
            }
            Some(_) => {
                if self.config.repeat_mode == RepeatMode::All || !auto_advance {
                    self.play_track_index(self.filtered_indices[0]);
                } else {
                    self.audio.stop();
                }
            }
            None => self.play_track_index(self.filtered_indices[0]),
        }
    }

    #[cfg(target_os = "windows")]
    fn poll_media_keys(&mut self) {
        use std::sync::atomic::Ordering;
        match MEDIA_CMD.swap(0, Ordering::Relaxed) {
            1 => self.toggle_play_pause_or_start(),
            2 => self.play_next(false),
            3 => self.play_prev(),
            4 => {
                self.audio.stop();
            }
            _ => {}
        }
    }

    #[cfg(not(target_os = "windows"))]
    fn poll_media_keys(&mut self) {}

    fn play_prev(&mut self) {
        if self.filtered_indices.is_empty()
            && !(self.config.shuffle && !self.shuffle_queue.is_empty())
        {
            return;
        }
        if self.audio.position_secs() > 3.0 {
            if let Some(idx) = self.playing_track_idx {
                if self.audio.seek(0.0).is_err() {
                    self.play_track_with_history(idx, HistoryOp::Keep);
                }
                return;
            }
        }
        if self.config.shuffle {
            self.ensure_shuffle_queue();
            if let Some((prev_pos, idx)) = self
                .shuffle_queue
                .prev_candidate(|p| self.find_track_idx_by_path(p))
            {
                self.shuffle_queue.set_cursor(prev_pos);
                self.play_track_with_history(idx, HistoryOp::Push);
                return;
            }
            if let Some(idx) = self.playing_track_idx {
                if self.audio.seek(0.0).is_err() {
                    self.play_track_with_history(idx, HistoryOp::Keep);
                }
            }
            return;
        }
        let current_pos = self
            .playing_track_idx
            .and_then(|pi| self.filtered_indices.iter().position(|&i| i == pi));
        let prev_idx = match current_pos {
            Some(pos) if pos > 0 => self.filtered_indices[pos - 1],
            _ => *self.filtered_indices.last().unwrap(),
        };
        self.play_track_index(prev_idx);
    }

    fn toggle_play_pause_or_start(&mut self) {
        match self.audio.state() {
            PlaybackState::Playing | PlaybackState::Paused => self.audio.toggle_play_pause(),
            PlaybackState::Stopped => {
                if let Some(idx) = self.selected_track_idx {
                    self.play_track_index(idx);
                } else if self.config.shuffle {
                    self.start_shuffled_playback();
                } else if let Some(idx) = self.filtered_indices.first().copied() {
                    self.play_track_index(idx);
                }
            }
        }
    }

    fn current_total_secs(&self) -> f64 {
        let meta_dur = self
            .playing_track_idx
            .and_then(|i| self.tracks.get(i))
            .map(|t| t.duration_secs)
            .unwrap_or(0.0);
        if meta_dur > 0.0 {
            meta_dur
        } else {
            self.audio.duration_secs().unwrap_or(0.0)
        }
    }

    fn current_position_secs(&self) -> f64 {
        let pos = if self.is_seeking {
            self.seek_preview_secs
        } else {
            self.audio.position_secs()
        };
        let total = self.current_total_secs();
        if total > 0.0 {
            pos.clamp(0.0, total)
        } else {
            pos.max(0.0)
        }
    }

    fn sync_album_art(&mut self) {
        let current_path = self
            .playing_track_idx
            .and_then(|i| self.tracks.get(i))
            .map(|t| t.path.clone());
        if current_path != self.album_art_path {
            self.album_art_path = current_path.clone();
            self.album_art = None;
            self.album_art_full = None;
            self.album_art_full_path = None;
            // Load off the UI thread with high priority so the now-playing cover
            // never waits behind dozens of queued cloud thumbnail requests.
            if let Some(path) = current_path {
                let rtx = self.art_res_tx.clone();
                std::thread::spawn(move || {
                    let rgba = load_playing_album_art_rgba(&path, 512);
                    let _ = rtx.send((path, 512, rgba));
                });
            }
        }
        // The expanded view shows original-resolution art; request it lazily
        // (marked by album_art_full_path so a track without art isn't retried
        // every frame) so normal playback keeps using the 512px cover.
        if self.now_playing_expanded {
            if let Some(ref path) = self.album_art_path {
                if self.album_art_full_path.as_ref() != Some(path) {
                    self.album_art_full_path = Some(path.clone());
                    let rtx = self.art_res_tx.clone();
                    let path_clone = path.clone();
                    std::thread::spawn(move || {
                        let rgba = load_playing_album_art_rgba(&path_clone, 0);
                        let _ = rtx.send((path_clone, 0, rgba));
                    });
                }
            }
        }
    }

    fn stamp_tap_sync_at(&mut self, idx: usize) {
        if idx >= self.tap_sync_lines.len() {
            return;
        }
        let pos = self.current_position_secs();
        self.tap_sync_lines[idx].0 = Some(pos);
        self.tap_sync_cursor = (idx + 1).min(self.tap_sync_lines.len().saturating_sub(1));
    }

    fn enter_lyrics_edit_mode(&mut self) {
        self.lyrics_editor_text = self.subtitles.to_editable_text();
        self.lyrics_mode = LyricsMode::Edit;
        self.show_lyrics_settings = false;
    }

    fn enter_tap_sync_mode(&mut self, source_lines: Option<&[SubtitleLine]>) {
        let lines = source_lines.unwrap_or(&self.subtitles.lines);
        self.tap_sync_lines = lines
            .iter()
            .filter(|l| !l.text.trim().is_empty())
            .map(|l| {
                let ts = if self.subtitles.is_synced && source_lines.is_none() {
                    l.start_secs
                } else {
                    None
                };
                (ts, l.text.clone())
            })
            .collect();
        self.tap_sync_cursor = 0;
        self.last_tap_sync_cursor = usize::MAX;
        self.lyrics_mode = LyricsMode::TapSync;
        self.show_lyrics_settings = false;
    }

    fn save_lyrics_to_metadata(&mut self, mut track_sub: SubtitleTrack) -> bool {
        let Some(idx) = self.playing_track_idx else {
            self.show_toast(self.tr("toast_no_track"));
            return false;
        };
        let Some(audio_path) = self.tracks.get(idx).map(|t| t.path.clone()) else {
            self.show_toast(self.tr("toast_track_missing"));
            return false;
        };

        let text = track_sub.to_lrc_string();
        let prev_state = self.audio.state();
        let prev_pos = self.audio.position_secs();
        if prev_state != PlaybackState::Stopped {
            self.audio.stop();
        }

        let res = save_embedded_lyrics(&audio_path, &text, self.lang());
        if prev_state != PlaybackState::Stopped {
            if self.audio.play_file(&audio_path).is_ok() {
                if prev_pos > 0.2 {
                    let _ = self.audio.seek(prev_pos);
                }
                if prev_state == PlaybackState::Paused {
                    self.audio.pause();
                }
            }
        }

        match res {
            Ok(mut updated_track) => {
                let cache_path = lrc_cache_file_for(&audio_path);
                let _ = std::fs::remove_file(cache_path);

                if idx < self.tracks.len() {
                    let prev_added = self.tracks[idx].effective_added_secs();
                    if prev_added > 0 {
                        updated_track.added_secs = prev_added;
                    }
                    self.tracks[idx] = updated_track.clone();
                }
                if self.editing_meta_path.as_ref() == Some(&audio_path) && !self.is_editing_meta {
                    self.meta_draft = EditableMetadata::from_track(&updated_track);
                }
                self.rebuild_filter();
                save_library_cache_async(self.tracks.clone());

                track_sub.source = if track_sub.is_synced {
                    SubtitleSource::EmbeddedSynced
                } else {
                    SubtitleSource::EmbeddedUnsynced
                };
                self.subtitles = track_sub;
                self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
                self.reset_active_lyric();
                self.show_toast(self.tr("toast_lyrics_saved_meta"));
                true
            }
            Err(e) => {
                self.show_toast(e);
                false
            }
        }
    }

    fn save_tap_sync_result(&mut self, to_metadata: bool) {
        // Unstamped lines are kept as plain lyric lines (saved verbatim, in
        // their original position) instead of blocking the save. Lines are
        // never reordered by timestamp.
        let lines: Vec<SubtitleLine> = self
            .tap_sync_lines
            .iter()
            .map(|(ts_opt, txt)| SubtitleLine {
                start_secs: *ts_opt,
                end_secs: None,
                text: txt.clone(),
            })
            .collect();
        if !lines.iter().any(|l| l.start_secs.is_some()) {
            self.show_toast(self.tr("toast_need_timing"));
            return;
        }
        let mut track_sub = SubtitleTrack {
            lines,
            is_synced: true,
            source: SubtitleSource::None,
            file_offset_ms: 0,
        };
        if to_metadata {
            if self.save_lyrics_to_metadata(track_sub) {
                self.lyrics_mode = LyricsMode::View;
            }
            return;
        }
        if let Some(idx) = self.playing_track_idx {
            if let Some(audio_path) = self.tracks.get(idx).map(|t| t.path.clone()) {
                match save_lrc_sidecar(&audio_path, &track_sub, self.lang()) {
                    Ok(saved) => {
                        track_sub.source = SubtitleSource::SidecarFile(saved);
                        self.tracks[idx].has_sidecar_subtitle = true;
                        save_library_cache_async(self.tracks.clone());
                        self.show_toast(self.tr("toast_lrc_saved"));
                    }
                    Err(e) => {
                        self.show_toast(e);
                        return;
                    }
                }
            }
        }
        self.subtitles = track_sub;
        self.subtitle_offset_ms = self.config.lyrics_sync_offset_ms;
        self.reset_active_lyric();
        self.lyrics_mode = LyricsMode::View;
    }

    fn handle_shortcuts(&mut self, ctx: &egui::Context) {
        if ctx.input(|i| (i.modifiers.command || i.modifiers.ctrl) && i.key_pressed(Key::F)) {
            self.focus_search_requested = true;
        }
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            if self.show_settings {
                self.show_settings = false;
            } else if self.show_add_cloud_modal {
                self.show_add_cloud_modal = false;
            } else if self.show_new_playlist_modal {
                self.show_new_playlist_modal = false;
                self.pending_playlist_track = None;
            } else if self.confirm_dup_pl.is_some() {
                self.confirm_dup_pl = None;
                self.pending_playlist_track = None;
            } else if self.show_search_help {
                self.show_search_help = false;
            } else if self.now_playing_expanded {
                self.now_playing_expanded = false;
            }
        }
        if ctx.wants_keyboard_input() {
            return;
        }
        if self.lyrics_mode == LyricsMode::TapSync && ctx.input(|i| i.key_pressed(Key::Enter)) {
            let cur = self.tap_sync_cursor;
            self.stamp_tap_sync_at(cur);
        }
        if ctx.input(|i| i.key_pressed(Key::Space)) {
            self.toggle_play_pause_or_start();
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowRight)) {
            let step = self.config.seek_step_secs.max(1.0);
            let _ = self.audio.seek((self.audio.position_secs() + step).max(0.0));
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowLeft)) {
            let step = self.config.seek_step_secs.max(1.0);
            let _ = self.audio.seek((self.audio.position_secs() - step).max(0.0));
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowUp)) {
            let v = (self.audio.volume() + 0.05).min(1.0);
            self.audio.set_volume(v);
            self.config.volume = v;
        }
        if ctx.input(|i| i.key_pressed(Key::ArrowDown)) {
            let v = (self.audio.volume() - 0.05).max(0.0);
            self.audio.set_volume(v);
            self.config.volume = v;
        }
    }

    #[cfg(target_os = "macos")]
    fn handle_window_resize_edges(&self, _ctx: &egui::Context) {}

    #[cfg(not(target_os = "macos"))]
    fn handle_window_resize_edges(&self, ctx: &egui::Context) {
        if ctx.input(|i| i.viewport().maximized.unwrap_or(false)) {
            return;
        }
        let screen = ctx.screen_rect();
        let edge = 6.0;
        if let Some(pos) = ctx.input(|i| i.pointer.hover_pos()) {
            let left = pos.x <= screen.left() + edge;
            let right = pos.x >= screen.right() - edge;
            let top = pos.y <= screen.top() + edge;
            let bottom = pos.y >= screen.bottom() - edge;

            let dir = match (left, right, top, bottom) {
                (true, _, true, _) => Some(ResizeDirection::NorthWest),
                (_, true, true, _) => Some(ResizeDirection::NorthEast),
                (true, _, _, true) => Some(ResizeDirection::SouthWest),
                (_, true, _, true) => Some(ResizeDirection::SouthEast),
                (true, _, _, _) => Some(ResizeDirection::West),
                (_, true, _, _) => Some(ResizeDirection::East),
                (_, _, true, _) => Some(ResizeDirection::North),
                (_, _, _, true) => Some(ResizeDirection::South),
                _ => None,
            };

            if let Some(d) = dir {
                let cursor = match d {
                    ResizeDirection::North | ResizeDirection::South => egui::CursorIcon::ResizeVertical,
                    ResizeDirection::East | ResizeDirection::West => egui::CursorIcon::ResizeHorizontal,
                    ResizeDirection::NorthWest | ResizeDirection::SouthEast => egui::CursorIcon::ResizeNwSe,
                    ResizeDirection::NorthEast | ResizeDirection::SouthWest => egui::CursorIcon::ResizeNeSw,
                };
                ctx.set_cursor_icon(cursor);
                if ctx.input(|i| i.pointer.primary_pressed()) {
                    ctx.send_viewport_cmd(ViewportCommand::BeginResize(d));
                }
            }
        }
    }

    /// Titlebar with Brand on Left, Centered Search Bar, Utility Icons + Standard Windows Controls on Right.
    /// Adapts smoothly to Desktop, Compact, and Mobile viewport widths.
    fn draw_titlebar(&mut self, ctx: &egui::Context, ui: &mut Ui, bar_rect: Rect, layout_mode: LayoutMode) {
        let theme = self.theme;
        let is_mobile_os = crate::platform::is_mobile();
        let is_maximized = ctx.input(|i| i.viewport().maximized.unwrap_or(false));
        let bar_h = bar_rect.height();
        let bar_resp = if is_mobile_os {
            None
        } else {
            Some(ui.interact(bar_rect, Id::new("titlebar_drag_area"), Sense::click_and_drag()))
        };

        ui.painter().rect_filled(bar_rect, CornerRadius::ZERO, theme.bg_shell);

        // 1. Rightmost: Standard Windows 11 Caption Controls; omitted on macOS and mobile OSes
        let caption_left = if cfg!(target_os = "macos") || is_mobile_os {
            bar_rect.right() - 12.0
        } else {
            let btn_w = if layout_mode == LayoutMode::Mobile { 36.0 } else { 46.0 };
            let caption_w = btn_w * 3.0;
            let caption_rect = Rect::from_min_max(
                Pos2::new(bar_rect.right() - caption_w, bar_rect.top()),
                bar_rect.max,
            );
            let mut cap_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(caption_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            cap_ui.spacing_mut().item_spacing = Vec2::ZERO;
            let (min_c, max_c, close_c) =
                ui_kit::windows_caption_controls(&mut cap_ui, theme, is_maximized, 0, bar_h);
            if min_c {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
            if max_c {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
            }
            if close_c {
                self.config.save();
                ctx.send_viewport_cmd(ViewportCommand::Close);
            }
            caption_rect.left() - 6.0
        };

        // 2. Left Brand Zone + Panel / Drawer Toggles
        let left_inset = if cfg!(target_os = "macos") {
            84.0
        } else if layout_mode == LayoutMode::Mobile {
            10.0
        } else {
            16.0
        };
        let left_zone_w = match layout_mode {
            LayoutMode::Desktop => 192.0,
            LayoutMode::Compact => 98.0,
            LayoutMode::Mobile => 34.0,
        };
        let left_rect = Rect::from_min_max(
            Pos2::new(bar_rect.left() + left_inset, bar_rect.top()),
            Pos2::new(bar_rect.left() + left_inset + left_zone_w, bar_rect.bottom()),
        );
        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        left_ui.spacing_mut().item_spacing.x = 8.0;

        match layout_mode {
            LayoutMode::Desktop => {
                let (logo_rect, _) = left_ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                left_ui
                    .painter()
                    .rect_filled(logo_rect, CornerRadius::same(6), theme.accent);
                ui_kit::paint_icon(
                    left_ui.painter(),
                    logo_rect.center(),
                    12.0,
                    Icon::MusicNote,
                    Color32::WHITE,
                );
                left_ui.label(
                    egui::RichText::new("Rust Music")
                        .size(14.0)
                        .strong()
                        .color(theme.text_primary),
                );
                if ui_kit::icon_button(
                    &mut left_ui,
                    theme,
                    Icon::LeftPanel,
                    self.config.show_sidebar_panel,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_left_panel"))
                .clicked()
                {
                    self.config.show_sidebar_panel = !self.config.show_sidebar_panel;
                    self.config.save();
                    crate::cloud::set_active_sources(&self.config.cloud_sources);
                }
                if ui_kit::icon_button(
                    &mut left_ui,
                    theme,
                    Icon::RightPanel,
                    self.config.show_subtitle_panel,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_right_panel"))
                .clicked()
                {
                    self.config.show_subtitle_panel = !self.config.show_subtitle_panel;
                    self.config.save();
                    crate::cloud::set_active_sources(&self.config.cloud_sources);
                }
            }
            LayoutMode::Compact => {
                let (logo_rect, _) = left_ui.allocate_exact_size(Vec2::splat(22.0), Sense::hover());
                left_ui
                    .painter()
                    .rect_filled(logo_rect, CornerRadius::same(6), theme.accent);
                ui_kit::paint_icon(
                    left_ui.painter(),
                    logo_rect.center(),
                    12.0,
                    Icon::MusicNote,
                    Color32::WHITE,
                );
                if ui_kit::icon_button(
                    &mut left_ui,
                    theme,
                    Icon::LeftPanel,
                    self.mobile_drawer_open,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_left_panel"))
                .clicked()
                {
                    self.mobile_drawer_open = !self.mobile_drawer_open;
                }
                if ui_kit::icon_button(
                    &mut left_ui,
                    theme,
                    Icon::RightPanel,
                    self.config.show_subtitle_panel,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_right_panel"))
                .clicked()
                {
                    self.config.show_subtitle_panel = !self.config.show_subtitle_panel;
                    self.config.save();
                    crate::cloud::set_active_sources(&self.config.cloud_sources);
                }
            }
            LayoutMode::Mobile => {
                if ui_kit::icon_button(
                    &mut left_ui,
                    theme,
                    Icon::LeftPanel,
                    self.mobile_drawer_open,
                    32.0,
                    16.0,
                )
                .on_hover_text(self.tr("tip_left_panel"))
                .clicked()
                {
                    self.mobile_drawer_open = !self.mobile_drawer_open;
                }
            }
        }

        // 3. Mobile right-side quick Settings button (sits left of caption controls if any)
        let search_right_limit = if layout_mode == LayoutMode::Mobile {
            let settings_rect = Rect::from_min_max(
                Pos2::new(caption_left - 34.0, bar_rect.top()),
                Pos2::new(caption_left, bar_rect.bottom()),
            );
            let mut set_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(settings_rect)
                    .layout(Layout::right_to_left(Align::Center)),
            );
            if ui_kit::icon_button(
                &mut set_ui,
                theme,
                Icon::Settings,
                self.show_settings,
                32.0,
                15.0,
            )
            .on_hover_text(self.tr("settings_title"))
            .clicked()
            {
                self.show_settings = !self.show_settings;
            }
            settings_rect.left() - 6.0
        } else {
            caption_left
        };

        // 4. Search Box (centered on Desktop/Compact, full remaining width on Mobile)
        let search_id = Id::new("music_search_input");
        let is_focused = ctx.memory(|m| m.has_focus(search_id));
        let (search_left, search_w) = if layout_mode == LayoutMode::Mobile {
            let sl = left_rect.right() + 6.0;
            let sw = (search_right_limit - sl).max(96.0);
            (sl, sw)
        } else {
            let max_avail = (search_right_limit - left_rect.right() - 24.0).max(140.0);
            let sw = (bar_rect.width() * 0.36).clamp(180.0, 430.0).min(max_avail);
            let sl = (bar_rect.center().x - sw * 0.5).clamp(
                left_rect.right() + 10.0,
                (search_right_limit - sw - 10.0).max(left_rect.right() + 10.0),
            );
            (sl, sw)
        };
        let search_rect = Rect::from_center_size(
            Pos2::new(search_left + search_w * 0.5, bar_rect.center().y),
            Vec2::new(search_w, 30.0),
        );

        let search_hint = self.tr("search_hint");
        let mut search_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(search_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let search_frame = egui::Frame::NONE
            .fill(if is_focused { theme.bg_elevated } else { theme.bg_input })
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(10, 5));
        search_frame.show(&mut search_ui, |ui| {
            ui.set_min_width((search_w - 20.0).max(40.0));
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                ui_kit::paint_icon(
                    ui.painter(),
                    ic_r.center(),
                    13.0,
                    Icon::Search,
                    if is_focused { theme.accent_text } else { theme.text_muted },
                );

                let edit = TextEdit::singleline(&mut self.search_query)
                    .id(search_id)
                    .frame(false)
                    .desired_width((search_w - 64.0).max(40.0))
                    .hint_text(search_hint);
                let r = ui.add(edit);
                if self.focus_search_requested {
                    r.request_focus();
                    self.focus_search_requested = false;
                }

                if !self.search_query.is_empty() {
                    if ui_kit::icon_button(ui, theme, Icon::Close, false, 20.0, 10.0).clicked() {
                        self.search_query.clear();
                    }
                } else if layout_mode != LayoutMode::Mobile
                    && ui_kit::icon_button(
                        ui,
                        theme,
                        Icon::Help,
                        self.show_search_help,
                        20.0,
                        12.0,
                    )
                    .on_hover_text(self.tr("tip_search_help"))
                    .clicked()
                {
                    self.show_search_help = !self.show_search_help;
                }
            });
        });

        if let Some(bar_resp) = bar_resp {
            if bar_resp.double_clicked() {
                ctx.send_viewport_cmd(ViewportCommand::Maximized(!is_maximized));
            } else if bar_resp.drag_started() {
                ctx.send_viewport_cmd(ViewportCommand::StartDrag);
            }
        }

        if self.search_query != self.last_search_query
            || self.active_view != self.last_view_for_filter
        {
            self.rebuild_filter();
        }
    }

    /// Spacious Sidebar with Library Tabs, Likes, WMP Playlists & Management
    fn draw_sidebar(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let recent_now = now_unix_secs();
        let recent_count = self
            .tracks
            .iter()
            .filter(|t| {
                self.recent_added_range
                    .includes(t.effective_added_secs(), recent_now)
            })
            .count();
        let liked_count = self.config.liked_paths.len();
        let album_count = self
            .tracks
            .iter()
            .map(|t| t.album_identity())
            .collect::<std::collections::HashSet<_>>()
            .len();
        let artist_count = self
            .tracks
            .iter()
            .flat_map(|t| Self::split_artists(Self::track_artist_label(t, self.lang())))
            .collect::<std::collections::HashSet<_>>()
            .len();
        let total_rect = ui.available_rect_before_wrap();
        let inner = total_rect.shrink2(Vec2::new(10.0, 6.0));
        // Reserve just the bottom action row (10px spacer + 28px buttons, plus
        // the 4px progress bar and its 8px spacing while scanning) so the nav
        // list ends 4px above the Rescan/Settings buttons.
        let bottom_h = if self.is_scanning { 54.0 } else { 42.0 };
        let nav_rect = Rect::from_min_max(
            inner.min,
            Pos2::new(inner.right(), (inner.bottom() - bottom_h).max(inner.top() + 120.0)),
        );
        let bot_rect = Rect::from_min_max(
            Pos2::new(inner.left(), nav_rect.bottom() + 2.0),
            inner.max,
        );

        let mut nav_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(nav_rect)
                .layout(Layout::top_down(Align::Min)),
        );
        // Extend the clip right by the sidebar's 10px margin so the nav scroll
        // bar can live there instead of over the list.
        nav_ui.set_clip_rect(Rect::from_min_max(
            nav_rect.min,
            Pos2::new(total_rect.right(), nav_rect.bottom()),
        ));
        nav_ui.spacing_mut().item_spacing = Vec2::new(8.0, 3.0);

        let mut band = Self::band_ui(&mut nav_ui, 10.0);
        let nav_out = ScrollArea::vertical()
            .id_salt("sidebar_nav_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(&mut band, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 3.0);

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::Home,
                    self.tr("nav_home"),
                    None,
                    self.active_view == ActiveView::Home,
                )
                .clicked()
                {
                    self.active_view = ActiveView::Home;
                    self.rebuild_filter();
                }

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::MusicNote,
                    self.tr("nav_all"),
                    Some(self.tracks.len().to_string()),
                    self.active_view == ActiveView::AllSongs,
                )
                .clicked()
                {
                    self.active_view = ActiveView::AllSongs;
                    self.rebuild_filter();
                }

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::Album,
                    self.tr("nav_albums"),
                    Some(album_count.to_string()),
                    self.active_view == ActiveView::Albums
                        || (matches!(self.active_view, ActiveView::AlbumDetail(..))
                            && !self.album_detail_from_recent),
                )
                .clicked()
                {
                    self.album_detail_from_recent = false;
                    self.active_view = ActiveView::Albums;
                    self.rebuild_filter();
                }

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::Artist,
                    self.tr("nav_artists"),
                    Some(artist_count.to_string()),
                    matches!(self.active_view, ActiveView::Artists | ActiveView::ArtistDetail(_)),
                )
                .clicked()
                {
                    self.active_view = ActiveView::Artists;
                    self.rebuild_filter();
                }

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::Heart,
                    self.tr("nav_likes"),
                    Some(liked_count.to_string()),
                    self.active_view == ActiveView::Likes,
                )
                .clicked()
                {
                    self.active_view = ActiveView::Likes;
                    self.rebuild_filter();
                }

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::Clock,
                    self.tr("nav_recent_added"),
                    Some(recent_count.to_string()),
                    self.active_view == ActiveView::RecentAdded
                        || (matches!(self.active_view, ActiveView::AlbumDetail(..))
                            && self.album_detail_from_recent),
                )
                .clicked()
                {
                    self.active_view = ActiveView::RecentAdded;
                    self.rebuild_filter();
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(self.tr("nav_playlists"))
                            .size(11.0)
                            .strong()
                            .color(theme.text_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ui_kit::icon_button(ui, theme, Icon::Plus, false, 22.0, 11.0)
                            .on_hover_text(self.tr("tip_pl_new"))
                            .clicked()
                        {
                            self.new_playlist_name.clear();
                            self.pending_playlist_track = None;
                            self.show_new_playlist_modal = true;
                        }
                        if ui_kit::icon_button(ui, theme, Icon::Folder, false, 22.0, 11.0)
                            .on_hover_text(self.tr("tip_pl_import"))
                            .clicked()
                        {
                            self.import_playlist_file();
                        }
                    });
                });
                ui.add_space(2.0);

                if self.playlists.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new(self.tr("pl_empty"))
                                .size(11.5)
                                .color(theme.text_muted),
                        );
                    });
                } else {
                    for idx in 0..self.playlists.len() {
                        let name = self.playlists[idx].name.clone();
                        let count = self.playlists[idx].tracks.len();
                        if ui_kit::sidebar_nav_item(
                            ui,
                            theme,
                            Icon::Playlist,
                            &name,
                            Some(count.to_string()),
                            self.active_view == ActiveView::Playlist(idx),
                        )
                        .clicked()
                        {
                            self.active_view = ActiveView::Playlist(idx);
                            self.rebuild_filter();
                        }
                    }
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(self.tr("nav_manage"))
                            .size(11.0)
                            .strong()
                            .color(theme.text_muted),
                    );
                });
                ui.add_space(2.0);

                if ui_kit::sidebar_nav_item(
                    ui,
                    theme,
                    Icon::Folder,
                    self.tr("nav_folders"),
                    Some(self.config.directories.len().to_string()),
                    self.active_view == ActiveView::Directories,
                )
                .clicked()
                {
                    self.active_view = ActiveView::Directories;
                }
            });
        // The sidebar sits directly on the window shell background.
        self.paint_scroll_fades(&nav_ui, &nav_out, theme.bg_shell, 0.0, 0.0);

        // Bottom quiet utility actions
        let mut bot_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(bot_rect)
                .layout(Layout::bottom_up(Align::Min)),
        );
        bot_ui.set_clip_rect(bot_rect);
        bot_ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);

        // bottom_up stacks from the bottom edge: the leading spacer lifts the
        // button row off the clip edge so it never renders half-cut.
        bot_ui.add_space(10.0);

        if self.is_scanning {
            let (scanned, total) = self.scan_progress;
            let frac = if total > 0 {
                (scanned as f32 / total as f32).clamp(0.0, 1.0)
            } else {
                0.0
            };
            let bar_w = bot_ui.available_width();
            ui_kit::progress_bar(&mut bot_ui, theme, frac, bar_w);
        }

        bot_ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 8.0;
            if ui_kit::button(
                ui,
                theme,
                self.tr("btn_rescan"),
                Some(Icon::Refresh),
                ButtonVariant::Ghost,
                28.0,
            )
            .on_hover_text(self.tr("tip_rescan"))
            .clicked()
            {
                self.start_rescan();
            }
            if ui_kit::button(
                ui,
                theme,
                self.tr("btn_settings"),
                Some(Icon::Settings),
                ButtonVariant::Ghost,
                28.0,
            )
            .clicked()
            {
                self.show_settings = true;
            }
        });
    }

    /// Elevated borderless rounded content surface
    fn draw_content_pane(&mut self, ui: &mut Ui, card: Rect) {
        let theme = self.theme;
        ui.painter()
            .rect_filled(card, CornerRadius::same(12), theme.bg_surface);

        // Full card height so scroll fades land on the card edge; narrower inset
        // on compact/mobile viewports to maximize content width.
        let side_inset = if card.width() < 520.0 { 12.0 } else { 20.0 };
        let inner = card.shrink2(Vec2::new(side_inset, 0.0));
        let mut content_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        content_ui.set_clip_rect(card);
        content_ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);

        match self.active_view.clone() {
            ActiveView::Home => {
                self.draw_home_view(&mut content_ui);
            }
            ActiveView::AllSongs => {
                self.draw_collection_songs(&mut content_ui, self.tr("nav_all"), None, None);
            }
            ActiveView::Likes => {
                self.draw_collection_songs(
                    &mut content_ui,
                    self.tr("nav_likes"),
                    Some(self.tr("likes_autosync")),
                    None,
                );
            }
            ActiveView::RecentAdded => {
                self.draw_recent_added_view(&mut content_ui);
            }
            ActiveView::Playlist(pl_idx) => {
                self.draw_playlist_view(&mut content_ui, pl_idx);
            }
            ActiveView::Albums => self.draw_albums_view(&mut content_ui),
            ActiveView::AlbumDetail(album_name, _) => {
                self.draw_album_detail_view(&mut content_ui, &album_name);
            }
            ActiveView::Artists => self.draw_artists_view(&mut content_ui),
            ActiveView::ArtistDetail(artist_name) => {
                self.draw_artist_detail_view(&mut content_ui, &artist_name);
            }
            ActiveView::Directories => self.draw_directories_view(&mut content_ui),
        }

        // Re-carve the rounded corners over full-bleed scroll content: paint only
        // the crescent (corner square minus quarter disc) with the window fill,
        // leaving content inside the arc untouched.
        let r = 12.0;
        for (cx, cy, sx, sy) in [
            (card.left(), card.top(), 1.0_f32, 1.0_f32),
            (card.right(), card.top(), -1.0, 1.0),
            (card.left(), card.bottom(), 1.0, -1.0),
            (card.right(), card.bottom(), -1.0, -1.0),
        ] {
            let center = Pos2::new(cx + sx * r, cy + sy * r);
            let a0 = if sy > 0.0 {
                -std::f32::consts::FRAC_PI_2
            } else {
                std::f32::consts::FRAC_PI_2
            };
            let da = if sx * sy > 0.0 {
                -std::f32::consts::FRAC_PI_2
            } else {
                std::f32::consts::FRAC_PI_2
            };
            let seg = 12;
            let mut mesh = egui::epaint::Mesh::default();
            mesh.vertices.push(egui::epaint::Vertex {
                pos: Pos2::new(cx, cy),
                uv: Pos2::ZERO,
                color: theme.bg_shell,
            });
            for i in 0..=seg {
                let a = a0 + da * (i as f32 / seg as f32);
                mesh.vertices.push(egui::epaint::Vertex {
                    pos: center + r * Vec2::new(a.cos(), a.sin()),
                    uv: Pos2::ZERO,
                    color: theme.bg_shell,
                });
            }
            for i in 1..=seg {
                mesh.indices.extend_from_slice(&[0, i, i + 1]);
            }
            ui.painter().add(egui::epaint::Shape::mesh(mesh));
        }
    }

    /// Wrap `ui` in a child ui extended `band` px to the right, so a ScrollArea
    /// shown in it keeps its scroll bar inside the panel's right margin instead
    /// of floating over the content. Sets `floating_allocated_width = band` here;
    /// the ScrollArea must also be `AlwaysVisible`, because egui ties the
    /// allocation to bar visibility and a bar that hides on short lists would
    /// otherwise make the content width oscillate (and misalign table headers).
    fn band_ui(ui: &mut Ui, band: f32) -> Ui {
        let max_rect = Rect::from_min_max(
            ui.cursor().min,
            Pos2::new(ui.max_rect().right() + band, ui.max_rect().bottom()),
        );
        let mut wide = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(max_rect)
                .layout(*ui.layout()),
        );
        wide.style_mut().spacing.scroll.floating_allocated_width = band;
        wide
    }

    /// Top/bottom gradient fades over a vertical ScrollArea, like the lyrics panel.
    /// `expand_l`/`expand_r` widen the fade past the viewport sides for full-bleed
    /// content (home rows escape the card's left inset). Keep `expand_r` at 0.0 so
    /// the fade never reaches into the scroll-bar band on the right.
    fn paint_scroll_fades(
        &self,
        ui: &Ui,
        out: &egui::scroll_area::ScrollAreaOutput<()>,
        bg: Color32,
        expand_l: f32,
        expand_r: f32,
    ) {
        let viewport = out.inner_rect;
        if viewport.height() <= 70.0 {
            return;
        }
        // Extend past the viewport by clip_rect_margin (the band content is
        // clipped to) and by the full-bleed amounts, so no content escapes unfaded.
        let m = ui.visuals().clip_rect_margin;
        let rect = Rect::from_min_max(
            Pos2::new(viewport.left() - expand_l, viewport.top() - m),
            Pos2::new(viewport.right() + expand_r, viewport.bottom() + m),
        );
        let max_scroll = (out.content_size.y - viewport.height()).max(0.0);
        let top = (out.state.offset.y / 20.0).clamp(0.0, 1.0);
        let bot = ((max_scroll - out.state.offset.y) / 20.0).clamp(0.0, 1.0);
        let h = 28.0_f32.min(rect.height() * 0.25);
        let top_rect = Rect::from_min_size(rect.min, Vec2::new(rect.width(), h));
        let bot_rect = Rect::from_min_size(
            Pos2::new(rect.left(), rect.bottom() - h),
            Vec2::new(rect.width(), h),
        );
        ui_kit::paint_edge_fade(ui.painter(), top_rect, bg, true, top);
        ui_kit::paint_edge_fade(ui.painter(), bot_rect, bg, false, bot);
    }

    /// Left/right gradient fades over a horizontal ScrollArea row.
    /// `rect` should be the row's actual painted bounds (the pinned row ui's
    /// min_rect), since `out.inner_rect` is the un-shrunk available area.
    fn paint_row_fades(&self, ui: &Ui, out: &egui::scroll_area::ScrollAreaOutput<()>, rect: Rect, bg: Color32) {
        if rect.width() <= 60.0 {
            return;
        }
        let max_x = (out.content_size.x - rect.width()).max(0.0);
        let l = (out.state.offset.x / 20.0).clamp(0.0, 1.0);
        let r = ((max_x - out.state.offset.x) / 20.0).clamp(0.0, 1.0);
        let w = 24.0_f32.min(rect.width() * 0.12);
        let left_rect = Rect::from_min_size(rect.min, Vec2::new(w, rect.height()));
        let right_rect = Rect::from_min_size(
            Pos2::new(rect.right() - w, rect.top()),
            Vec2::new(w, rect.height()),
        );
        ui_kit::paint_edge_fade_h(ui.painter(), left_rect, bg, true, l);
        ui_kit::paint_edge_fade_h(ui.painter(), right_rect, bg, false, r);
    }

    fn draw_home_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        // Full-bleed rows escape the 20px left inset, but stop at the content's
        // right edge (the scroll-bar band occupies the card's right inset).
        let card_w = ui.max_rect().width() + 20.0;
        let content_left = ui.max_rect().left();
        self.ensure_home_data(ui.ctx());
        let Some(home) = self.home_data.clone() else {
            return;
        };

        if self.tracks.is_empty() {
            ui.vertical_centered(|ui| {
                ui.add_space(70.0);
                ui.label(
                    egui::RichText::new(self.tr("home_empty"))
                        .size(13.0)
                        .color(theme.text_muted),
                );
            });
            return;
        }

        fn heading(ui: &mut Ui, content_left: f32, theme: Theme, title: &str) {
            ui.horizontal(|ui| {
                // Rows are pinned to the card's left edge, which drags the
                // cursor left; keep the heading at the content edge anyway.
                ui.add_space((content_left - ui.cursor().min.x).max(0.0));
                ui.label(
                    egui::RichText::new(title)
                        .size(15.0)
                        .strong()
                        .color(theme.text_primary),
                );
            });
        }

        struct BarRow {
            label: String,
            fraction: f32,
            detail: String,
        }

        fn bar_card(
            ui: &mut Ui,
            theme: Theme,
            width: f32,
            title: &str,
            rows: &[BarRow],
            empty_msg: &str,
        ) {
            let inner_w = (width - 24.0).max(80.0);
            egui::Frame::NONE
                .fill(theme.bg_elevated)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(inner_w);
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    ui.label(
                        egui::RichText::new(title)
                            .size(12.5)
                            .strong()
                            .color(theme.text_primary),
                    );
                    if rows.is_empty() {
                        ui.label(
                            egui::RichText::new(empty_msg)
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                        return;
                    }
                    for row in rows {
                        ui.horizontal(|ui| {
                            ui.allocate_ui_with_layout(
                                Vec2::new(inner_w * 0.62, 16.0),
                                Layout::left_to_right(Align::Center),
                                |ui| {
                                    ui.add(
                                        egui::Label::new(
                                            egui::RichText::new(&row.label)
                                                .size(11.0)
                                                .color(theme.text_primary),
                                        )
                                        .truncate(),
                                    );
                                },
                            );
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new(&row.detail)
                                        .size(10.0)
                                        .color(theme.text_muted),
                                );
                            });
                        });
                        ui_kit::progress_bar(ui, theme, row.fraction, inner_w);
                    }
                });
        }

        fn cover_card(
            ui: &mut Ui,
            theme: Theme,
            tex: Option<&TextureHandle>,
            card_w: f32,
            title: &str,
            sub: &str,
            fallback: Icon,
        ) -> (egui::Response, Rect) {
            let pad = 8.0;
            let art_sz = (card_w - pad * 2.0).max(40.0);
            let card_h = pad + art_sz + 8.0 + 18.0 + 17.0 + pad;
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
            let art_rect = Rect::from_min_size(
                Pos2::new(rect.left() + pad, rect.top() + pad),
                Vec2::splat(art_sz),
            );
            if ui.is_rect_visible(rect) {
                let hovered = resp.hovered();
                if hovered {
                    ui.painter()
                        .rect_filled(rect, CornerRadius::same(10), theme.bg_elevated);
                }
                ui_kit::paint_rounded_art(ui, art_rect, theme, tex, 8, fallback);
                if hovered {
                    ui.painter()
                        .circle_filled(art_rect.center(), 19.0, theme.accent);
                    ui_kit::paint_icon(
                        ui.painter(),
                        art_rect.center(),
                        15.0,
                        Icon::Play,
                        Color32::WHITE,
                    );
                }
                let title_rect = Rect::from_min_max(
                    Pos2::new(art_rect.left(), art_rect.bottom() + 7.0),
                    Pos2::new(art_rect.right(), art_rect.bottom() + 25.0),
                );
                ui.painter().with_clip_rect(title_rect).text(
                    title_rect.left_center(),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(12.5),
                    theme.text_primary,
                );
                let sub_rect = Rect::from_min_max(
                    Pos2::new(art_rect.left(), art_rect.bottom() + 24.0),
                    Pos2::new(art_rect.right(), art_rect.bottom() + 41.0),
                );
                ui.painter().with_clip_rect(sub_rect).text(
                    sub_rect.left_center(),
                    Align2::LEFT_CENTER,
                    sub,
                    FontId::proportional(10.5),
                    theme.text_secondary,
                );
            }
            (resp, Rect::from_center_size(art_rect.center(), Vec2::splat(38.0)))
        }

        fn mood_card(
            ui: &mut Ui,
            theme: Theme,
            title: &str,
            sub: &str,
            color: Color32,
        ) -> egui::Response {
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(168.0, 86.0), Sense::click());
            if ui.is_rect_visible(rect) {
                let painter = ui.painter();
                let bg = Color32::from_rgb(
                    (theme.bg_elevated.r() as f32 * 0.78 + color.r() as f32 * 0.22) as u8,
                    (theme.bg_elevated.g() as f32 * 0.78 + color.g() as f32 * 0.22) as u8,
                    (theme.bg_elevated.b() as f32 * 0.78 + color.b() as f32 * 0.22) as u8,
                );
                painter.rect_filled(
                    rect,
                    CornerRadius::same(10),
                    if resp.hovered() { theme.bg_elevated } else { bg },
                );
                let icon_c = Pos2::new(rect.left() + 26.0, rect.center().y);
                painter.circle_filled(icon_c, 13.0, color);
                ui_kit::paint_icon(painter, icon_c, 13.0, Icon::MusicNote, Color32::WHITE);
                let text_x = rect.left() + 48.0;
                let tr = Rect::from_min_max(
                    Pos2::new(text_x, rect.top() + 20.0),
                    Pos2::new(rect.right() - 8.0, rect.top() + 44.0),
                );
                painter.with_clip_rect(tr).text(
                    Pos2::new(tr.left(), tr.center().y),
                    Align2::LEFT_CENTER,
                    title,
                    FontId::proportional(13.0),
                    theme.text_primary,
                );
                let sr = Rect::from_min_max(
                    Pos2::new(text_x, rect.top() + 44.0),
                    Pos2::new(rect.right() - 8.0, rect.top() + 62.0),
                );
                painter.with_clip_rect(sr).text(
                    Pos2::new(sr.left(), sr.center().y),
                    Align2::LEFT_CENTER,
                    sub,
                    FontId::proportional(10.5),
                    theme.text_secondary,
                );
                if resp.hovered() {
                    let pc = Pos2::new(rect.right() - 20.0, rect.bottom() - 18.0);
                    painter.circle_filled(pc, 11.0, theme.accent);
                    ui_kit::paint_icon(painter, pc, 10.0, Icon::Play, Color32::WHITE);
                }
            }
            resp
        }

        let mut rec_pos_req: Option<usize> = None;
        let mut play_all_req = false;
        let mut mood_req: Option<String> = None;
        let mut recent_pos_req: Option<usize> = None;
        let mut play_playlist: Option<usize> = None;
        let mut open_playlist: Option<usize> = None;
        let mut request_new_playlist = false;
        let audio_playing = self.audio.state() == PlaybackState::Playing;
        let now_time = ui.ctx().input(|i| i.time);

        let artist_rows: Vec<BarRow> = home
            .top_artists
            .iter()
            .map(|e| BarRow {
                label: e.label.clone(),
                fraction: e.fraction,
                detail: self.fmt_listen_secs(e.seconds),
            })
            .collect();
        let genre_rows: Vec<BarRow> = home
            .top_genres
            .iter()
            .map(|e| BarRow {
                label: e.label.clone(),
                fraction: e.fraction,
                detail: self.fmt_listen_secs(e.seconds),
            })
            .collect();
        let mood_rows: Vec<BarRow> = home
            .moods
            .iter()
            .map(|e| BarRow {
                label: self.tr(recommend::mood_label_key(&e.label)).to_string(),
                fraction: e.fraction,
                detail: self
                    .tr("home_tracks_count")
                    .replace("{count}", &e.count.to_string()),
            })
            .collect();
        let feat_rows: Vec<BarRow> = vec![
            BarRow {
                label: self.tr("feat_energy").to_string(),
                fraction: home.centroid.energy,
                detail: format!("{}%", (home.centroid.energy * 100.0).round() as i32),
            },
            BarRow {
                label: self.tr("feat_valence").to_string(),
                fraction: home.centroid.valence,
                detail: format!("{}%", (home.centroid.valence * 100.0).round() as i32),
            },
            BarRow {
                label: self.tr("feat_brightness").to_string(),
                fraction: home.centroid.brightness,
                detail: format!("{}%", (home.centroid.brightness * 100.0).round() as i32),
            },
            BarRow {
                label: self.tr("feat_dance").to_string(),
                fraction: home.centroid.danceability,
                detail: format!("{}%", (home.centroid.danceability * 100.0).round() as i32),
            },
            BarRow {
                label: self.tr("feat_acoustic").to_string(),
                fraction: home.centroid.acousticness,
                detail: format!("{}%", (home.centroid.acousticness * 100.0).round() as i32),
            },
            BarRow {
                label: self.tr("feat_bpm").to_string(),
                fraction: home.centroid.bpm_norm(),
                detail: self
                    .tr("time_bpm")
                    .replace("{bpm}", &format!("{:.0}", home.centroid.bpm)),
            },
        ];

        struct RecRow {
            idx: usize,
            title: String,
            artist: String,
            path: PathBuf,
            dur: String,
            mood: String,
            reason: String,
        }
        let rec_rows: Vec<RecRow> = if self.config.recommendations_enabled {
            home.recs
                .iter()
                .take(12)
                .filter_map(|rec| {
                let t = self.tracks.get(rec.track_idx)?;
                Some(RecRow {
                    idx: rec.track_idx,
                    title: t.title.clone(),
                    artist: if t.artist.trim().is_empty() {
                        self.tr("unknown_artist").to_string()
                    } else {
                        t.artist.trim().to_string()
                    },
                    path: t.path.clone(),
                    dur: t.display_duration(),
                    mood: self
                        .tr(recommend::mood_label_key(&rec.mood))
                        .to_string(),
                    reason: self.reason_text(&rec.reason),
                })
            })
            .collect()
        } else {
            Vec::new()
        };

        let mut band = Self::band_ui(ui, 20.0);
        let home_out = ScrollArea::vertical()
            .id_salt("home_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(&mut band, |ui| {
                ui.add_space(16.0);
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 12.0);

                // Header
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        ui.label(
                            egui::RichText::new(self.tr("nav_home"))
                                .size(22.0)
                                .strong()
                                .color(theme.text_primary),
                        );
                        ui.label(
                            egui::RichText::new(self.tr("home_subtitle"))
                                .size(12.0)
                                .color(theme.text_secondary),
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if !home.recs.is_empty() && self.config.recommendations_enabled {
                            if ui_kit::button(
                                ui,
                                theme,
                                self.tr("home_play_all"),
                                Some(Icon::Play),
                                ButtonVariant::Primary,
                                32.0,
                            )
                            .clicked()
                            {
                                play_all_req = true;
                            }
                        }
                    });
                });

                if home.analyzed < home.total {
                    let frac = home.analyzed as f32 / home.total.max(1) as f32;
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(
                                self.tr("home_analyzing")
                                    .replace("{done}", &home.analyzed.to_string())
                                    .replace("{total}", &home.total.to_string()),
                            )
                            .size(11.0)
                            .color(theme.text_secondary),
                        );
                        ui_kit::progress_bar(
                            ui,
                            theme,
                            frac,
                            (ui.available_width() - 10.0).max(50.0),
                        );
                    });
                }
                if !home.has_signal {
                    ui.label(
                        egui::RichText::new(self.tr("home_need_signal"))
                            .size(11.5)
                            .color(theme.accent_text),
                    );
                }

                // Quick picks
                if !home.recs.is_empty() && self.config.recommendations_enabled {
                    heading(ui, content_left, theme, self.tr("home_quick_picks"));
                    let picks: Vec<(usize, String, String, PathBuf)> = home
                        .recs
                        .iter()
                        .take(5)
                        .filter_map(|r| {
                            let t = self.tracks.get(r.track_idx)?;
                            Some((
                                r.track_idx,
                                t.title.clone(),
                                t.artist.clone(),
                                t.path.clone(),
                            ))
                        })
                        .collect();
                    // Pin the row to the card's left edge so its scroll area and
                    // fades span the full card; the 20px inset puts the first
                    // card back at the content edge (heading alignment).
                    let row_rect = Rect::from_min_size(
                        Pos2::new(content_left - 20.0, ui.cursor().min.y),
                        Vec2::new(card_w, 0.0),
                    );
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(row_rect), |ui| {
                        ui.set_width(card_w);
                        let quick_out = ScrollArea::horizontal()
                            .id_salt("home_quick_scroll")
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(20.0);
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                for (pos, (_idx, title, artist, path)) in picks.iter().enumerate() {
                                    let tex = self.get_or_request_thumb(path);
                                    let artist_lbl = if artist.trim().is_empty() {
                                        self.tr("unknown_artist")
                                    } else {
                                        artist.trim()
                                    };
                                    if cover_card(
                                        ui,
                                        theme,
                                        tex.as_ref(),
                                        150.0,
                                        title,
                                        artist_lbl,
                                        Icon::MusicNote,
                                    )
                                    .0
                                    .clicked()
                                    {
                                        rec_pos_req = Some(pos);
                                    }
                                }
                            });
                        });
                        self.paint_row_fades(ui, &quick_out, ui.min_rect(), theme.bg_surface);
                    });
                }

                // Playlists
                heading(ui, content_left, theme, self.tr("home_playlists"));
                let row_rect = Rect::from_min_size(
                    Pos2::new(content_left - 20.0, ui.cursor().min.y),
                    Vec2::new(card_w, 0.0),
                );
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(row_rect), |ui| {
                    ui.set_width(card_w);
                    let playlists_out = ScrollArea::horizontal()
                        .id_salt("home_playlists_scroll")
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.add_space(20.0);
                                ui.spacing_mut().item_spacing.x = 12.0;
                            for pl in &home.playlists {
                                let tex = pl.art.as_ref().and_then(|p| self.get_or_request_thumb(p));
                                let sub = self
                                    .tr("pl_count")
                                    .replace("{count}", &pl.count.to_string());
                                let (pl_resp, pl_play_rect) = cover_card(
                                    ui,
                                    theme,
                                    tex.as_ref(),
                                    150.0,
                                    &pl.name,
                                    &sub,
                                    Icon::Playlist,
                                );
                                if pl_resp.clicked() {
                                    let on_play = pl_resp
                                        .interact_pointer_pos()
                                        .is_some_and(|p| pl_play_rect.contains(p));
                                    if on_play {
                                        play_playlist = Some(pl.idx);
                                    } else {
                                        open_playlist = Some(pl.idx);
                                    }
                                }
                            }
                            let pl_card_h = 8.0 + 134.0 + 8.0 + 18.0 + 17.0 + 8.0;
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(150.0, pl_card_h), Sense::click());
                            if ui.is_rect_visible(rect) {
                                let painter = ui.painter();
                                let bg = if resp.hovered() {
                                    theme.bg_elevated
                                } else {
                                    theme.bg_surface
                                };
                                painter.rect_filled(rect, CornerRadius::same(10), bg);
                                let c = rect.center() - Vec2::new(0.0, 16.0);
                                painter.circle_stroke(c, 20.0, Stroke::new(1.5_f32, theme.text_muted));
                                ui_kit::paint_icon(painter, c, 16.0, Icon::Plus, theme.text_muted);
                                painter.text(
                                    rect.center() + Vec2::new(0.0, 24.0),
                                    Align2::CENTER_CENTER,
                                    self.tr("tip_pl_new"),
                                    FontId::proportional(11.0),
                                    theme.text_secondary,
                                );
                            }
                            if resp.clicked() {
                                request_new_playlist = true;
                            }
                        });
                    });
                    self.paint_row_fades(ui, &playlists_out, ui.min_rect(), theme.bg_surface);
                });

                // Recently played
                if !home.recent.is_empty() {
                    heading(ui, content_left, theme, self.tr("home_recent"));
                    let recent_cards: Vec<(usize, String, String, PathBuf)> = home
                        .recent
                        .iter()
                        .filter_map(|&idx| {
                            let t = self.tracks.get(idx)?;
                            Some((idx, t.title.clone(), t.artist.clone(), t.path.clone()))
                        })
                        .collect();
                    let row_rect = Rect::from_min_size(
                        Pos2::new(content_left - 20.0, ui.cursor().min.y),
                        Vec2::new(card_w, 0.0),
                    );
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(row_rect), |ui| {
                        ui.set_width(card_w);
                        let recent_out = ScrollArea::horizontal()
                            .id_salt("home_recent_scroll")
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(20.0);
                                    ui.spacing_mut().item_spacing.x = 12.0;
                                for (pos, (_idx, title, artist, path)) in recent_cards.iter().enumerate() {
                                    let tex = self.get_or_request_thumb(path);
                                    let artist_lbl = if artist.trim().is_empty() {
                                        self.tr("unknown_artist")
                                    } else {
                                        artist.trim()
                                    };
                                    if cover_card(
                                        ui,
                                        theme,
                                        tex.as_ref(),
                                        132.0,
                                        title,
                                        artist_lbl,
                                        Icon::MusicNote,
                                    )
                                    .0
                                    .clicked()
                                    {
                                        recent_pos_req = Some(pos);
                                    }
                                }
                            });
                        });
                        self.paint_row_fades(ui, &recent_out, ui.min_rect(), theme.bg_surface);
                    });
                }

                // Mood mixes
                if !home.mood_top.is_empty() && self.config.recommendations_enabled {
                    heading(ui, content_left, theme, self.tr("home_moods"));
                    let row_rect = Rect::from_min_size(
                        Pos2::new(content_left - 20.0, ui.cursor().min.y),
                        Vec2::new(card_w, 0.0),
                    );
                    ui.allocate_new_ui(egui::UiBuilder::new().max_rect(row_rect), |ui| {
                        ui.set_width(card_w);
                        let moods_out = ScrollArea::horizontal()
                            .id_salt("home_moods_scroll")
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(20.0);
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                for (mood, _idx, count) in &home.mood_top {
                                    let color = match mood.as_str() {
                                        "energetic" => theme.accent,
                                        "happy" => theme.green,
                                        "chill" => Color32::from_rgb(56, 189, 248),
                                        "melancholic" => Color32::from_rgb(139, 92, 246),
                                        "intense" => Color32::from_rgb(249, 115, 22),
                                        _ => Color32::from_rgb(20, 184, 166),
                                    };
                                    let sub = self
                                        .tr("home_tracks_count")
                                        .replace("{count}", &count.to_string());
                                    if mood_card(
                                        ui,
                                        theme,
                                        self.tr(recommend::mood_label_key(mood)),
                                        &sub,
                                        color,
                                    )
                                    .clicked()
                                    {
                                        mood_req = Some(mood.clone());
                                    }
                                }
                            });
                        });
                        self.paint_row_fades(ui, &moods_out, ui.min_rect(), theme.bg_surface);
                    });
                }

                // Detailed recommendations list
                if !rec_rows.is_empty() {
                    heading(ui, content_left, theme, self.tr("home_recs"));
                    for (row_i, row) in rec_rows.iter().enumerate() {
                        let row_h = 48.0;
                        // Match the scroll rows: span the full card width.
                        let row_left = (content_left - 20.0).min(ui.cursor().min.x);
                        let rect = Rect::from_min_size(
                            Pos2::new(row_left, ui.cursor().min.y),
                            Vec2::new(card_w, row_h),
                        );
                        let resp = ui.allocate_rect(rect, Sense::click());
                        let hovered = resp.hovered();
                        let is_playing = self.playing_track_idx == Some(row.idx);
                        let selected = self.selected_track_idx == Some(row.idx);
                        if ui.is_rect_visible(rect) {
                            let tex = self.get_or_request_thumb(&row.path);
                            let painter = ui.painter();
                            if is_playing || selected {
                                painter.rect_filled(rect, CornerRadius::same(8), theme.row_selected);
                            } else if hovered {
                                painter.rect_filled(rect, CornerRadius::same(8), theme.hover_fill);
                            }
                            let cy = rect.center().y;
                            let lead = Pos2::new(rect.left() + 18.0, cy);
                            if is_playing && audio_playing {
                                ui_kit::paint_mini_equalizer(painter, lead, theme.accent_text, now_time);
                            } else if hovered {
                                ui_kit::paint_icon(painter, lead, 13.0, Icon::Play, theme.text_primary);
                            } else {
                                painter.text(
                                    lead,
                                    Align2::CENTER_CENTER,
                                    (row_i + 1).to_string(),
                                    FontId::monospace(11.0),
                                    theme.text_muted,
                                );
                            }
                            let art_rect =
                                Rect::from_center_size(Pos2::new(rect.left() + 48.0, cy), Vec2::splat(34.0));
                            ui_kit::paint_rounded_art(
                                ui,
                                art_rect,
                                theme,
                                tex.as_ref(),
                                6,
                                Icon::MusicNote,
                            );

                            let right_pad = 8.0;
                            let dur_w = 46.0;
                            let dur_x = rect.right() - right_pad - dur_w * 0.5;
                            painter.text(
                                Pos2::new(rect.right() - right_pad, cy),
                                Align2::RIGHT_CENTER,
                                &row.dur,
                                FontId::monospace(11.0),
                                theme.text_muted,
                            );
                            let reason_font = FontId::proportional(10.0);
                            let reason_w = ui.fonts(|f| {
                                f.layout_no_wrap(row.reason.clone(), reason_font.clone(), theme.accent_text)
                                    .size()
                                    .x
                            }) + 14.0;
                            let reason_rect = Rect::from_center_size(
                                Pos2::new(dur_x - dur_w * 0.5 - 6.0 - reason_w * 0.5, cy),
                                Vec2::new(reason_w, 20.0),
                            );
                            painter.rect_filled(reason_rect, CornerRadius::same(5), theme.accent_tint);
                            painter.text(
                                reason_rect.center(),
                                Align2::CENTER_CENTER,
                                &row.reason,
                                reason_font,
                                theme.accent_text,
                            );
                            let mood_font = FontId::proportional(10.0);
                            let mood_w = ui.fonts(|f| {
                                f.layout_no_wrap(row.mood.clone(), mood_font.clone(), theme.text_secondary)
                                    .size()
                                    .x
                            }) + 14.0;
                            let mood_rect = Rect::from_center_size(
                                Pos2::new(reason_rect.left() - 6.0 - mood_w * 0.5, cy),
                                Vec2::new(mood_w, 20.0),
                            );
                            painter.rect_filled(mood_rect, CornerRadius::same(5), theme.hover_fill);
                            painter.text(
                                mood_rect.center(),
                                Align2::CENTER_CENTER,
                                &row.mood,
                                mood_font,
                                theme.text_secondary,
                            );

                            let text_left = rect.left() + 72.0;
                            let text_right = (mood_rect.left() - 8.0).max(text_left + 40.0);
                            let text_clip = Rect::from_min_max(
                                Pos2::new(text_left, rect.top() + 4.0),
                                Pos2::new(text_right, rect.bottom() - 4.0),
                            );
                            let clipped = painter.with_clip_rect(text_clip);
                            clipped.text(
                                Pos2::new(text_left, cy - 8.0),
                                Align2::LEFT_CENTER,
                                &row.title,
                                FontId::proportional(13.0),
                                if is_playing {
                                    theme.accent_text
                                } else {
                                    theme.text_primary
                                },
                            );
                            clipped.text(
                                Pos2::new(text_left, cy + 9.0),
                                Align2::LEFT_CENTER,
                                &row.artist,
                                FontId::proportional(11.0),
                                theme.text_secondary,
                            );
                        }
                        if resp.clicked() {
                            rec_pos_req = Some(row_i);
                        }
                    }
                }

                // Taste profile stats
                heading(ui, content_left, theme, self.tr("home_stats"));
                let tiles: [(String, String); 4] = [
                    (
                        self.tr("home_listen_time").to_string(),
                        self.fmt_listen_secs(home.listened_secs),
                    ),
                    (self.tr("home_plays").to_string(), home.plays.to_string()),
                    (
                        self.tr("home_artists").to_string(),
                        home.artist_count.to_string(),
                    ),
                    (
                        self.tr("home_analyzed").to_string(),
                        format!("{}/{}", home.analyzed, home.total),
                    ),
                ];
                let stats_rect = Rect::from_min_size(
                    Pos2::new(content_left - 20.0, ui.cursor().min.y),
                    Vec2::new(card_w, 0.0),
                );
                ui.allocate_new_ui(egui::UiBuilder::new().max_rect(stats_rect), |ui| {
                    ui.set_width(card_w);
                let avail_w = card_w;
                let gap = 10.0;
                let tile_w = ((avail_w - gap * 3.0) / 4.0).max(80.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = gap;
                    for (label, value) in &tiles {
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(tile_w, 62.0), Sense::hover());
                        if ui.is_rect_visible(rect) {
                            let p = ui.painter();
                            p.rect_filled(rect, CornerRadius::same(10), theme.bg_elevated);
                            let clip = rect.shrink(10.0);
                            p.with_clip_rect(clip).text(
                                Pos2::new(rect.left() + 12.0, rect.top() + 15.0),
                                Align2::LEFT_CENTER,
                                label,
                                FontId::proportional(10.5),
                                theme.text_secondary,
                            );
                            p.with_clip_rect(clip).text(
                                Pos2::new(rect.left() + 12.0, rect.top() + 39.0),
                                Align2::LEFT_CENTER,
                                value,
                                FontId::proportional(19.0),
                                theme.text_primary,
                            );
                        }
                    }
                });

                let empty = self.tr("home_no_data");
                let col_w = (avail_w - gap) * 0.5;
                if avail_w >= 470.0 && col_w >= 160.0 {
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 10.0;
                            bar_card(ui, theme, col_w, self.tr("home_top_artists"), &artist_rows, empty);
                            bar_card(ui, theme, col_w, self.tr("home_audio_taste"), &feat_rows, empty);
                        });
                        ui.vertical(|ui| {
                            ui.spacing_mut().item_spacing.y = 10.0;
                            bar_card(ui, theme, col_w, self.tr("home_top_genres"), &genre_rows, empty);
                            bar_card(ui, theme, col_w, self.tr("home_mood_dist"), &mood_rows, empty);
                        });
                    });
                } else {
                    bar_card(ui, theme, avail_w, self.tr("home_top_artists"), &artist_rows, empty);
                    bar_card(ui, theme, avail_w, self.tr("home_top_genres"), &genre_rows, empty);
                    bar_card(ui, theme, avail_w, self.tr("home_mood_dist"), &mood_rows, empty);
                    bar_card(ui, theme, avail_w, self.tr("home_audio_taste"), &feat_rows, empty);
                }
                ui.add_space(16.0);
                });
            });

        self.paint_scroll_fades(ui, &home_out, theme.bg_surface, 20.0, 0.0);

        if let Some(pos) = rec_pos_req.or(if play_all_req { Some(0) } else { None }) {
            let queue: Vec<usize> = home.recs.iter().map(|r| r.track_idx).collect();
            self.play_queued(queue, pos);
        } else if let Some(mood) = mood_req {
            self.play_mood_mix(&mood);
        } else if let Some(pos) = recent_pos_req {
            self.play_queued(home.recent.clone(), pos);
        }
        if let Some(pi) = play_playlist {
            let indices: Vec<usize> = self
                .playlists
                .get(pi)
                .map(|pl| {
                    pl.tracks
                        .iter()
                        .filter_map(|p| self.tracks.iter().position(|t| paths_equal(&t.path, p)))
                        .collect()
                })
                .unwrap_or_default();
            self.play_queued(indices, 0);
        }
        if let Some(pi) = open_playlist {
            self.active_view = ActiveView::Playlist(pi);
            self.rebuild_filter();
        }
        if request_new_playlist {
            self.new_playlist_name.clear();
            self.pending_playlist_track = None;
            self.show_new_playlist_modal = true;
        }
    }

    fn draw_collection_songs(
        &mut self,
        ui: &mut Ui,
        heading: &str,
        subtitle_override: Option<&str>,
        playlist_idx: Option<usize>,
    ) {
        let theme = self.theme;
        let total_secs: f64 = self
            .filtered_indices
            .iter()
            .map(|&i| self.tracks[i].duration_secs)
            .sum();
        let total_mins = (total_secs / 60.0).round() as u64;
        let summary = if let Some(sub) = subtitle_override {
            self.tr("summary_count")
                .replace("{count}", &self.filtered_indices.len().to_string())
                .replace("{extra}", sub)
        } else if self.search_query.trim().is_empty() {
            if total_mins >= 60 {
                self.tr("summary_hm")
                    .replace("{count}", &self.filtered_indices.len().to_string())
                    .replace("{h}", &(total_mins / 60).to_string())
                    .replace("{m}", &(total_mins % 60).to_string())
            } else {
                self.tr("summary_min")
                    .replace("{count}", &self.filtered_indices.len().to_string())
                    .replace("{m}", &total_mins.to_string())
            }
        } else {
            self.tr("summary_search")
                .replace("{shown}", &self.filtered_indices.len().to_string())
                .replace("{total}", &self.tracks.len().to_string())
        };

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    egui::RichText::new(heading)
                        .size(22.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.label(
                    egui::RichText::new(summary)
                        .size(12.0)
                        .color(theme.text_secondary),
                );
            });

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if let Some(pl_i) = playlist_idx {
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("btn_delete"),
                        Some(Icon::Trash),
                        ButtonVariant::Destructive,
                        32.0,
                    )
                    .clicked()
                    {
                        if let Some(pl) = self.playlists.get(pl_i).cloned() {
                            match delete_playlist_file(&pl.path, self.lang()) {
                                Ok(()) => {
                                    self.playlists.remove(pl_i);
                                    self.home_dirty = true;
                                    self.active_view = ActiveView::AllSongs;
                                    self.rebuild_filter();
                                    self.show_toast(self.tr("toast_pl_deleted").replace("{name}", &pl.name));
                                    self.schedule_musicolet_backup();
                                }
                                Err(e) => self.show_toast(e),
                            }
                            return;
                        }
                    }
                }
                if !self.filtered_indices.is_empty() {
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("tip_shuffle"),
                        Some(Icon::Shuffle),
                        ButtonVariant::Secondary,
                        32.0,
                    )
                    .clicked()
                    {
                        self.start_shuffled_playback();
                    }
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("btn_play"),
                        Some(Icon::Play),
                        ButtonVariant::Primary,
                        32.0,
                    )
                    .clicked()
                    {
                        let target = self
                            .selected_track_idx
                            .filter(|idx| self.filtered_indices.contains(idx))
                            .unwrap_or(self.filtered_indices[0]);
                        self.play_track_index(target);
                    }
                }
            });
        });

        ui.add_space(6.0);

        if self.tracks.is_empty() && !self.is_scanning {
            ui.add_space(70.0);
            ui.vertical_centered(|ui| {
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                ui.painter()
                    .rect_filled(ic_r, CornerRadius::same(12), theme.hover_fill);
                ui_kit::paint_icon(
                    ui.painter(),
                    ic_r.center(),
                    22.0,
                    Icon::MusicNote,
                    theme.text_muted,
                );
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(self.tr("empty_library"))
                        .size(16.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(self.tr("empty_library_sub"))
                        .size(12.5)
                        .color(theme.text_secondary),
                );
                ui.add_space(16.0);
                if ui_kit::button(
                    ui,
                    theme,
                    self.tr("btn_add_folder"),
                    Some(Icon::Plus),
                    ButtonVariant::Primary,
                    34.0,
                )
                .clicked()
                {
                    self.add_directory();
                }
            });
            return;
        }

        if self.filtered_indices.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(self.tr("empty_filtered"))
                        .size(14.0)
                        .color(theme.text_muted),
                );
            });
            return;
        }

        self.draw_track_table(ui, playlist_idx, "collection_songs_scroll");
    }

    fn draw_recent_added_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let track_count = self.filtered_indices.len();
        let album_count = if self.recent_added_albums {
            let mut keys = HashSet::new();
            for &i in &self.filtered_indices {
                if let Some(t) = self.tracks.get(i) {
                    let (alb, aa) = t.album_identity();
                    keys.insert((alb.to_string(), aa.to_string()));
                }
            }
            keys.len()
        } else {
            0
        };
        let summary = if self.recent_added_albums {
            self.tr("albums_count")
                .replace("{count}", &album_count.to_string())
        } else {
            self.tr("summary_count")
                .replace("{count}", &track_count.to_string())
                .replace("{extra}", self.tr(self.recent_added_range.label_key()))
        };

        ui.add_space(16.0);
        let mut play_all_req = false;
        let mut shuffle_req = false;
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    egui::RichText::new(self.tr("nav_recent_added"))
                        .size(22.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.label(
                    egui::RichText::new(summary)
                        .size(12.0)
                        .color(theme.text_secondary),
                );
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                if !self.filtered_indices.is_empty() {
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("tip_shuffle"),
                        Some(Icon::Shuffle),
                        ButtonVariant::Secondary,
                        32.0,
                    )
                    .clicked()
                    {
                        shuffle_req = true;
                    }
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("btn_play"),
                        Some(Icon::Play),
                        ButtonVariant::Primary,
                        32.0,
                    )
                    .clicked()
                    {
                        play_all_req = true;
                    }
                }
            });
        });

        ui.add_space(6.0);
        let mut selected_range: Option<AddedWithin> = None;
        let mut selected_albums: Option<bool> = None;
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            for choice in AddedWithin::CHOICES {
                let selected = choice == self.recent_added_range;
                let variant = if selected {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                };
                if ui_kit::button(ui, theme, self.tr(choice.label_key()), None, variant, 28.0)
                    .clicked()
                {
                    selected_range = Some(choice);
                }
            }
            ui.add_space(10.0);
            for (albums, key) in [
                (false, "recent_view_songs"),
                (true, "recent_view_albums"),
            ] {
                let selected = albums == self.recent_added_albums;
                let variant = if selected {
                    ButtonVariant::Primary
                } else {
                    ButtonVariant::Secondary
                };
                if ui_kit::button(ui, theme, self.tr(key), None, variant, 28.0).clicked() {
                    selected_albums = Some(albums);
                }
            }
        });
        if let Some(range) = selected_range {
            if range != self.recent_added_range {
                self.recent_added_range = range;
                self.rebuild_filter();
            }
        }
        if let Some(albums) = selected_albums {
            self.recent_added_albums = albums;
        }
        if shuffle_req {
            self.start_shuffled_playback();
        }
        if play_all_req && !self.filtered_indices.is_empty() {
            let target = self
                .selected_track_idx
                .filter(|idx| self.filtered_indices.contains(idx))
                .unwrap_or(self.filtered_indices[0]);
            self.play_track_index(target);
        }
        ui.add_space(6.0);

        if self.tracks.is_empty() && !self.is_scanning {
            ui.add_space(70.0);
            ui.vertical_centered(|ui| {
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(44.0), Sense::hover());
                ui.painter()
                    .rect_filled(ic_r, CornerRadius::same(12), theme.hover_fill);
                ui_kit::paint_icon(
                    ui.painter(),
                    ic_r.center(),
                    22.0,
                    Icon::MusicNote,
                    theme.text_muted,
                );
                ui.add_space(12.0);
                ui.label(
                    egui::RichText::new(self.tr("empty_library"))
                        .size(16.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.add_space(4.0);
                ui.label(
                    egui::RichText::new(self.tr("empty_library_sub"))
                        .size(12.5)
                        .color(theme.text_secondary),
                );
                ui.add_space(16.0);
                if ui_kit::button(
                    ui,
                    theme,
                    self.tr("btn_add_folder"),
                    Some(Icon::Plus),
                    ButtonVariant::Primary,
                    34.0,
                )
                .clicked()
                {
                    self.add_directory();
                }
            });
            return;
        }

        if self.filtered_indices.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                let empty_key = if self.recent_added_albums {
                    "empty_albums"
                } else {
                    "empty_filtered"
                };
                ui.label(
                    egui::RichText::new(self.tr(empty_key))
                        .size(14.0)
                        .color(theme.text_muted),
                );
            });
            return;
        }

        if self.recent_added_albums {
            self.draw_recent_added_albums(ui);
        } else {
            self.draw_track_table(ui, None, "recent_added_scroll");
        }
    }

    fn draw_recent_added_albums(&mut self, ui: &mut Ui) {
        let lang = self.lang();
        let mut cards: Vec<AlbumCard> = Vec::new();
        let mut index_by_album: HashMap<(String, String), usize> = HashMap::new();
        for &i in &self.filtered_indices {
            let Some(t) = self.tracks.get(i) else {
                continue;
            };
            let (alb, aa) = t.album_identity();
            let key = (alb.to_string(), aa.to_string());
            if let Some(&pos) = index_by_album.get(&key) {
                let card = &mut cards[pos];
                card.count += 1;
                if card.rep_paths.len() < 8 {
                    card.rep_paths.push(t.path.clone());
                }
            } else {
                index_by_album.insert(key, cards.len());
                cards.push(AlbumCard {
                    name: alb.to_string(),
                    album_artist: aa.to_string(),
                    artist: Self::track_artist_label(t, lang).to_string(),
                    rep_paths: vec![t.path.clone()],
                    count: 1,
                    primary: false,
                });
            }
        }
        if let Some((name, album_artist)) =
            self.draw_album_grid(ui, &cards, "recent_albums_grid_scroll")
        {
            self.album_detail_from_recent = true;
            self.active_view = ActiveView::AlbumDetail(name, album_artist);
            self.rebuild_filter();
        }
    }

    fn draw_playlist_view(&mut self, ui: &mut Ui, pl_idx: usize) {
        let Some(pl) = self.playlists.get(pl_idx).cloned() else {
            self.active_view = ActiveView::AllSongs;
            self.rebuild_filter();
            return;
        };
        let fmt_lbl = match pl.format {
            PlaylistFormat::Wpl => self.tr("fmt_wpl"),
            PlaylistFormat::M3u8 => "M3U8",
        };
        let sub = self
            .tr("pl_subtitle")
            .replace("{name}", fmt_lbl)
            .replace("{count}", &pl.tracks.len().to_string());
        self.draw_collection_songs(ui, &pl.name, Some(&sub), Some(pl_idx));
    }

    fn draw_albums_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let q = self.search_query.trim().to_string();

        let mut map: BTreeMap<(String, String), AlbumCard> = BTreeMap::new();
        for t in &self.tracks {
            if !q.is_empty() && !t.matches_query(&q) {
                continue;
            }
            let (alb, aa) = t.album_identity();
            let key = (alb.to_string(), aa.to_string());
            let art = Self::track_artist_label(t, self.lang()).to_string();
            let primary = !q.is_empty() && t.matches_album_query(&q);
            map.entry(key)
                .and_modify(|g| {
                    g.count += 1;
                    g.primary |= primary;
                    if g.rep_paths.len() < 8 {
                        g.rep_paths.push(t.path.clone());
                    }
                })
                .or_insert_with(|| AlbumCard {
                    name: alb.to_string(),
                    album_artist: aa.to_string(),
                    artist: art,
                    rep_paths: vec![t.path.clone()],
                    count: 1,
                    primary,
                });
        }

        let mut groups: Vec<AlbumCard> = map.into_values().collect();
        if !q.is_empty() {
            groups.sort_by_key(|g| !g.primary);
        }

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    egui::RichText::new(self.tr("nav_albums"))
                        .size(22.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.label(
                    egui::RichText::new(self.tr("albums_count").replace("{count}", &groups.len().to_string()))
                        .size(12.0)
                        .color(theme.text_secondary),
                );
            });
        });
        ui.add_space(6.0);

        if groups.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(self.tr("empty_albums"))
                        .size(14.0)
                        .color(theme.text_muted),
                );
            });
            return;
        }

        if let Some((name, album_artist)) = self.draw_album_grid(ui, &groups, "albums_grid_scroll") {
            self.album_detail_from_recent = false;
            self.active_view = ActiveView::AlbumDetail(name, album_artist);
            self.rebuild_filter();
        }
    }

    fn draw_album_grid(
        &mut self,
        ui: &mut Ui,
        groups: &[AlbumCard],
        scroll_id: &str,
    ) -> Option<(String, String)> {
        let theme = self.theme;
        let avail_w = ui.available_width();
        let gap = 14.0;
        let cols = ((avail_w + gap) / 172.0).floor().max(2.0) as usize;
        let card_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        let art_sz = (card_w - 16.0).max(90.0);
        let card_h = art_sz + 56.0;

        let mut opened_album: Option<(String, String)> = None;

        let mut band = Self::band_ui(ui, 20.0);
        let albums_out = ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(&mut band, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                for chunk in groups.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for g in chunk {
                            let tex = self.get_or_request_album_thumb(&g.rep_paths);
                            let (card_rect, resp) =
                                ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                            if ui.is_rect_visible(card_rect) {
                                let bg = if resp.hovered() {
                                    theme.bg_elevated
                                } else {
                                    Color32::TRANSPARENT
                                };
                                if bg != Color32::TRANSPARENT {
                                    ui.painter().rect_filled(card_rect, CornerRadius::same(10), bg);
                                }
                                let art_rect = Rect::from_min_size(
                                    Pos2::new(card_rect.left() + 8.0, card_rect.top() + 8.0),
                                    Vec2::splat(art_sz),
                                );
                                ui_kit::paint_rounded_art(
                                    ui,
                                    art_rect,
                                    theme,
                                    tex.as_ref(),
                                    8,
                                    Icon::Album,
                                );

                                let title_rect = Rect::from_min_max(
                                    Pos2::new(art_rect.left(), art_rect.bottom() + 8.0),
                                    Pos2::new(art_rect.right(), art_rect.bottom() + 26.0),
                                );
                                ui.painter().with_clip_rect(title_rect).text(
                                    title_rect.left_center(),
                                    Align2::LEFT_CENTER,
                                    Self::album_label(&g.name, self.lang()),
                                    FontId::proportional(13.0),
                                    theme.text_primary,
                                );

                                let sub_rect = Rect::from_min_max(
                                    Pos2::new(art_rect.left(), art_rect.bottom() + 26.0),
                                    Pos2::new(art_rect.right(), art_rect.bottom() + 44.0),
                                );
                                ui.painter().with_clip_rect(sub_rect).text(
                                    sub_rect.left_center(),
                                    Align2::LEFT_CENTER,
                                    self.tr("album_subtitle")
                                        .replace("{artist}", &g.artist)
                                        .replace("{count}", &g.count.to_string()),
                                    FontId::proportional(11.5),
                                    theme.text_secondary,
                                );
                            }
                            if resp.clicked() {
                                opened_album = Some((g.name.clone(), g.album_artist.clone()));
                            }
                        }
                    });
                }
            });

        self.paint_scroll_fades(ui, &albums_out, theme.bg_surface, 0.0, 0.0);
        opened_album
    }

    fn draw_album_detail_view(&mut self, ui: &mut Ui, album_name: &str) {
        let theme = self.theme;
        ui.add_space(16.0);
        let back_label = if self.album_detail_from_recent {
            self.tr("nav_recent_added")
        } else {
            self.tr("btn_back_albums")
        };
        if ui_kit::button(
            ui,
            theme,
            back_label,
            Some(Icon::ChevronLeft),
            ButtonVariant::Ghost,
            28.0,
        )
        .clicked()
        {
            self.active_view = if self.album_detail_from_recent {
                ActiveView::RecentAdded
            } else {
                ActiveView::Albums
            };
            self.album_detail_from_recent = false;
            self.rebuild_filter();
            return;
        }
        self.draw_album_detail_content(ui, album_name);
    }

    /// Album header + track table, shared by the Albums tab and the artist page.
    fn draw_album_detail_content(&mut self, ui: &mut Ui, album_name: &str) {
        let theme = self.theme;
        let rep_paths: Vec<PathBuf> = self
            .filtered_indices
            .iter()
            .take(8)
            .filter_map(|&i| self.tracks.get(i).map(|t| t.path.clone()))
            .collect();
        let artist_name = self
            .filtered_indices
            .first()
            .and_then(|&i| self.tracks.get(i))
            .map(|t| Self::track_artist_label(t, self.lang()).to_string())
            .unwrap_or_default();

        let tex = self.get_or_request_album_thumb(&rep_paths);

        let mut open_artist_req: Option<String> = None;
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(112.0), Sense::hover());
            ui_kit::paint_rounded_art(ui, art_rect, theme, tex.as_ref(), 10, Icon::Album);

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(
                    egui::RichText::new(Self::album_label(album_name, self.lang()))
                        .size(22.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    let primary_artist = Self::split_artists(&artist_name)
                        .into_iter()
                        .next()
                        .unwrap_or_default();
                    if !primary_artist.is_empty()
                        && ui
                            .label(
                                egui::RichText::new(&primary_artist)
                                    .size(13.0)
                                    .strong()
                                    .color(theme.text_secondary)
                                    .underline(),
                            )
                            .clicked()
                    {
                        open_artist_req = Some(primary_artist.clone());
                    }
                    // release year + total runtime, language-neutral tokens
                    let mut meta = vec![self
                        .tr("pl_count")
                        .replace("{count}", &self.filtered_indices.len().to_string())];
                    if let Some(year) =
                        self.filtered_indices.iter().filter_map(|&i| self.tracks[i].year).max()
                    {
                        meta.push(year.to_string());
                    }
                    let total_secs: f64 =
                        self.filtered_indices.iter().map(|&i| self.tracks[i].duration_secs).sum();
                    meta.push(format_duration(total_secs));
                    ui.label(
                        egui::RichText::new(format!("· {}", meta.join(" · ")))
                            .size(13.0)
                            .color(theme.text_secondary),
                    );
                });
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if !self.filtered_indices.is_empty() {
                        if ui_kit::button(ui, theme, self.tr("btn_play"), Some(Icon::Play), ButtonVariant::Primary, 32.0)
                            .clicked()
                        {
                            self.play_track_index(self.filtered_indices[0]);
                        }
                        if ui_kit::button(
                            ui,
                            theme,
                            self.tr("tip_shuffle"),
                            Some(Icon::Shuffle),
                            ButtonVariant::Secondary,
                            32.0,
                        )
                        .clicked()
                        {
                            self.start_shuffled_playback();
                        }
                    }
                });
            });
        });

        ui.add_space(6.0);
        self.draw_track_table(ui, None, "album_detail_scroll");

        if let Some(name) = open_artist_req {
            self.album_detail_from_recent = false;
            self.active_view = ActiveView::ArtistDetail(name);
            self.artist_open_album = None;
            self.rebuild_filter();
        }
    }

    fn draw_artists_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let q = self.search_query.trim().to_string();

        struct ArtistGroup {
            name: String,
            rep_path: PathBuf,
            albums: HashSet<(String, String)>,
            count: usize,
            primary: bool,
        }

        let mut map: BTreeMap<String, ArtistGroup> = BTreeMap::new();
        for t in &self.tracks {
            if !q.is_empty() && !t.matches_query(&q) {
                continue;
            }
            let (alb, aa) = t.album_identity();
            let alb = (alb.to_string(), aa.to_string());
            for art in Self::split_artists(Self::track_artist_label(t, self.lang())) {
                let primary = !q.is_empty()
                    && matches_text_query(&q, &[art.as_str()], &["artist", "아티스트", "가수"]);
                map.entry(art.clone())
                    .and_modify(|g| {
                        g.albums.insert(alb.clone());
                        g.count += 1;
                        g.primary |= primary;
                    })
                    .or_insert_with(|| {
                        let mut albums = HashSet::new();
                        albums.insert(alb.clone());
                        ArtistGroup {
                            name: art,
                            rep_path: t.path.clone(),
                            albums,
                            count: 1,
                            primary,
                        }
                    });
            }
        }

        let mut groups: Vec<ArtistGroup> = map.into_values().collect();
        if !q.is_empty() {
            groups.sort_by_key(|g| !g.primary);
        }

        ui.add_space(16.0);
        ui.horizontal(|ui| {
            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                ui.label(
                    egui::RichText::new(self.tr("nav_artists"))
                        .size(22.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.label(
                    egui::RichText::new(self.tr("artists_count").replace("{count}", &groups.len().to_string()))
                        .size(12.0)
                        .color(theme.text_secondary),
                );
            });
        });
        ui.add_space(6.0);

        if groups.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                ui.label(
                    egui::RichText::new(self.tr("empty_artists"))
                        .size(14.0)
                        .color(theme.text_muted),
                );
            });
            return;
        }

        let avail_w = ui.available_width();
        let gap = 14.0;
        let cols = ((avail_w + gap) / 168.0).floor().max(2.0) as usize;
        let card_w = ((avail_w - gap * (cols as f32 - 1.0)) / cols as f32).floor();
        let art_sz = (card_w - 24.0).max(80.0);
        let card_h = art_sz + 56.0;

        let mut opened_artist: Option<String> = None;

        let mut band = Self::band_ui(ui, 20.0);
        let artists_out = ScrollArea::vertical()
            .id_salt("artists_grid_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(&mut band, |ui| {
                ui.spacing_mut().item_spacing = Vec2::new(gap, gap);
                for chunk in groups.chunks(cols) {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = gap;
                        for g in chunk {
                            let tex = self.get_or_request_thumb(&g.rep_path);
                            let (card_rect, resp) =
                                ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                            if ui.is_rect_visible(card_rect) {
                                if resp.hovered() {
                                    ui.painter().rect_filled(
                                        card_rect,
                                        CornerRadius::same(10),
                                        theme.bg_elevated,
                                    );
                                }
                                let art_rect = Rect::from_min_size(
                                    Pos2::new(card_rect.left() + 12.0, card_rect.top() + 8.0),
                                    Vec2::splat(art_sz),
                                );
                                let circle_r = (art_sz * 0.5).min(255.0) as u8;
                                ui_kit::paint_rounded_art(
                                    ui,
                                    art_rect,
                                    theme,
                                    tex.as_ref(),
                                    circle_r,
                                    Icon::Artist,
                                );

                                let name_rect = Rect::from_min_max(
                                    Pos2::new(card_rect.left() + 8.0, art_rect.bottom() + 8.0),
                                    Pos2::new(card_rect.right() - 8.0, art_rect.bottom() + 26.0),
                                );
                                ui.painter().with_clip_rect(name_rect).text(
                                    name_rect.center(),
                                    Align2::CENTER_CENTER,
                                    &g.name,
                                    FontId::proportional(13.0),
                                    theme.text_primary,
                                );

                                let sub_rect = Rect::from_min_max(
                                    Pos2::new(card_rect.left() + 8.0, art_rect.bottom() + 26.0),
                                    Pos2::new(card_rect.right() - 8.0, art_rect.bottom() + 44.0),
                                );
                                ui.painter().with_clip_rect(sub_rect).text(
                                    sub_rect.center(),
                                    Align2::CENTER_CENTER,
                                    self.tr("artist_card_sub")
                                        .replace("{albums}", &g.albums.len().to_string())
                                        .replace("{tracks}", &g.count.to_string()),
                                    FontId::proportional(11.5),
                                    theme.text_secondary,
                                );
                            }
                            if resp.clicked() {
                                opened_artist = Some(g.name.clone());
                            }
                        }
                    });
                }
            });

        self.paint_scroll_fades(ui, &artists_out, theme.bg_surface, 0.0, 0.0);

        if let Some(name) = opened_artist {
            self.active_view = ActiveView::ArtistDetail(name);
            self.artist_open_album = None;
            self.rebuild_filter();
        }
    }

    fn draw_artist_detail_view(&mut self, ui: &mut Ui, artist_name: &str) {
        let theme = self.theme;
        ui.add_space(16.0);

        // An album opened inside the artist page: show it here, back returns to the shelf
        if let Some((album_name, _)) = self.artist_open_album.clone() {
            if ui_kit::button(
                ui,
                theme,
                self.tr("btn_back_artists"),
                Some(Icon::ChevronLeft),
                ButtonVariant::Ghost,
                28.0,
            )
            .clicked()
            {
                self.artist_open_album = None;
                self.rebuild_filter();
                return;
            }
            self.draw_album_detail_content(ui, &album_name);
            return;
        }

        if ui_kit::button(
            ui,
            theme,
            self.tr("btn_back_artists"),
            Some(Icon::ChevronLeft),
            ButtonVariant::Ghost,
            28.0,
        )
        .clicked()
        {
            self.active_view = ActiveView::Artists;
            self.rebuild_filter();
            return;
        }

        let rep_path = self
            .filtered_indices
            .first()
            .and_then(|&i| self.tracks.get(i))
            .map(|t| t.path.clone());
        let tex = rep_path
            .as_ref()
            .and_then(|p| self.get_or_request_thumb(p));

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(96.0), Sense::hover());
            ui_kit::paint_rounded_art(ui, art_rect, theme, tex.as_ref(), 48, Icon::Artist);

            ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                ui.label(
                    egui::RichText::new(artist_name)
                        .size(22.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.label(
                    egui::RichText::new(self.tr("artist_tracks").replace("{count}", &self.filtered_indices.len().to_string()))
                        .size(13.0)
                        .color(theme.text_secondary),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if !self.filtered_indices.is_empty() {
                        if ui_kit::button(ui, theme, self.tr("btn_play"), Some(Icon::Play), ButtonVariant::Primary, 32.0)
                            .clicked()
                        {
                            self.play_track_index(self.filtered_indices[0]);
                        }
                        if ui_kit::button(
                            ui,
                            theme,
                            self.tr("tip_shuffle"),
                            Some(Icon::Shuffle),
                            ButtonVariant::Secondary,
                            32.0,
                        )
                        .clicked()
                        {
                            self.start_shuffled_playback();
                        }
                    }
                });
            });
        });

        // Albums by this artist, shown like the Albums view cards
        struct AlbumEntry {
            name: String,
            album_artist: String,
            artist: String,
            rep_paths: Vec<PathBuf>,
            count: usize,
            year: Option<u32>,
        }
        let mut albums: BTreeMap<(String, String), AlbumEntry> = BTreeMap::new();
        for &i in &self.filtered_indices {
            let t = &self.tracks[i];
            let (alb, aa) = t.album_identity();
            let key = (alb.to_string(), aa.to_string());
            match albums.get_mut(&key) {
                Some(g) => {
                    g.count += 1;
                    // newest release date wins for ordering
                    if t.year > g.year {
                        g.year = t.year;
                    }
                    if g.rep_paths.len() < 8 {
                        g.rep_paths.push(t.path.clone());
                    }
                }
                None => {
                    albums.insert(
                        key,
                        AlbumEntry {
                            name: alb.to_string(),
                            album_artist: aa.to_string(),
                            artist: Self::track_artist_label(t, self.lang()).to_string(),
                            rep_paths: vec![t.path.clone()],
                            count: 1,
                            year: t.year,
                        },
                    );
                }
            };
        }
        // newest first; albums without a year go last (alphabetical among them)
        let mut albums: Vec<AlbumEntry> = albums.into_values().collect();
        albums.sort_by(|a, b| match (b.year, a.year) {
            (Some(by), Some(ay)) => by.cmp(&ay).then_with(|| a.name.cmp(&b.name)),
            (Some(_), None) => std::cmp::Ordering::Less,
            (None, Some(_)) => std::cmp::Ordering::Greater,
            (None, None) => a.name.cmp(&b.name),
        });

        if !albums.is_empty() {
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(self.tr("nav_albums"))
                    .size(15.0)
                    .strong()
                    .color(theme.text_primary),
            );
            let mut opened_album: Option<(String, String)> = None;
            let card_w = 150.0;
            let pad = 8.0;
            let art_sz = card_w - pad * 2.0;
            let card_h = pad + art_sz + 8.0 + 18.0 + 17.0 + pad;
            let artist_albums_out = ScrollArea::horizontal()
                .id_salt("artist_albums_scroll")
                .auto_shrink([false, true])
                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        for g in albums.iter() {
                            let tex = self.get_or_request_album_thumb(&g.rep_paths);
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(card_w, card_h), Sense::click());
                            if ui.is_rect_visible(rect) {
                                if resp.hovered() {
                                    ui.painter()
                                        .rect_filled(rect, CornerRadius::same(10), theme.bg_elevated);
                                }
                                let art_rect = Rect::from_min_size(
                                    Pos2::new(rect.left() + pad, rect.top() + pad),
                                    Vec2::splat(art_sz),
                                );
                                ui_kit::paint_rounded_art(ui, art_rect, theme, tex.as_ref(), 8, Icon::Album);
                                let title_rect = Rect::from_min_max(
                                    Pos2::new(art_rect.left(), art_rect.bottom() + 7.0),
                                    Pos2::new(art_rect.right(), art_rect.bottom() + 25.0),
                                );
                                ui.painter().with_clip_rect(title_rect).text(
                                    title_rect.left_center(),
                                    Align2::LEFT_CENTER,
                                    Self::album_label(&g.name, self.lang()),
                                    FontId::proportional(12.5),
                                    theme.text_primary,
                                );
                                let sub_rect = Rect::from_min_max(
                                    Pos2::new(art_rect.left(), art_rect.bottom() + 24.0),
                                    Pos2::new(art_rect.right(), art_rect.bottom() + 41.0),
                                );
                                ui.painter().with_clip_rect(sub_rect).text(
                                    sub_rect.left_center(),
                                    Align2::LEFT_CENTER,
                                    self.tr("album_subtitle")
                                        .replace("{artist}", &g.artist)
                                        .replace("{count}", &g.count.to_string()),
                                    FontId::proportional(10.5),
                                    theme.text_secondary,
                                );
                            }
                            if resp.clicked() {
                                opened_album = Some((g.name.clone(), g.album_artist.clone()));
                            }
                        }
                    });
                });
            self.paint_row_fades(ui, &artist_albums_out, ui.min_rect(), theme.bg_surface);
            if let Some((name, album_artist)) = opened_album {
                self.artist_open_album = Some((name, album_artist));
                self.rebuild_filter();
                return;
            }
        }

        ui.add_space(6.0);
        self.draw_track_table(ui, None, "artist_detail_scroll");
    }

    fn draw_track_table(&mut self, ui: &mut Ui, playlist_idx: Option<usize>, scroll_id: &str) {
        let theme = self.theme;
        let total_w = ui.available_width();
        let compact_rows = total_w < 580.0;
        let show_num = !matches!(self.active_view, ActiveView::AllSongs | ActiveView::RecentAdded);
        let w_art = if compact_rows { 48.0 } else { 32.0 };
        let w_num = if !compact_rows && show_num { 36.0 } else { 0.0 };
        let w_like = if compact_rows { 36.0 } else { 30.0 };
        let w_fmt = 52.0;
        let w_sub = 46.0;
        let w_dur = 56.0;
        let flex = (total_w - (w_art + w_num + w_like + w_fmt + w_sub + w_dur) - 12.0).max(160.0);
        let w_title = flex * 0.44;
        let w_artist = flex * 0.28;
        let w_album = flex * 0.28;

        let fixed_order = matches!(self.active_view, ActiveView::AlbumDetail(..) | ActiveView::RecentAdded);
        let cur_sort_col = if fixed_order { SortColumn::TrackNum } else { self.sort_col };
        let cur_sort_asc = if fixed_order { true } else { self.sort_asc };
        if !compact_rows {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let ind = |c: SortColumn| {
                    if cur_sort_col == c {
                        Some(cur_sort_asc)
                    } else {
                        None
                    }
                };
                ui.add_space(w_art);
                if show_num
                    && !fixed_order
                    && ui_kit::column_header(ui, theme, "#", ind(SortColumn::TrackNum), w_num, false)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::TrackNum);
                }
                if !fixed_order
                    && ui_kit::column_header(ui, theme, self.tr("col_title"), ind(SortColumn::Title), w_title, false)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::Title);
                }
                if !fixed_order
                    && ui_kit::column_header(ui, theme, self.tr("nav_artists"), ind(SortColumn::Artist), w_artist, false)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::Artist);
                }
                if !fixed_order
                    && ui_kit::column_header(ui, theme, self.tr("nav_albums"), ind(SortColumn::Album), w_album, false)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::Album);
                }
                ui.add_space(w_like);
                if !fixed_order
                    && ui_kit::column_header(ui, theme, self.tr("col_format"), ind(SortColumn::Format), w_fmt, false)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::Format);
                }
                if !fixed_order
                    && ui_kit::column_header(ui, theme, self.tr("chip_lyrics"), ind(SortColumn::Subtitle), w_sub, false)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::Subtitle);
                }
                if !fixed_order
                    && ui_kit::column_header(ui, theme, self.tr("col_duration"), ind(SortColumn::Duration), w_dur, true)
                        .clicked()
                {
                    self.toggle_sort(SortColumn::Duration);
                }
            });

            let sep_y = ui.cursor().top();
            ui.painter().line_segment(
                [
                    Pos2::new(ui.min_rect().left(), sep_y),
                    Pos2::new(ui.min_rect().left() + total_w, sep_y),
                ],
                Stroke::new(1.0_f32, theme.separator),
            );
            ui.add_space(4.0);
        }

        let row_h = if compact_rows { 54.0 } else { 38.0 };
        let num_rows = self.filtered_indices.len();
        let mut play_requested: Option<usize> = None;
        let mut inspect_requested: Option<(usize, bool)> = None;
        let mut like_toggle_path: Option<PathBuf> = None;
        let mut add_to_pl: Option<(usize, PathBuf)> = None;
        let mut confirm_dup: Option<(usize, PathBuf)> = None;
        let mut remove_from_pl: Option<(usize, PathBuf)> = None;
        let mut reveal_path: Option<PathBuf> = None;
        let is_audio_playing = self.audio.state() == PlaybackState::Playing;
        let now_time = ui.ctx().input(|i| i.time);

        let playlists_snapshot: Vec<(usize, String)> = self
            .playlists
            .iter()
            .enumerate()
            .map(|(i, p)| (i, p.name.clone()))
            .collect();

        let mut band = Self::band_ui(ui, 20.0);
        let table_out = ScrollArea::vertical()
            .id_salt(scroll_id)
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show_rows(&mut band, row_h, num_rows, |ui, row_range| {
                ui.spacing_mut().item_spacing.y = 1.0;
                for vis_row in row_range {
                    let track_idx = self.filtered_indices[vis_row];
                    let art_path = self.tracks[track_idx].path.clone();
                    let art_tex = self.get_or_request_thumb(&art_path);
                    let track = &self.tracks[track_idx];
                    let is_selected = self.selected_track_idx == Some(track_idx);
                    let is_playing = self.playing_track_idx == Some(track_idx);
                    let liked = self.config.liked_paths.iter().any(|p| paths_equal(p, &track.path));

                    let (rect, resp) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), row_h),
                        Sense::click(),
                    );

                    // Heart button hit rect inside row
                    let like_rect = if compact_rows {
                        Rect::from_center_size(
                            Pos2::new(rect.right() - w_like * 0.5 - 4.0, rect.center().y),
                            Vec2::splat(32.0),
                        )
                    } else {
                        Rect::from_center_size(
                            Pos2::new(rect.left() + w_art + w_num + w_title + w_artist + w_album + w_like * 0.5, rect.center().y),
                            Vec2::splat(26.0),
                        )
                    };
                    let like_resp = ui.interact(
                        like_rect,
                        ui.id().with(("row_like", track_idx)),
                        Sense::click(),
                    );
                    let row_hovered = resp.hovered() || like_resp.hovered();

                    if ui.is_rect_visible(rect) && compact_rows {
                        let painter = ui.painter();
                        if is_selected {
                            painter.rect_filled(rect, CornerRadius::same(8), theme.row_selected);
                        } else if row_hovered {
                            painter.rect_filled(rect, CornerRadius::same(8), theme.hover_fill);
                        }

                        let cy = rect.center().y;
                        let art_rect = Rect::from_center_size(
                            Pos2::new(rect.left() + 22.0, cy),
                            Vec2::splat(40.0),
                        );
                        ui_kit::paint_rounded_art(ui, art_rect, theme, art_tex.as_ref(), 6, Icon::MusicNote);
                        if is_playing && is_audio_playing {
                            painter.rect_filled(
                                art_rect,
                                CornerRadius::same(6),
                                Color32::from_black_alpha(120),
                            );
                            ui_kit::paint_mini_equalizer(painter, art_rect.center(), Color32::WHITE, now_time);
                        }

                        let text_left = art_rect.right() + 10.0;
                        let text_right = (like_rect.left() - 6.0).max(text_left + 40.0);
                        let title_rect = Rect::from_min_max(
                            Pos2::new(text_left, rect.top() + 7.0),
                            Pos2::new(text_right, cy + 1.0),
                        );
                        let sub_rect = Rect::from_min_max(
                            Pos2::new(text_left, cy + 1.0),
                            Pos2::new(text_right, rect.bottom() - 6.0),
                        );
                        let title_col = if is_playing {
                            theme.accent_text
                        } else {
                            theme.text_primary
                        };
                        painter.with_clip_rect(title_rect).text(
                            Pos2::new(title_rect.left(), title_rect.center().y),
                            Align2::LEFT_CENTER,
                            &track.title,
                            FontId::proportional(13.5),
                            title_col,
                        );
                        let artist_txt = if track.artist.is_empty() {
                            self.tr("unknown_artist")
                        } else {
                            &track.artist
                        };
                        let sub_line = format!("{} · {}", artist_txt, track.display_duration());
                        painter.with_clip_rect(sub_rect).text(
                            Pos2::new(sub_rect.left(), sub_rect.center().y),
                            Align2::LEFT_CENTER,
                            sub_line,
                            FontId::proportional(11.5),
                            theme.text_secondary,
                        );

                        if liked {
                            ui_kit::paint_icon(
                                painter,
                                like_rect.center(),
                                15.0,
                                Icon::HeartFilled,
                                theme.accent,
                            );
                        } else {
                            ui_kit::paint_icon(
                                painter,
                                like_rect.center(),
                                14.0,
                                Icon::Heart,
                                theme.text_muted,
                            );
                        }
                    } else if ui.is_rect_visible(rect) {
                        let painter = ui.painter();
                        if is_selected {
                            painter.rect_filled(rect, CornerRadius::same(7), theme.row_selected);
                        } else if row_hovered {
                            painter.rect_filled(rect, CornerRadius::same(7), theme.hover_fill);
                        }

                        let mut x = rect.left();
                        let cy = rect.center().y;

                        let art_rect = Rect::from_center_size(
                            Pos2::new(x + w_art * 0.5, cy),
                            Vec2::splat(30.0),
                        );
                        ui_kit::paint_rounded_art(ui, art_rect, theme, art_tex.as_ref(), 5, Icon::MusicNote);
                        x += w_art;

                        // Without the number column (All Songs), the play icon and
                        // equalizer would sit on the title, so overlay them on the art
                        let num_center = if show_num {
                            Pos2::new(x + 18.0, cy)
                        } else {
                            Pos2::new(x - w_art * 0.5, cy)
                        };
                        if is_playing && is_audio_playing {
                            ui_kit::paint_mini_equalizer(painter, num_center, theme.accent_text, now_time);
                        } else if row_hovered {
                            ui_kit::paint_icon(
                                painter,
                                num_center,
                                12.0,
                                Icon::Play,
                                if is_playing { theme.accent_text } else { theme.text_primary },
                            );
                        } else if show_num {
                            let num_s = track
                                .track_number
                                .map(|n| n.to_string())
                                .unwrap_or_else(|| (vis_row + 1).to_string());
                            painter.text(
                                num_center,
                                Align2::CENTER_CENTER,
                                num_s,
                                FontId::monospace(11.5),
                                if is_playing { theme.accent_text } else { theme.text_muted },
                            );
                        }
                        x += w_num;

                        let draw_cell = |x0: f32, w: f32, txt: &str, col: Color32, font: FontId| {
                            let cr = Rect::from_min_max(
                                Pos2::new(x0 + 8.0, rect.top()),
                                Pos2::new(x0 + w - 8.0, rect.bottom()),
                            );
                            painter.with_clip_rect(cr).text(
                                Pos2::new(cr.left(), cy),
                                Align2::LEFT_CENTER,
                                txt,
                                font,
                                col,
                            );
                        };

                        let title_col = if is_playing {
                            theme.accent_text
                        } else {
                            theme.text_primary
                        };
                        draw_cell(x, w_title, &track.title, title_col, FontId::proportional(13.0));
                        x += w_title;

                        let artist_txt = if track.artist.is_empty() { "—" } else { &track.artist };
                        draw_cell(x, w_artist, artist_txt, theme.text_secondary, FontId::proportional(12.5));
                        x += w_artist;

                        let album_txt = if track.album.is_empty() { "—" } else { &track.album };
                        draw_cell(x, w_album, album_txt, theme.text_muted, FontId::proportional(12.0));
                        x += w_album;

                        // Heart icon column
                        if liked {
                            ui_kit::paint_icon(
                                painter,
                                like_rect.center(),
                                13.0,
                                Icon::HeartFilled,
                                theme.accent,
                            );
                        } else if row_hovered {
                            ui_kit::paint_icon(
                                painter,
                                like_rect.center(),
                                13.0,
                                Icon::Heart,
                                theme.text_secondary,
                            );
                        }
                        x += w_like;

                        let fmt_rect = Rect::from_center_size(
                            Pos2::new(x + 24.0, cy),
                            Vec2::new(38.0, 18.0),
                        );
                        painter.rect_filled(fmt_rect, CornerRadius::same(4), theme.hover_fill);
                        painter.text(
                            fmt_rect.center(),
                            Align2::CENTER_CENTER,
                            &track.format,
                            FontId::monospace(9.5),
                            Color32::from_rgba_unmultiplied(255, 255, 255, 0xAA),
                        );
                        x += w_fmt;

                        if track.has_subtitles() {
                            let chip_txt: &str = if track.has_sidecar_subtitle {
                                "LRC"
                            } else {
                                self.tr("chip_lyrics")
                            };
                            let synced = track.has_synced_lyrics();
                            let chip_fg = Color32::from_rgba_unmultiplied(255, 255, 255, 0xAA);
                            let chip_bg = if synced {
                                theme.accent_tint
                            } else {
                                theme.hover_fill
                            };
                            let chip_font = FontId::proportional(9.5);
                            let chip_w = (ui
                                .fonts(|f| {
                                    f.layout_no_wrap(chip_txt.to_string(), chip_font, chip_fg)
                                        .size()
                                        .x
                                })
                                + 14.0)
                                .clamp(32.0, w_sub);
                            let sub_rect = Rect::from_center_size(
                                Pos2::new(x + 20.0, cy),
                                Vec2::new(chip_w, 18.0),
                            );
                            painter.rect_filled(sub_rect, CornerRadius::same(4), chip_bg);
                            painter.text(
                                sub_rect.center(),
                                Align2::CENTER_CENTER,
                                chip_txt,
                                FontId::proportional(9.5),
                                chip_fg,
                            );
                        }
                        x += w_sub;

                        painter.text(
                            Pos2::new(x + w_dur - 8.0, cy),
                            Align2::RIGHT_CENTER,
                            track.display_duration(),
                            FontId::monospace(11.5),
                            theme.text_muted,
                        );
                    }

                    if like_resp.clicked() {
                        like_toggle_path = Some(track.path.clone());
                    } else if resp.clicked() {
                        self.selected_track_idx = Some(track_idx);
                        play_requested = Some(track_idx);
                    }

                    let t_path = track.path.clone();
                    resp.context_menu(|ui| {
                        if ui.button(self.tr("btn_play")).clicked() {
                            play_requested = Some(track_idx);
                            ui.close_menu();
                        }
                        let like_lbl = if liked { self.tr("tip_unlike") } else { self.tr("menu_like_add") };
                        if ui.button(like_lbl).clicked() {
                            like_toggle_path = Some(t_path.clone());
                            ui.close_menu();
                        }
                        ui.menu_button(self.tr("tip_add_to_pl"), |ui| {
                            if playlists_snapshot.is_empty() {
                                if ui.button(self.tr("menu_new_pl")).clicked() {
                                    self.new_playlist_name.clear();
                                    self.pending_playlist_track = None;
                                    self.show_new_playlist_modal = true;
                                    ui.close_menu();
                                }
                            } else {
                                for (pi, pname) in &playlists_snapshot {
                                    let contains = self.playlists[*pi]
                                        .tracks
                                        .iter()
                                        .any(|t| paths_equal(t, &t_path));
                                    let label = if contains {
                                        format!("✓ {}", pname)
                                    } else {
                                        pname.clone()
                                    };
                                    if ui.button(label).clicked() {
                                        if contains {
                                            confirm_dup = Some((*pi, t_path.clone()));
                                        } else {
                                            add_to_pl = Some((*pi, t_path.clone()));
                                        }
                                        ui.close_menu();
                                    }
                                }
                            }
                        });
                        if let Some(pl_i) = playlist_idx {
                            if ui.button(self.tr("menu_remove_from_pl")).clicked() {
                                remove_from_pl = Some((pl_i, t_path.clone()));
                                ui.close_menu();
                            }
                        }
                        ui.separator();
                        if ui.button(self.tr("menu_view_metadata")).clicked() {
                            inspect_requested = Some((track_idx, false));
                            ui.close_menu();
                        }
                        if ui.button(self.tr("btn_edit_metadata")).clicked() {
                            inspect_requested = Some((track_idx, true));
                            ui.close_menu();
                        }
                        if ui.button(self.tr("menu_reveal_in_explorer")).clicked() {
                            reveal_path = Some(t_path.clone());
                            ui.close_menu();
                        }
                    });
                }
            });

        self.paint_scroll_fades(ui, &table_out, theme.bg_surface, 0.0, 0.0);

        if let Some(p) = like_toggle_path {
            self.toggle_like(&p);
        }
        if let Some((pi, p)) = add_to_pl {
            self.add_track_to_playlist(pi, &p, false);
        }
        if let Some((pi, p)) = confirm_dup {
            self.confirm_dup_pl = Some(pi);
            self.pending_playlist_track = Some(p);
        }
        if let Some((pi, p)) = remove_from_pl {
            self.remove_track_from_playlist(pi, &p);
        }
        if let Some(idx) = play_requested {
            self.play_track_index(idx);
        }
        if let Some((idx, edit)) = inspect_requested {
            self.open_metadata_for_track(idx, edit);
        }
        if let Some(p) = reveal_path {
            reveal_file_in_os(&p);
        }
    }

    fn open_metadata_for_track(&mut self, idx: usize, start_editing: bool) {
        self.selected_track_idx = Some(idx);
        if let Some(tr) = self.tracks.get(idx) {
            self.editing_meta_path = Some(tr.path.clone());
            self.meta_draft = EditableMetadata::from_track(tr);
            self.is_editing_meta = start_editing;
        }
        self.now_playing_expanded = false;
        self.right_panel_tab = RightPanelTab::Metadata;
        self.config.show_subtitle_panel = true;
        self.config.save();
    }

    fn draw_directories_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let mut add_folder = false;
        let mut open_add_cloud = false;
        let mut rescan = false;
        let mut delete_dir = false;
        let mut export_sync = false;
        let mut import_sync = false;
        let mut delete_cloud = false;

        let title_folders = self.tr("nav_folders");
        let sub_folders = self.tr("folders_sub");
        let lbl_add_folder = self.tr("btn_add_folder2");
        let lbl_add_cloud = self.tr("cloud_btn_add");
        let lbl_rescan = self.tr("btn_rescan2");
        let lbl_delete = self.tr("btn_delete");
        let empty_folders = self.tr("empty_folders");
        let badge_cloud_mount = self.tr("cloud_mount_badge");

        let title_cloud = self.tr("cloud_section_title");
        let sub_cloud = self.tr("cloud_section_sub");
        let lbl_sync_export = self.tr("sync_btn_export");
        let lbl_sync_import = self.tr("sync_btn_import");
        let empty_cloud = self.tr("cloud_empty");

        let band_w = if ui.available_width() < 500.0 { 12.0 } else { 20.0 };
        let mut band = Self::band_ui(ui, band_w);
        let dir_out = ScrollArea::vertical()
            .id_salt("directories_scroll")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(&mut band, |ui| {
                ui.add_space(16.0);
                let avail_w = ui.available_width();

                // Top section header: Folders
                let folders_title_w = ui
                    .painter()
                    .layout_no_wrap(
                        title_folders.to_string(),
                        FontId::proportional(22.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                    + 14.0;
                let mut top_btn_widths = vec![
                    ui_kit::measure_button_width(ui, lbl_add_folder, Some(Icon::Plus), 30.0),
                    ui_kit::measure_button_width(ui, lbl_add_cloud, Some(Icon::Plus), 30.0),
                    ui_kit::measure_button_width(ui, lbl_rescan, Some(Icon::Refresh), 30.0),
                ];
                if self.selected_dir_idx.is_some() {
                    top_btn_widths.push(ui_kit::measure_button_width(ui, lbl_delete, None, 30.0));
                }
                let folders_inline =
                    section_header_inline_fits(folders_title_w, &top_btn_widths, 8.0, 16.0, avail_w);

                if folders_inline {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(title_folders)
                                .size(22.0)
                                .strong()
                                .color(theme.text_primary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui_kit::button(
                                ui,
                                theme,
                                lbl_add_folder,
                                Some(Icon::Plus),
                                ButtonVariant::Primary,
                                30.0,
                            )
                            .clicked()
                            {
                                add_folder = true;
                            }
                            if ui_kit::button(
                                ui,
                                theme,
                                lbl_add_cloud,
                                Some(Icon::Plus),
                                ButtonVariant::Secondary,
                                30.0,
                            )
                            .clicked()
                            {
                                open_add_cloud = true;
                            }
                            if ui_kit::button(
                                ui,
                                theme,
                                lbl_rescan,
                                Some(Icon::Refresh),
                                ButtonVariant::Secondary,
                                30.0,
                            )
                            .clicked()
                            {
                                rescan = true;
                            }
                            if self.selected_dir_idx.is_some()
                                && ui_kit::button(
                                    ui,
                                    theme,
                                    lbl_delete,
                                    None,
                                    ButtonVariant::Destructive,
                                    30.0,
                                )
                                .clicked()
                            {
                                delete_dir = true;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(sub_folders)
                                .size(12.0)
                                .color(theme.text_secondary),
                        )
                        .wrap(),
                    );
                } else {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(title_folders)
                                .size(22.0)
                                .strong()
                                .color(theme.text_primary),
                        )
                        .wrap(),
                    );
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(sub_folders)
                                .size(12.0)
                                .color(theme.text_secondary),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        if ui_kit::button(
                            ui,
                            theme,
                            lbl_add_folder,
                            Some(Icon::Plus),
                            ButtonVariant::Primary,
                            30.0,
                        )
                        .clicked()
                        {
                            add_folder = true;
                        }
                        if ui_kit::button(
                            ui,
                            theme,
                            lbl_add_cloud,
                            Some(Icon::Plus),
                            ButtonVariant::Secondary,
                            30.0,
                        )
                        .clicked()
                        {
                            open_add_cloud = true;
                        }
                        if ui_kit::button(
                            ui,
                            theme,
                            lbl_rescan,
                            Some(Icon::Refresh),
                            ButtonVariant::Secondary,
                            30.0,
                        )
                        .clicked()
                        {
                            rescan = true;
                        }
                        if self.selected_dir_idx.is_some()
                            && ui_kit::button(
                                ui,
                                theme,
                                lbl_delete,
                                None,
                                ButtonVariant::Destructive,
                                30.0,
                            )
                            .clicked()
                        {
                            delete_dir = true;
                        }
                    });
                }

                ui.add_space(10.0);

                egui::Frame::NONE
                    .fill(theme.bg_elevated)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.config.directories.is_empty() {
                            ui.add_space(16.0);
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(empty_folders)
                                            .size(13.0)
                                            .color(theme.text_muted),
                                    )
                                    .wrap(),
                                );
                            });
                            ui.add_space(16.0);
                        } else {
                            for (i, dir) in self.config.directories.iter().enumerate() {
                                let selected = self.selected_dir_idx == Some(i);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 38.0),
                                    Sense::click(),
                                );
                                if selected {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(7),
                                        theme.row_selected,
                                    );
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(7),
                                        theme.hover_fill,
                                    );
                                }
                                ui_kit::paint_icon(
                                    ui.painter(),
                                    Pos2::new(rect.left() + 18.0, rect.center().y),
                                    15.0,
                                    Icon::Folder,
                                    if selected {
                                        theme.accent_text
                                    } else {
                                        theme.text_secondary
                                    },
                                );

                                let badge_rect = if crate::cloud::is_cloud_mount_path(dir) {
                                    let badge_font = FontId::proportional(10.5);
                                    let badge_galley = ui.painter().layout_no_wrap(
                                        badge_cloud_mount.to_string(),
                                        badge_font.clone(),
                                        theme.accent_text,
                                    );
                                    let badge_w = (badge_galley.size().x + 16.0)
                                        .min((rect.width() * 0.45).max(56.0));
                                    let br = Rect::from_min_size(
                                        Pos2::new(rect.right() - badge_w - 10.0, rect.center().y - 10.0),
                                        Vec2::new(badge_w, 20.0),
                                    );
                                    ui.painter().rect_filled(
                                        br,
                                        CornerRadius::same(5),
                                        theme.row_selected,
                                    );
                                    ui.painter().with_clip_rect(br).text(
                                        br.center(),
                                        Align2::CENTER_CENTER,
                                        badge_cloud_mount,
                                        badge_font,
                                        theme.accent_text,
                                    );
                                    Some(br)
                                } else {
                                    None
                                };

                                let path_str = dir.display().to_string();
                                let text_left = rect.left() + 38.0;
                                let text_right = badge_rect
                                    .map(|r| r.left() - 10.0)
                                    .unwrap_or(rect.right() - 12.0);
                                let text_clip = Rect::from_min_max(
                                    Pos2::new(text_left, rect.top()),
                                    Pos2::new(text_right.max(text_left), rect.bottom()),
                                );
                                let truncated = paint_single_line_truncated(
                                    ui.painter(),
                                    text_clip,
                                    text_left,
                                    rect.center().y,
                                    &path_str,
                                    FontId::proportional(13.0),
                                    theme.text_primary,
                                );
                                let clicked = resp.clicked();
                                if truncated {
                                    resp.on_hover_text(path_str);
                                }
                                if clicked {
                                    self.selected_dir_idx = Some(i);
                                    self.selected_cloud_idx = None;
                                }
                            }
                        }
                    });

                // Cloud storage sources section
                ui.add_space(18.0);
                let cloud_title_w = ui
                    .painter()
                    .layout_no_wrap(
                        title_cloud.to_string(),
                        FontId::proportional(16.0),
                        Color32::WHITE,
                    )
                    .size()
                    .x
                    + 12.0;
                let mut cloud_btn_widths = vec![
                    ui_kit::measure_button_width(ui, lbl_sync_export, None, 28.0),
                    ui_kit::measure_button_width(ui, lbl_sync_import, None, 28.0),
                ];
                if self.selected_cloud_idx.is_some() {
                    cloud_btn_widths.push(ui_kit::measure_button_width(ui, lbl_delete, None, 28.0));
                }
                let cloud_inline = section_header_inline_fits(
                    cloud_title_w,
                    &cloud_btn_widths,
                    8.0,
                    16.0,
                    avail_w,
                );

                if cloud_inline {
                    ui.horizontal(|ui| {
                        ui.label(
                            egui::RichText::new(title_cloud)
                                .size(16.0)
                                .strong()
                                .color(theme.text_primary),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            ui.spacing_mut().item_spacing.x = 8.0;
                            if ui_kit::button(
                                ui,
                                theme,
                                lbl_sync_export,
                                None,
                                ButtonVariant::Secondary,
                                28.0,
                            )
                            .clicked()
                            {
                                export_sync = true;
                            }
                            if ui_kit::button(
                                ui,
                                theme,
                                lbl_sync_import,
                                None,
                                ButtonVariant::Secondary,
                                28.0,
                            )
                            .clicked()
                            {
                                import_sync = true;
                            }
                            if self.selected_cloud_idx.is_some()
                                && ui_kit::button(
                                    ui,
                                    theme,
                                    lbl_delete,
                                    None,
                                    ButtonVariant::Destructive,
                                    28.0,
                                )
                                .clicked()
                            {
                                delete_cloud = true;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(sub_cloud)
                                .size(11.5)
                                .color(theme.text_secondary),
                        )
                        .wrap(),
                    );
                } else {
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(title_cloud)
                                .size(16.0)
                                .strong()
                                .color(theme.text_primary),
                        )
                        .wrap(),
                    );
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(sub_cloud)
                                .size(11.5)
                                .color(theme.text_secondary),
                        )
                        .wrap(),
                    );
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 6.0);
                        if ui_kit::button(
                            ui,
                            theme,
                            lbl_sync_import,
                            None,
                            ButtonVariant::Secondary,
                            28.0,
                        )
                        .clicked()
                        {
                            import_sync = true;
                        }
                        if ui_kit::button(
                            ui,
                            theme,
                            lbl_sync_export,
                            None,
                            ButtonVariant::Secondary,
                            28.0,
                        )
                        .clicked()
                        {
                            export_sync = true;
                        }
                        if self.selected_cloud_idx.is_some()
                            && ui_kit::button(
                                ui,
                                theme,
                                lbl_delete,
                                None,
                                ButtonVariant::Destructive,
                                28.0,
                            )
                            .clicked()
                        {
                            delete_cloud = true;
                        }
                    });
                }

                ui.add_space(8.0);
                egui::Frame::NONE
                    .fill(theme.bg_elevated)
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(egui::Margin::same(8))
                    .show(ui, |ui| {
                        ui.set_min_width(ui.available_width());
                        if self.config.cloud_sources.is_empty() {
                            ui.add_space(12.0);
                            ui.vertical_centered(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(empty_cloud)
                                            .size(12.5)
                                            .color(theme.text_muted),
                                    )
                                    .wrap(),
                                );
                            });
                            ui.add_space(12.0);
                        } else {
                            for (i, src) in self.config.cloud_sources.iter().enumerate() {
                                let selected = self.selected_cloud_idx == Some(i);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 44.0),
                                    Sense::click(),
                                );
                                if selected {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(7),
                                        theme.row_selected,
                                    );
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(7),
                                        theme.hover_fill,
                                    );
                                }
                                let kind_label = match src.kind {
                                    CloudSourceKind::WebDav => "WebDAV",
                                    CloudSourceKind::GoogleDrive => "Google Drive",
                                };
                                ui_kit::paint_icon(
                                    ui.painter(),
                                    Pos2::new(rect.left() + 18.0, rect.center().y),
                                    15.0,
                                    Icon::Folder,
                                    if selected {
                                        theme.accent_text
                                    } else {
                                        theme.accent
                                    },
                                );
                                let text_left = rect.left() + 38.0;
                                let text_right = (rect.right() - 12.0).max(text_left);
                                let text_clip = Rect::from_min_max(
                                    Pos2::new(text_left, rect.top()),
                                    Pos2::new(text_right, rect.bottom()),
                                );
                                let name_line = format!("{} ({kind_label})", src.name);
                                let loc_line = src.display_location();
                                let name_trunc = paint_single_line_truncated(
                                    ui.painter(),
                                    text_clip,
                                    text_left,
                                    rect.top() + 14.0,
                                    &name_line,
                                    FontId::proportional(13.0),
                                    theme.text_primary,
                                );
                                let loc_trunc = paint_single_line_truncated(
                                    ui.painter(),
                                    text_clip,
                                    text_left,
                                    rect.top() + 30.0,
                                    &loc_line,
                                    FontId::proportional(11.0),
                                    theme.text_muted,
                                );
                                let clicked = resp.clicked();
                                if name_trunc || loc_trunc {
                                    resp.on_hover_text(format!("{name_line}\n{loc_line}"));
                                }
                                if clicked {
                                    self.selected_cloud_idx = Some(i);
                                    self.selected_dir_idx = None;
                                }
                            }
                        }
                    });
                ui.add_space(16.0);
            });

        self.paint_scroll_fades(ui, &dir_out, theme.bg_surface, 0.0, 0.0);

        if add_folder {
            self.add_directory();
        }
        if open_add_cloud {
            self.cloud_draft_name.clear();
            self.cloud_draft_url.clear();
            self.cloud_draft_user.clear();
            self.cloud_draft_pass.clear();
            self.cloud_draft_client_id.clear();
            self.cloud_draft_client_secret.clear();
            self.cloud_draft_folder_id.clear();
            self.show_add_cloud_modal = true;
        }
        if rescan {
            self.start_rescan();
        }
        if delete_dir {
            if let Some(idx) = self.selected_dir_idx {
                if idx < self.config.directories.len() {
                    self.config.directories.remove(idx);
                    self.selected_dir_idx = None;
                    self.config.save();
                    self.start_rescan();
                }
            }
        }
        if export_sync {
            self.export_sync_data();
        }
        if import_sync {
            self.import_sync_data();
        }
        if delete_cloud {
            if let Some(idx) = self.selected_cloud_idx {
                if idx < self.config.cloud_sources.len() {
                    self.config.cloud_sources.remove(idx);
                    self.selected_cloud_idx = None;
                    self.config.save();
                    crate::cloud::set_active_sources(&self.config.cloud_sources);
                    self.start_rescan();
                }
            }
        }
    }

    fn draw_metadata_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let track_idx_opt = self.selected_track_idx.or(self.playing_track_idx);
        let track_opt = track_idx_opt.and_then(|i| self.tracks.get(i)).cloned();

        let Some(track) = track_opt else {
            ui.add_space(40.0);
            ui.vertical_centered(|ui| {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(self.tr("meta_empty_sub"))
                            .size(12.5)
                            .color(theme.text_secondary),
                    )
                    .wrap(),
                );
            });
            return;
        };
        let track_idx = track_idx_opt.unwrap();

        if self.editing_meta_path.as_ref() != Some(&track.path) {
            self.editing_meta_path = Some(track.path.clone());
            self.meta_draft = EditableMetadata::from_track(&track);
            self.is_editing_meta = false;
        }

        let mut save_requested = false;

        ui.horizontal(|ui| {
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                if self.is_editing_meta {
                    if ui_kit::button(ui, theme, self.tr("btn_save"), Some(Icon::Check), ButtonVariant::Primary, 26.0)
                        .clicked()
                    {
                        save_requested = true;
                    }
                    if ui_kit::button(ui, theme, self.tr("btn_cancel"), None, ButtonVariant::Secondary, 26.0).clicked() {
                        self.meta_draft = EditableMetadata::from_track(&track);
                        self.is_editing_meta = false;
                    }
                } else if ui_kit::button(
                    ui,
                    theme,
                    self.tr("btn_edit_tags"),
                    Some(Icon::Edit),
                    ButtonVariant::Primary,
                    26.0,
                )
                .clicked()
                {
                    self.meta_draft = EditableMetadata::from_track(&track);
                    self.is_editing_meta = true;
                }

                ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                    ui.vertical(|ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(&track.title)
                                    .size(13.5)
                                    .strong()
                                    .color(theme.text_primary),
                            )
                            .truncate(),
                        );
                        let artist_txt = if track.artist.is_empty() {
                            self.tr("unknown_artist")
                        } else {
                            track.artist.as_str()
                        };
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(artist_txt)
                                    .size(11.5)
                                    .color(theme.text_secondary),
                            )
                            .truncate(),
                        );
                    });
                });
            });
        });

        if save_requested {
            self.commit_metadata_edit(track_idx, &track.path);
            return;
        }

        ui.add_space(6.0);
        let query_lower = self.search_query.trim().to_lowercase();
        let metadata_out = ScrollArea::vertical()
            .id_salt("music_metadata_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.is_editing_meta {
                    ui.label(
                        egui::RichText::new(self.tr("meta_edit_warn"))
                            .size(12.0)
                            .strong()
                            .color(theme.accent_text),
                    );
                    ui.add_space(4.0);
                    egui::Frame::NONE
                        .fill(theme.bg_elevated)
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(egui::Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_min_width(ui.available_width());
                            ui.spacing_mut().item_spacing.y = 10.0;

                            let mut draw_field = |label: &str, val: &mut String, hint: &str| {
                                ui.horizontal(|ui| {
                                    let label_w = 84.0;
                                    ui.add_sized(
                                        [label_w, 26.0],
                                        egui::Label::new(
                                            egui::RichText::new(label)
                                                .size(11.5)
                                                .color(theme.text_secondary),
                                        )
                                        .truncate(),
                                    );
                                    let field_w = (ui.available_width() - 24.0).max(60.0);
                                    egui::Frame::NONE
                                        .fill(theme.bg_input)
                                        .corner_radius(CornerRadius::same(7))
                                        .inner_margin(egui::Margin::symmetric(10, 6))
                                        .show(ui, |ui| {
                                            ui.add(
                                                TextEdit::singleline(val)
                                                    .frame(false)
                                                    .desired_width(field_w)
                                                    .hint_text(hint),
                                            );
                                        });
                                });
                            };

                            let (f_title, h_title) = (self.tr("col_title"), self.tr("hint_title"));
                            let (f_artist, h_artist) = (self.tr("nav_artists"), self.tr("hint_artist"));
                            let (f_album, h_album) = (self.tr("nav_albums"), self.tr("hint_album"));
                            let f_albumartist = self.tr("field_albumartist");
                            let f_genre = self.tr("field_genre");
                            let (f_year, h_year) = (self.tr("field_year"), self.tr("hint_year"));
                            let (f_trackno, h_trackno) = (self.tr("field_trackno"), self.tr("hint_trackno"));
                            let f_composer = self.tr("field_composer");
                            let (f_comment, h_comment) = (self.tr("field_comment"), self.tr("hint_comment"));
                            draw_field(f_title, &mut self.meta_draft.title, h_title);
                            draw_field(f_artist, &mut self.meta_draft.artist, h_artist);
                            draw_field(f_album, &mut self.meta_draft.album, h_album);
                            draw_field(f_albumartist, &mut self.meta_draft.album_artist, f_albumartist);
                            draw_field(f_genre, &mut self.meta_draft.genre, f_genre);
                            draw_field(f_year, &mut self.meta_draft.year, h_year);
                            draw_field(f_trackno, &mut self.meta_draft.track_number, h_trackno);
                            draw_field(f_composer, &mut self.meta_draft.composer, f_composer);
                            draw_field(f_comment, &mut self.meta_draft.comment, h_comment);
                        });
                    ui.add_space(14.0);
                }

                let basic_rows: Vec<(String, String)> = vec![
                    (self.tr("col_title").into(), track.title.clone()),
                    (self.tr("nav_artists").into(), track.artist.clone()),
                    (self.tr("nav_albums").into(), track.album.clone()),
                    (self.tr("field_albumartist").into(), track.album_artist.clone()),
                    (self.tr("field_genre").into(), track.genre.clone()),
                    (self.tr("field_year").into(), track.year.map(|y| y.to_string()).unwrap_or_default()),
                    (self.tr("field_trackno").into(), track.track_number.map(|n| n.to_string()).unwrap_or_default()),
                    (self.tr("field_composer").into(), track.composer.clone()),
                    (self.tr("field_comment").into(), track.comment.clone()),
                    (self.tr("row_duration").into(), track.display_duration()),
                    (
                        self.tr("audio_props").into(),
                        format!(
                            "{}  ·  {}  ·  {}",
                            track.format,
                            track.bitrate_kbps.map(|b| format!("{} kbps", b)).unwrap_or_else(|| "-".into()),
                            track.sample_rate_hz.map(|s| format!("{:.1} kHz", s as f64 / 1000.0)).unwrap_or_else(|| "-".into()),
                        ),
                    ),
                    (self.tr("file_path").into(), track.path.to_string_lossy().into_owned()),
                ];

                Self::draw_metadata_card(ui, theme, self.tr("card_basic"), &basic_rows, &query_lower);
                ui.add_space(14.0);
                Self::draw_metadata_card(
                    ui,
                    theme,
                    &self.tr("card_raw_tags").replace("{count}", &track.all_tags.len().to_string()),
                    &track.all_tags,
                    &query_lower,
                );
            });
        // Right panel surface is bg_lyrics.
        self.paint_scroll_fades(ui, &metadata_out, theme.bg_lyrics, 0.0, 0.0);
    }

    fn commit_metadata_edit(&mut self, track_idx: usize, path: &Path) {
        let editing_playing = self
            .playing_track_idx
            .is_some_and(|pi| pi == track_idx);
        let prev_state = self.audio.state();
        let prev_pos = self.audio.position_secs();

        // Release Windows file lock before writing tags to the currently open audio file
        if editing_playing && prev_state != PlaybackState::Stopped {
            self.audio.stop();
        }

        let res = save_track_metadata(path, &self.meta_draft, self.lang());
        let mut final_path = path.to_path_buf();
        match res {
            Ok(mut updated) => {
                let lang = self.lang();
                if track_idx < self.tracks.len() {
                    let prev_added = self.tracks[track_idx].effective_added_secs();
                    if prev_added > 0 {
                        updated.added_secs = prev_added;
                    }
                    self.tracks[track_idx] = updated.clone();
                    // Canonical file name from the edited tags; renames audio + sidecar lyrics.
                    match rename_track_files(path, &updated, lang) {
                        Ok(dest) => {
                            if dest != path {
                                if let SubtitleSource::SidecarFile(p) = &self.subtitles.source {
                                    if p.parent() == path.parent()
                                        && p.file_stem() == path.file_stem()
                                    {
                                        if let Some(sub_ext) =
                                            p.extension().and_then(|e| e.to_str())
                                        {
                                            self.subtitles.source = SubtitleSource::SidecarFile(
                                                dest.with_extension(sub_ext),
                                            );
                                        }
                                    }
                                }
                                for pl in &mut self.playlists {
                                    let mut hit = false;
                                    for tp in &mut pl.tracks {
                                        if paths_equal(tp, path) {
                                            *tp = dest.clone();
                                            hit = true;
                                        }
                                    }
                                    if hit {
                                        let _ = save_playlist(pl, lang);
                                    }
                                }
                                if self
                                    .config
                                    .liked_paths
                                    .iter()
                                    .any(|p| paths_equal(p, path))
                                {
                                    for p in &mut self.config.liked_paths {
                                        if paths_equal(p, path) {
                                            *p = dest.clone();
                                        }
                                    }
                                    self.config.save();
                                    if self.config.likes_autosync {
                                        sync_favorites_wpl(&self.config.liked_paths);
                                    }
                                }
                                final_path = dest;
                            }
                            self.tracks[track_idx].path = final_path.clone();
                        }
                        Err(e) => {
                            self.show_toast(e);
                        }
                    }
                }
                self.meta_draft = EditableMetadata::from_track(&updated);
                self.is_editing_meta = false;
                self.album_art_path = None;
                self.art_cache.remove(path);
                self.rebuild_filter();
                save_library_cache_async(self.tracks.clone());
                self.home_dirty = true;
                self.schedule_analysis();
                self.schedule_musicolet_backup();

                if editing_playing && prev_state != PlaybackState::Stopped {
                    if self.audio.play_file(&final_path).is_ok() {
                        if prev_pos > 0.2 {
                            let _ = self.audio.seek(prev_pos);
                        }
                        if prev_state == PlaybackState::Paused {
                            self.audio.pause();
                        }
                    }
                }
                self.show_toast(self.tr("toast_meta_saved"));
            }
            Err(e) => {
                if editing_playing && prev_state != PlaybackState::Stopped {
                    if self.audio.play_file(path).is_ok() {
                        if prev_pos > 0.2 {
                            let _ = self.audio.seek(prev_pos);
                        }
                        if prev_state == PlaybackState::Paused {
                            self.audio.pause();
                        }
                    }
                }
                self.show_toast(e);
            }
        }
    }

    fn draw_metadata_card(
        ui: &mut Ui,
        theme: Theme,
        title: &str,
        rows: &[(String, String)],
        query_lower: &str,
    ) {
        ui.label(
            egui::RichText::new(title)
                .size(12.0)
                .strong()
                .color(theme.text_muted),
        );
        ui.add_space(6.0);
        egui::Frame::NONE
            .fill(theme.bg_elevated)
            .corner_radius(CornerRadius::same(10))
            .inner_margin(egui::Margin::same(10))
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                for (k, v) in rows {
                    if v.is_empty() {
                        continue;
                    }
                    let matches = !query_lower.is_empty()
                        && (k.to_lowercase().contains(query_lower)
                            || v.to_lowercase().contains(query_lower));
                    let bg = if matches { theme.accent_tint } else { Color32::TRANSPARENT };
                    let key_w = (ui.available_width() * 0.34).clamp(72.0, 136.0);
                    egui::Frame::NONE
                        .fill(bg)
                        .corner_radius(CornerRadius::same(6))
                        .inner_margin(egui::Margin::symmetric(8, 5))
                        .show(ui, |ui| {
                            ui.horizontal_top(|ui| {
                                ui.add_sized(
                                    [key_w, 16.0],
                                    egui::Label::new(
                                        egui::RichText::new(k).size(12.0).color(theme.text_secondary),
                                    )
                                    .truncate(),
                                );
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(v).size(12.5).color(theme.text_primary),
                                    )
                                    .wrap(),
                                );
                            });
                        });
                }
            });
    }

    /// Right panel card with Lyrics / Metadata tabs.
    fn draw_right_panel(&mut self, ui: &mut Ui, card: Rect) {
        let theme = self.theme;
        ui.painter()
            .rect_filled(card, CornerRadius::same(12), theme.bg_lyrics);

        let inner = card.shrink2(Vec2::new(18.0, 14.0));
        let mut panel_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        panel_ui.set_clip_rect(inner);
        panel_ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);

        panel_ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            if Self::panel_tab(
                ui,
                theme,
                self.tr("lyrics_title"),
                self.right_panel_tab == RightPanelTab::Lyrics,
            ) {
                self.right_panel_tab = RightPanelTab::Lyrics;
            }
            if Self::panel_tab(
                ui,
                theme,
                self.tr("nav_queue"),
                self.right_panel_tab == RightPanelTab::Queue,
            ) {
                self.right_panel_tab = RightPanelTab::Queue;
            }
            if Self::panel_tab(
                ui,
                theme,
                self.tr("nav_metadata"),
                self.right_panel_tab == RightPanelTab::Metadata,
            ) {
                self.right_panel_tab = RightPanelTab::Metadata;
            }
        });
        panel_ui.add_space(2.0);

        match self.right_panel_tab {
            RightPanelTab::Lyrics => self.draw_lyrics_body(&mut panel_ui, false, theme.bg_lyrics),
            RightPanelTab::Queue => self.draw_queue_view(&mut panel_ui),
            RightPanelTab::Metadata => self.draw_metadata_view(&mut panel_ui),
        }
    }

    /// Upcoming-tracks list: current track on top, then the exact playback
    /// order (the fixed shuffle queue when shuffle is enabled, otherwise the
    /// filtered list order). Click a row to play it.
    fn draw_queue_view(&mut self, ui: &mut Ui) {
        let theme = self.theme;
        let current = self.playing_track_idx;

        if self.config.shuffle {
            self.ensure_shuffle_queue();
        }

        let upcoming: Vec<(usize, usize)> = if self.config.shuffle {
            let path_map: HashMap<String, usize> = self
                .tracks
                .iter()
                .enumerate()
                .map(|(i, t)| (path_dedup_key(&t.path), i))
                .collect();
            let start = self.shuffle_queue.upcoming_start_pos();
            self.shuffle_queue
                .upcoming_paths()
                .iter()
                .enumerate()
                .filter_map(|(offset, p)| {
                    path_map
                        .get(&path_dedup_key(p))
                        .map(|&idx| (start + offset, idx))
                })
                .collect()
        } else {
            let slice = match current {
                Some(cur) => {
                    let pos = self.filtered_indices.iter().position(|&i| i == cur);
                    match pos {
                        Some(p) => &self.filtered_indices[p + 1..],
                        None => &self.filtered_indices[..],
                    }
                }
                None => &self.filtered_indices[..],
            };
            slice.iter().map(|&idx| (0, idx)).collect()
        };

        if let Some(cur) = current.and_then(|i| self.tracks.get(i)) {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(self.tr("queue_now_playing"))
                        .size(11.5)
                        .color(theme.text_muted),
                );
            });
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 8.0;
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&cur.title)
                            .size(13.0)
                            .strong()
                            .color(theme.accent_text),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(if cur.artist.is_empty() {
                            self.tr("unknown_artist")
                        } else {
                            &cur.artist
                        })
                        .size(11.5)
                        .color(theme.text_secondary),
                    )
                    .truncate(),
                );
            });
            ui.add_space(6.0);
        }

        if upcoming.is_empty() {
            ui.label(
                egui::RichText::new(self.tr("queue_empty"))
                    .size(12.0)
                    .color(theme.text_muted),
            );
            return;
        }

        let mut clicked_row: Option<(usize, usize)> = None;
        let row_h = 24.0;
        let queue_out = ScrollArea::vertical()
            .id_salt("queue_scroll")
            .auto_shrink([false, false])
            .show_rows(ui, row_h, upcoming.len(), |ui, row_range| {
                for n in row_range {
                    let (queue_pos, track_idx) = upcoming[n];
                    let Some(tr) = self.tracks.get(track_idx) else {
                        continue;
                    };
                    let (rect, resp) =
                        ui.allocate_exact_size(Vec2::new(ui.available_width(), row_h), Sense::click());
                    let resp = resp.on_hover_cursor(egui::CursorIcon::PointingHand);
                    if ui.is_rect_visible(rect) {
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(rect, CornerRadius::same(5), theme.hover_fill);
                        }
                        let num_txt = format!("{}", n + 1);
                        let num_w = 28.0_f32.max(
                            ui.painter()
                                .layout_no_wrap(
                                    num_txt.clone(),
                                    FontId::proportional(11.0),
                                    theme.text_muted,
                                )
                                .size()
                                .x
                                + 6.0,
                        );
                        ui.painter().text(
                            Pos2::new(rect.left() + 4.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            num_txt,
                            FontId::proportional(11.0),
                            theme.text_muted,
                        );
                        let dur_txt = format_duration(tr.duration_secs);
                        let dur_w = ui
                            .painter()
                            .layout_no_wrap(
                                dur_txt.clone(),
                                FontId::proportional(11.0),
                                theme.text_muted,
                            )
                            .size()
                            .x;
                        ui.painter().text(
                            Pos2::new(rect.right() - 4.0, rect.center().y),
                            Align2::RIGHT_CENTER,
                            dur_txt,
                            FontId::proportional(11.0),
                            theme.text_muted,
                        );
                        let title_left = rect.left() + 4.0 + num_w;
                        let title_right = (rect.right() - dur_w - 12.0).max(title_left);
                        let title_clip = Rect::from_min_max(
                            Pos2::new(title_left, rect.top()),
                            Pos2::new(title_right, rect.bottom()),
                        );
                        paint_single_line_truncated(
                            ui.painter(),
                            title_clip,
                            title_left,
                            rect.center().y,
                            &tr.title,
                            FontId::proportional(12.5),
                            theme.text_primary,
                        );
                    }
                    if resp.clicked() {
                        clicked_row = Some((queue_pos, track_idx));
                    }
                }
            });
        // Right panel surface is bg_lyrics.
        self.paint_scroll_fades(ui, &queue_out, theme.bg_lyrics, 0.0, 0.0);

        if let Some((queue_pos, track_idx)) = clicked_row {
            if self.config.shuffle {
                self.play_from_shuffle_queue(queue_pos);
            } else {
                self.play_track_index(track_idx);
            }
        }
    }

    fn panel_tab(ui: &mut Ui, theme: Theme, label: &str, selected: bool) -> bool {
        let font = FontId::proportional(13.5);
        let color = if selected {
            theme.text_primary
        } else {
            theme.text_secondary
        };
        let galley = ui.painter().layout_no_wrap(label.to_string(), font, color);
        let (rect, resp) =
            ui.allocate_exact_size(Vec2::new(galley.size().x + 20.0, 28.0), Sense::click());
        if ui.is_rect_visible(rect) {
            let painter = ui.painter();
            if resp.hovered() && !selected {
                painter.rect_filled(rect, CornerRadius::same(6), theme.hover_fill);
            }
            painter.galley(
                Pos2::new(
                    rect.center().x - galley.size().x * 0.5,
                    rect.center().y - galley.size().y * 0.5,
                ),
                galley,
                color,
            );
            if selected {
                let bar = Rect::from_center_size(
                    Pos2::new(rect.center().x, rect.bottom() - 1.0),
                    Vec2::new((rect.width() - 8.0).max(12.0), 2.0),
                );
                painter.rect_filled(bar, CornerRadius::same(1), theme.accent);
            }
        }
        resp.clicked()
    }

    /// Clean, Immersive Borderless Real-Time Lyrics Panel + Editor + Interactive Tap-to-Sync
    fn draw_lyrics_pane(&mut self, ui: &mut Ui, card: Rect) {
        let inner = card.shrink2(Vec2::new(18.0, 16.0));
        let mut lyr_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Min)),
        );
        lyr_ui.set_clip_rect(inner);
        lyr_ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
        self.draw_lyrics_body(&mut lyr_ui, true, self.theme.bg_surface);
    }

    fn reset_active_lyric(&mut self) {
        self.last_active_sub_idx = None;
    }

    fn draw_lyrics_body(&mut self, ui: &mut Ui, standalone: bool, fade_bg: Color32) {
        let theme = self.theme;
        // Lyrics are read-only display text: no text selection / I-beam cursor on hover.
        ui.style_mut().interaction.selectable_labels = false;
        // Real ExtraBold weight for the active lyric (embedded Pretendard).
        let lyric_bold = egui::FontFamily::Name("extra_bold".into());

        let pos_secs = self.current_position_secs();
        let total_secs = self.current_total_secs();
        let active_idx = self.subtitles.active_line_index_with_fallback(
            pos_secs,
            total_secs,
            self.subtitle_offset_ms,
        );
        const LYRIC_SCROLL_LEAD_SECS: f64 = 0.10;
        let scroll_idx = if self.config.auto_scroll_subtitles {
            self.subtitles.active_line_index_with_fallback(
                pos_secs + LYRIC_SCROLL_LEAD_SECS,
                total_secs,
                self.subtitle_offset_ms,
            )
        } else {
            active_idx
        };

        // Header: title + status dot + lyrics-source toggle (left) | font /
        // settings / tap-sync / edit buttons (right). The right group is
        // right-aligned, and on narrow panes its allocated rect can end up
        // smaller than the buttons, so they overflow leftward on top of the
        // left-hand content. Measure both sides and collapse left elements in
        // stages (status text -> dot only, toggle label -> icon, then title)
        // so the row always fits.
        let hdr_title = match self.lyrics_mode {
            LyricsMode::View if standalone => self.tr("lyrics_title"),
            LyricsMode::View => "",
            LyricsMode::Edit => self.tr("lyrics_edit"),
            LyricsMode::TapSync => self.tr("lyrics_tapsync"),
        };
        let is_view = self.lyrics_mode == LyricsMode::View;
        let (dot_col, status_txt) = if is_view {
            if self.is_fetching_lyrics {
                (theme.accent_text, self.tr("lyrics_fetching"))
            } else if self.subtitles.is_synced {
                (theme.green, self.tr("lyrics_synced"))
            } else if !self.subtitles.is_empty() {
                (theme.text_muted, self.tr("lyrics_plain"))
            } else {
                (theme.text_muted, "")
            }
        } else {
            (theme.text_muted, "")
        };
        // Toggle between online/cached lyrics and the file's embedded metadata lyrics.
        let toggle: Option<(&'static str, Icon, &'static str)> = if is_view {
            self.playing_track_idx
                .and_then(|i| self.tracks.get(i))
                .and_then(|track| {
                    let has_embedded = track
                        .embedded_lyrics
                        .as_ref()
                        .is_some_and(|l| !l.trim().is_empty());
                    let showing_embedded = matches!(
                        self.subtitles.source,
                        SubtitleSource::EmbeddedSynced | SubtitleSource::EmbeddedUnsynced
                    );
                    // While showing embedded lyrics, only offer the toggle when an
                    // online/cached version exists to switch back to.
                    let can_toggle = has_embedded
                        && (!showing_embedded
                            || lrc_cache_file_for(&track.path).is_file()
                            || track.has_sidecar_subtitle);
                    can_toggle.then(|| {
                        if showing_embedded {
                            (
                                self.tr("lyrics_toggle_online"),
                                Icon::Refresh,
                                self.tr("tip_lyrics_toggle_online"),
                            )
                        } else {
                            (
                                self.tr("lyrics_toggle_embedded"),
                                Icon::Lyrics,
                                self.tr("tip_lyrics_toggle_embedded"),
                            )
                        }
                    })
                })
        } else {
            None
        };

        // Pick the widest header tier that fits: 0 full, 1 compact, 2 minimal.
        let sp = ui.spacing().item_spacing.x;
        let galley_w = |txt: &str, size: f32| {
            ui.painter()
                .layout_no_wrap(txt.to_string(), FontId::proportional(size), Color32::WHITE)
                .size()
                .x
        };
        // Right group: A-/A+ text buttons + three 28px icon buttons + six px gaps.
        let right_w = ui_kit::measure_button_width(ui, "A-", None, 28.0)
            + ui_kit::measure_button_width(ui, "A+", None, 28.0)
            + 3.0 * 28.0
            + 4.0 * 6.0;
        // +10 slack: the bold-synthesized title renders slightly wider than regular.
        let title_w = if hdr_title.is_empty() {
            0.0
        } else {
            galley_w(hdr_title, 16.0) + 10.0
        };
        let has_status = is_view && !status_txt.is_empty();
        let mut full: Vec<f32> = Vec::new();
        if title_w > 0.0 {
            full.extend_from_slice(&[title_w, 4.0]);
        }
        if has_status {
            full.extend_from_slice(&[8.0, galley_w(status_txt, 11.0)]);
        }
        if let Some((label, icon, _)) = toggle {
            full.push(ui_kit::measure_button_width(ui, label, Some(icon), 24.0));
        }
        let mut compact: Vec<f32> = Vec::new();
        if title_w > 0.0 {
            compact.extend_from_slice(&[title_w, 4.0]);
        }
        if has_status {
            compact.push(8.0); // dot only; the status text moves to its tooltip
        }
        if toggle.is_some() {
            compact.push(24.0); // icon-only toggle
        }
        let minimal: Vec<f32> = if toggle.is_some() { vec![24.0] } else { vec![] };
        let tier = lyrics_header_tier(
            [&full, &compact, &minimal],
            sp,
            right_w,
            ui.available_width(),
        );

        ui.horizontal(|ui| {
            if tier != 2 && title_w > 0.0 {
                ui.label(
                    egui::RichText::new(hdr_title)
                        .size(16.0)
                        .strong()
                        .color(theme.text_primary),
                );
                ui.add_space(4.0);
            }
            if is_view {
                if has_status && tier != 2 {
                    let (dr, dot_resp) = ui.allocate_exact_size(Vec2::splat(8.0), Sense::hover());
                    ui.painter().circle_filled(dr.center(), 3.2, dot_col);
                    if tier == 0 {
                        ui.label(egui::RichText::new(status_txt).size(11.0).color(theme.text_muted))
                            .on_hover_text(self.subtitles.source.label(self.lang()));
                    } else {
                        dot_resp.on_hover_text(self.subtitles.source.label(self.lang()));
                    }
                }
                if let Some((label, icon, tip)) = toggle {
                    let clicked = if tier == 0 {
                        ui_kit::button(ui, theme, label, Some(icon), ButtonVariant::Secondary, 24.0)
                            .on_hover_text(tip)
                            .clicked()
                    } else {
                        ui_kit::icon_button(ui, theme, icon, false, 24.0, 12.0)
                            .on_hover_text(tip)
                            .clicked()
                    };
                    if clicked {
                        self.toggle_embedded_lyrics();
                    }
                }
            }

            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                // Font size steppers (rightmost), shared by panel and expanded view.
                if ui_kit::button(ui, theme, "A-", None, ButtonVariant::Secondary, 28.0)
                    .on_hover_text(self.tr("lyrics_font_size"))
                    .clicked()
                {
                    self.config.subtitle_font_size =
                        (self.config.subtitle_font_size - 2.0).max(14.0);
                    self.config.save();
                }
                if ui_kit::button(ui, theme, "A+", None, ButtonVariant::Secondary, 28.0)
                    .on_hover_text(self.tr("lyrics_font_size"))
                    .clicked()
                {
                    self.config.subtitle_font_size =
                        (self.config.subtitle_font_size + 2.0).min(30.0);
                    self.config.save();
                }
                if ui_kit::icon_button(
                    ui,
                    theme,
                    Icon::Sliders,
                    self.show_lyrics_settings,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_lyrics_settings"))
                .clicked()
                {
                    self.show_lyrics_settings = !self.show_lyrics_settings;
                }
                if ui_kit::icon_button(
                    ui,
                    theme,
                    Icon::SyncTap,
                    self.lyrics_mode == LyricsMode::TapSync,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_tapsync"))
                .clicked()
                {
                    if self.lyrics_mode == LyricsMode::TapSync {
                        self.lyrics_mode = LyricsMode::View;
                    } else {
                        self.enter_tap_sync_mode(None);
                    }
                }
                if ui_kit::icon_button(
                    ui,
                    theme,
                    Icon::Edit,
                    self.lyrics_mode == LyricsMode::Edit,
                    28.0,
                    14.0,
                )
                .on_hover_text(self.tr("tip_lyrics_edit"))
                .clicked()
                {
                    if self.lyrics_mode == LyricsMode::Edit {
                        self.lyrics_mode = LyricsMode::View;
                    } else {
                        self.enter_lyrics_edit_mode();
                    }
                }
            });
        });

        // Collapsible Settings Drawer
        if self.show_lyrics_settings {
            egui::Frame::NONE
                .fill(theme.bg_elevated)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(12))
                .show(ui, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0);

                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                        if ui_kit::button(ui, theme, self.tr("btn_online_sync"), None, ButtonVariant::Primary, 26.0)
                            .clicked()
                        {
                            self.trigger_online_lyrics_fetch();
                        }
                        if !self.subtitles.is_empty() && self.playing_track_idx.is_some() {
                            if ui_kit::button(
                                ui,
                                theme,
                                self.tr("btn_save_meta"),
                                Some(Icon::Check),
                                ButtonVariant::Secondary,
                                26.0,
                            )
                            .on_hover_text(self.tr("tip_save_meta"))
                            .clicked()
                            {
                                let mut sub_copy = self.subtitles.clone();
                                if sub_copy.is_synced && self.subtitle_offset_ms != 0 {
                                    sub_copy.file_offset_ms += self.subtitle_offset_ms;
                                }
                                let _ = self.save_lyrics_to_metadata(sub_copy);
                            }
                        }
                        if self.subtitles.is_synced
                            && !matches!(self.subtitles.source, SubtitleSource::SidecarFile(_))
                        {
                            if ui_kit::button(ui, theme, self.tr("btn_save_lrc"), None, ButtonVariant::Secondary, 26.0)
                                .clicked()
                            {
                                if let Some(p) = self
                                    .playing_track_idx
                                    .and_then(|i| self.tracks.get(i))
                                    .map(|t| t.path.clone())
                                {
                                    match save_lrc_sidecar(&p, &self.subtitles, self.lang()) {
                                        Ok(saved) => {
                                            self.subtitles.source = SubtitleSource::SidecarFile(saved);
                                            if let Some(ti) = self.playing_track_idx {
                                                self.tracks[ti].has_sidecar_subtitle = true;
                                                save_library_cache_async(self.tracks.clone());
                                            }
                                            self.show_toast(self.tr("toast_lrc_saved_edit"));
                                        }
                                        Err(e) => self.show_toast(e),
                                    }
                                }
                            }
                        }
                        if ui_kit::button(ui, theme, self.tr("btn_open_file"), None, ButtonVariant::Secondary, 26.0)
                            .clicked()
                        {
                            self.load_manual_subtitle();
                        }
                    });

                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        ui.label(egui::RichText::new(self.tr("lyrics_autoscroll")).size(11.5).color(theme.text_secondary));
                        if ui_kit::toggle_switch(ui, theme, &mut self.config.auto_scroll_subtitles).clicked() {
                            self.config.save();
                        }
                        ui.add_space(10.0);
                        ui.label(egui::RichText::new(self.tr("lyrics_autosync")).size(11.5).color(theme.text_secondary));
                        if ui_kit::toggle_switch(ui, theme, &mut self.config.auto_fetch_synced_lyrics).clicked() {
                            self.config.save();
                        }
                    });

                    ui.horizontal_wrapped(|ui| {
                        ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                        ui.label(
                            egui::RichText::new(
                                self.tr("sync_offset").replace(
                                    "{offset}",
                                    &format!("{:+}", self.subtitle_offset_ms),
                                ),
                            )
                                .size(11.5)
                                .color(theme.text_secondary),
                        );
                        if ui_kit::button(ui, theme, "-0.5s", None, ButtonVariant::Secondary, 24.0).clicked() {
                            self.subtitle_offset_ms -= 500;
                        }
                        if ui_kit::button(ui, theme, "-0.1s", None, ButtonVariant::Secondary, 24.0).clicked() {
                            self.subtitle_offset_ms -= 100;
                        }
                        if ui_kit::button(ui, theme, "0", None, ButtonVariant::Secondary, 24.0).clicked() {
                            self.subtitle_offset_ms = 0;
                        }
                        if ui_kit::button(ui, theme, "+0.1s", None, ButtonVariant::Secondary, 24.0).clicked() {
                            self.subtitle_offset_ms += 100;
                        }
                        if ui_kit::button(ui, theme, "+0.5s", None, ButtonVariant::Secondary, 24.0).clicked() {
                            self.subtitle_offset_ms += 500;
                        }
                    });
                });
        }

        // Mode 1: Lyrics Editor
        if self.lyrics_mode == LyricsMode::Edit {
            let editor_hint = self.tr("editor_placeholder");
            ui.label(
                egui::RichText::new(self.tr("editor_guide"))
                    .size(11.5)
                    .color(theme.text_secondary),
            );
            // Reserve the exact height the button row below needs: it wraps on
            // narrow panes, and the editor frame adds 20px of inner margin plus
            // 8px item spacing. The pane clips overflow, so under-reserving cuts
            // the buttons off.
            let btn_specs: [(&str, Option<Icon>); 3] = [
                (self.tr("btn_save_metadata"), Some(Icon::Check)),
                (self.tr("btn_save_lrc"), None),
                (self.tr("btn_cancel"), None),
            ];
            let avail_w = ui.available_width();
            let mut btn_rows = 1usize;
            let mut used_w = 0.0f32;
            for (label, icon) in btn_specs {
                let w = ui_kit::measure_button_width(ui, label, icon, 30.0);
                if used_w > 0.0 && used_w + 8.0 + w > avail_w {
                    btn_rows += 1;
                    used_w = w;
                } else {
                    used_w += if used_w > 0.0 { 8.0 } else { 0.0 } + w;
                }
            }
            let btn_row_h = btn_rows as f32 * 30.0 + (btn_rows as f32 - 1.0) * 8.0;
            let editor_h = (ui.available_height() - 28.0 - btn_row_h).max(120.0);
            egui::Frame::NONE
                .fill(theme.bg_input)
                .corner_radius(CornerRadius::same(10))
                .inner_margin(egui::Margin::same(10))
                .show(ui, |ui| {
                    ui.set_min_size(Vec2::new(ui.available_width(), editor_h));
                    let lyrics_editor_out = ScrollArea::vertical()
                        .id_salt("lyrics_editor_scroll")
                        .max_height(editor_h - 4.0)
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            ui.add(
                                TextEdit::multiline(&mut self.lyrics_editor_text)
                                    .frame(false)
                                    .desired_width(ui.available_width())
                                    .desired_rows(12)
                                    .hint_text(editor_hint),
                            );
                        });
                    // The editor frame fills bg_input; stay inside the frame.
                    self.paint_scroll_fades(ui, &lyrics_editor_out, theme.bg_input, 0.0, 0.0);
                });

            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                if ui_kit::button(
                    ui,
                    theme,
                    self.tr("btn_save_metadata"),
                    Some(Icon::Check),
                    ButtonVariant::Primary,
                    30.0,
                )
                .on_hover_text(self.tr("tip_save_metadata"))
                .clicked()
                {
                    let parsed = SubtitleTrack::parse_from_editor_text(&self.lyrics_editor_text);
                    if self.save_lyrics_to_metadata(parsed) {
                        self.lyrics_mode = LyricsMode::View;
                    }
                }
                if ui_kit::button(ui, theme, self.tr("btn_save_lrc"), None, ButtonVariant::Secondary, 30.0)
                    .clicked()
                {
                    let mut parsed = SubtitleTrack::parse_from_editor_text(&self.lyrics_editor_text);
                    if let Some(idx) = self.playing_track_idx {
                        if let Some(audio_path) = self.tracks.get(idx).map(|t| t.path.clone()) {
                            match save_lyrics_sidecar(&audio_path, &parsed, self.lang()) {
                                Ok(saved) => {
                                    parsed.source = SubtitleSource::SidecarFile(saved);
                                    self.tracks[idx].has_sidecar_subtitle = true;
                                    save_library_cache_async(self.tracks.clone());
                                    self.show_toast(self.tr("toast_lrc_saved_tap"));
                                }
                                Err(e) => {
                                    self.show_toast(e);
                                    return;
                                }
                            }
                        }
                    }
                    self.subtitles = parsed;
                    self.subtitle_offset_ms = 0;
                    self.reset_active_lyric();
                    self.lyrics_mode = LyricsMode::View;
                }
                if ui_kit::button(ui, theme, self.tr("btn_cancel"), None, ButtonVariant::Ghost, 30.0).clicked() {
                    self.lyrics_mode = LyricsMode::View;
                }
            });
            return;
        }

        // Mode 2: Interactive Tap-to-Sync
        if self.lyrics_mode == LyricsMode::TapSync {
            ui.label(
                egui::RichText::new(self.tr("tapsync_guide"))
                    .size(11.5)
                    .color(theme.text_secondary),
            );
            ui.horizontal_wrapped(|ui| {
                ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                if ui_kit::button(
                    ui,
                    theme,
                    self.tr("btn_stamp"),
                    Some(Icon::SyncTap),
                    ButtonVariant::Primary,
                    30.0,
                )
                .clicked()
                {
                    let cur = self.tap_sync_cursor;
                    self.stamp_tap_sync_at(cur);
                }
                if ui_kit::button(ui, theme, self.tr("btn_prev_line"), None, ButtonVariant::Secondary, 30.0).clicked() {
                    self.tap_sync_cursor = self.tap_sync_cursor.saturating_sub(1);
                }
                if ui_kit::button(ui, theme, self.tr("btn_reset"), None, ButtonVariant::Secondary, 30.0).clicked() {
                    for item in &mut self.tap_sync_lines {
                        item.0 = None;
                    }
                    self.tap_sync_cursor = 0;
                }
                if ui_kit::button(
                    ui,
                    theme,
                    self.tr("btn_save_metadata"),
                    Some(Icon::Check),
                    ButtonVariant::Primary,
                    30.0,
                )
                .on_hover_text(self.tr("tip_save_synced"))
                .clicked()
                {
                    self.save_tap_sync_result(true);
                    return;
                }
                if ui_kit::button(ui, theme, self.tr("btn_save_lrc"), None, ButtonVariant::Secondary, 30.0)
                    .clicked()
                {
                    self.save_tap_sync_result(false);
                    return;
                }
                if ui_kit::button(ui, theme, self.tr("btn_cancel"), None, ButtonVariant::Ghost, 30.0).clicked() {
                    self.lyrics_mode = LyricsMode::View;
                    return;
                }
            });

            if self.tap_sync_lines.is_empty() {
                ui.add_space(30.0);
                ui.vertical_centered(|ui| {
                    ui.label(
                        egui::RichText::new(self.tr("tapsync_empty"))
                            .size(12.5)
                            .color(theme.text_muted),
                    );
                    ui.add_space(10.0);
                    if ui_kit::button(ui, theme, self.tr("btn_goto_editor"), Some(Icon::Edit), ButtonVariant::Secondary, 30.0)
                        .clicked()
                    {
                        self.enter_lyrics_edit_mode();
                    }
                });
                return;
            }

            let should_scroll_tap = self.tap_sync_cursor != self.last_tap_sync_cursor;
            let mut clicked_row: Option<usize> = None;
            let cursor = self.tap_sync_cursor;

            // Fixed-width cell for the timestamp column: reserve the worst-case
            // width (unstamped "--:--.--" placeholder vs 3-digit-minute
            // "000:00.00") so stamping a line never shifts the lyrics column.
            let ts_font = FontId::new(11.5, egui::FontFamily::Proportional);
            let ts_cell_w = ui
                .painter()
                .layout_no_wrap("--:--.--".to_string(), ts_font.clone(), Color32::WHITE)
                .size()
                .x
                .max(
                    ui.painter()
                        .layout_no_wrap("000:00.00".to_string(), ts_font, Color32::WHITE)
                        .size()
                        .x,
                );

            let tap_sync_out = ScrollArea::vertical()
                .id_salt("tap_sync_scroll")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 4.0;
                    for (i, (ts_opt, txt)) in self.tap_sync_lines.iter().enumerate() {
                        let is_cur = i == cursor;
                        let bg = if is_cur {
                            theme.accent_tint
                        } else {
                            theme.bg_elevated.gamma_multiply(0.45)
                        };
                        let resp = egui::Frame::NONE
                            .fill(bg)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(egui::Margin::symmetric(10, 7))
                            .show(ui, |ui| {
                                ui.set_min_width(ui.available_width());
                                ui.horizontal_top(|ui| {
                                    ui.spacing_mut().item_spacing.x = 10.0;
                                    let ts_lbl = ts_opt
                                        .map(|t| format_timestamp(t))
                                        .unwrap_or_else(|| "--:--.--".to_string());
                                    // Time cell keeps its own fixed width, separate
                                    // from the lyrics column, so stamping a line
                                    // (or digit-width changes) never shifts the text.
                                    ui.horizontal(|ui| {
                                        ui.set_width(ts_cell_w);
                                        ui.label(
                                            egui::RichText::new(ts_lbl)
                                                .size(11.5)
                                                .color(if ts_opt.is_some() {
                                                    theme.accent_text
                                                } else {
                                                    theme.text_muted
                                                }),
                                        );
                                    });
                                    let family = if is_cur {
                                        lyric_bold.clone()
                                    } else {
                                        egui::FontFamily::Proportional
                                    };
                                    let mut rt = egui::RichText::new(txt).font(FontId::new(13.5, family)).color(if is_cur {
                                        theme.text_primary
                                    } else {
                                        theme.text_secondary
                                    });
                                    if is_cur {
                                        rt = rt.strong();
                                    }
                                    ui.add(egui::Label::new(rt).wrap());
                                });
                            })
                            .response;

                        if resp.interact(Sense::click()).clicked() {
                            clicked_row = Some(i);
                        }
                        if is_cur && should_scroll_tap {
                            resp.scroll_to_me_animation(
                                Some(Align::Center),
                                egui::style::ScrollAnimation::new(900.0, egui::Rangef::new(0.16, 0.26)),
                            );
                        }
                    }
                    ui.add_space(24.0);
                });
                self.paint_scroll_fades(ui, &tap_sync_out, fade_bg, 0.0, 0.0);

            self.last_tap_sync_cursor = self.tap_sync_cursor;
            if let Some(i) = clicked_row {
                self.stamp_tap_sync_at(i);
            }
            return;
        }

        // Mode 3: Normal Lyrics View
        if self.subtitles.is_empty() {
            ui.add_space(50.0);
            ui.vertical_centered(|ui| {
                let (ic_r, _) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::hover());
                ui.painter()
                    .rect_filled(ic_r, CornerRadius::same(10), theme.hover_fill);
                ui_kit::paint_icon(ui.painter(), ic_r.center(), 18.0, Icon::Lyrics, theme.text_muted);
                ui.add_space(12.0);
                let title = if self.is_fetching_lyrics {
                    self.tr("empty_fetching")
                } else if self.playing_track_idx.is_some() {
                    self.tr("empty_no_lyrics")
                } else {
                    self.tr("empty_no_track")
                };
                ui.label(
                    egui::RichText::new(title)
                        .size(14.0)
                        .strong()
                        .color(theme.text_secondary),
                );
                if self.playing_track_idx.is_some() && !self.is_fetching_lyrics {
                    ui.add_space(16.0);
                    let btn_h = 32.0;
                    let w1 = ui_kit::measure_button_width(ui, self.tr("btn_find_online"), None, btn_h);
                    let w2 = ui_kit::measure_button_width(ui, self.tr("btn_manual_input"), Some(Icon::Edit), btn_h);
                    let w3 = ui_kit::measure_button_width(ui, self.tr("btn_open_file"), None, btn_h);
                    let btn_w = w1.max(w2).max(w3).max(168.0).min(ui.available_width());

                    ui.vertical_centered(|ui| {
                        ui.spacing_mut().item_spacing.y = 8.0;
                        if ui_kit::button_sized(
                            ui,
                            theme,
                            self.tr("btn_find_online"),
                            None,
                            ButtonVariant::Primary,
                            btn_h,
                            Some(btn_w),
                        )
                        .clicked()
                        {
                            self.trigger_online_lyrics_fetch();
                        }
                        if ui_kit::button_sized(
                            ui,
                            theme,
                            self.tr("btn_manual_input"),
                            Some(Icon::Edit),
                            ButtonVariant::Secondary,
                            btn_h,
                            Some(btn_w),
                        )
                        .clicked()
                        {
                            self.enter_lyrics_edit_mode();
                        }
                        if ui_kit::button_sized(
                            ui,
                            theme,
                            self.tr("btn_open_file"),
                            None,
                            ButtonVariant::Secondary,
                            btn_h,
                            Some(btn_w),
                        )
                        .clicked()
                        {
                            self.load_manual_subtitle();
                        }
                    });
                }
            });
            self.last_active_sub_idx = active_idx;
            return;
        }

        let should_scroll =
            self.config.auto_scroll_subtitles && scroll_idx != self.last_active_sub_idx;
        let mut seek_to: Option<f64> = None;
        let active_font_size = self.config.subtitle_font_size + 2.0;
        let inactive_font_size = (self.config.subtitle_font_size - 4.5).max(13.5);

        let scroll_out = ui
            .scope(|ui| {
                ui.style_mut().visuals.widgets.active.fg_stroke.color = theme.text_primary;
                ScrollArea::vertical()
                    .id_salt("music_lyrics_timeline")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(20.0);
                        ui.spacing_mut().item_spacing.y = 8.0;

                        for (i, line) in self.subtitles.lines.iter().enumerate() {
                            let is_active = active_idx == Some(i);
                            let is_past = active_idx.is_some_and(|a| i < a);

                            let fg = if is_active {
                                if theme.dark { Color32::WHITE } else { Color32::BLACK }
                            } else if is_past {
                                theme.text_muted.gamma_multiply(0.75)
                            } else {
                                theme.text_secondary.gamma_multiply(0.85)
                            };

                            let row_resp = egui::Frame::NONE
                                .fill(Color32::TRANSPARENT)
                                .corner_radius(CornerRadius::same(8))
                                .inner_margin(egui::Margin {
                                    left: 10,
                                    right: 14,
                                    top: 7,
                                    bottom: 7,
                                })
                                .show(ui, |ui| {
                                    ui.set_min_width(ui.available_width());
                                    let txt = if line.text.is_empty() { "· · ·" } else { &line.text };
                                    let family = if is_active {
                                        lyric_bold.clone()
                                    } else {
                                        egui::FontFamily::Proportional
                                    };
                                    let mut rt = egui::RichText::new(txt)
                                        .font(FontId::new(
                                            if is_active { active_font_size } else { inactive_font_size },
                                            family,
                                        ))
                                        .color(fg);
                                    if is_active {
                                        rt = rt.strong();
                                    }
                                    ui.add(egui::Label::new(rt).wrap());
                                })
                                .response;

                            if self.subtitles.is_synced
                                && row_resp.interact(Sense::click()).clicked()
                            {
                                // Plain lines without a timestamp are not seek targets.
                                if let Some(start) = line.start_secs {
                                    seek_to = Some(start);
                                }
                            }
                            if scroll_idx == Some(i) && should_scroll {
                                row_resp.scroll_to_me_animation(
                                    Some(Align::Center),
                                    egui::style::ScrollAnimation::new(
                                        900.0,
                                        egui::Rangef::new(0.16, 0.26),
                                    ),
                                );
                            }
                        }
                        ui.add_space(40.0);
                    })
            })
            .inner;

        self.last_active_sub_idx = scroll_idx;
        if let Some(target_secs) = seek_to {
            if let Err(e) = self.audio.seek(target_secs) {
                self.show_toast(e);
            }
        }

        let scroll_rect = scroll_out.inner_rect;
        if scroll_rect.height() > 70.0 {
            let max_scroll = (scroll_out.content_size.y - scroll_rect.height()).max(0.0);
            let top_strength = (scroll_out.state.offset.y / 20.0).clamp(0.0, 1.0);
            let bot_strength = ((max_scroll - scroll_out.state.offset.y) / 20.0).clamp(0.0, 1.0);
            // Leave the scrollbar gutter uncovered so the fade only softens lyrics text.
            let fade_right = (scroll_rect.right() - 10.0).max(scroll_rect.left());
            let top_h = 28.0_f32.min(scroll_rect.height() * 0.25);
            let bot_h = 32.0_f32.min(scroll_rect.height() * 0.25);

            // Content is clipped with clip_rect_margin outside inner_rect, so extend fades past it.
            let clip_margin = ui.visuals().clip_rect_margin;
            let fade_top = (scroll_rect.top() - clip_margin).max(ui.clip_rect().top());
            let fade_bottom = (scroll_rect.bottom() + clip_margin).min(ui.clip_rect().bottom());
            let top_fade = Rect::from_min_max(
                Pos2::new(scroll_rect.left(), fade_top),
                Pos2::new(fade_right, scroll_rect.top() + top_h),
            );
            let bot_fade = Rect::from_min_max(
                Pos2::new(scroll_rect.left(), scroll_rect.bottom() - bot_h),
                Pos2::new(fade_right, fade_bottom),
            );
            ui_kit::paint_edge_fade(ui.painter(), top_fade, fade_bg, true, top_strength);
            ui_kit::paint_edge_fade(ui.painter(), bot_fade, fade_bg, false, bot_strength);
        }
    }

    /// Expanded Now Playing View: Left = Large Cover Art & Track Info, Right = Full Lyrics Stage
    fn draw_expanded_now_playing(&mut self, ui: &mut Ui, body_rect: Rect) {
        if body_rect.width() < 720.0 {
            self.draw_expanded_now_playing_mobile(ui, body_rect);
            return;
        }
        let theme = self.theme;
        let card = Rect::from_min_max(
            Pos2::new(body_rect.left() + 12.0, body_rect.top() + 0.0),
            Pos2::new(body_rect.right() - 12.0, body_rect.bottom() - 12.0),
        );
        ui.painter()
            .rect_filled(card, CornerRadius::same(12), theme.bg_surface);

        let gap = 12.0;
        let pane_w = ((card.width() - gap) * 0.5).max(0.0);
        let left_rect = Rect::from_min_max(
            card.min,
            Pos2::new(card.left() + pane_w, card.bottom()),
        );
        let right_rect = Rect::from_min_max(
            Pos2::new(left_rect.right() + gap, card.top()),
            card.max,
        );

        // Left Pane: Collapse button + Centered Large Album Cover + Title + Artist + Actions
        let left_inner = left_rect.shrink2(Vec2::new(24.0, 18.0));
        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left_inner)
                .layout(Layout::top_down(Align::Min)),
        );
        left_ui.set_clip_rect(left_inner);
        // Shrink the vertical rhythm on short windows so the transport row stays visible.
        let vscale = (left_inner.height() / 520.0).clamp(0.55, 1.0);
        left_ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0 * vscale);

        let mut open_artist: Option<String> = None;
        let mut open_album: Option<(String, String)> = None;

        left_ui.horizontal(|ui| {
            if ui_kit::button(
                ui,
                theme,
                self.tr("btn_collapse"),
                Some(Icon::ChevronDown),
                ButtonVariant::Ghost,
                28.0,
            )
            .clicked()
            {
                self.now_playing_expanded = false;
            }
        });

        let playing_track_idx = self.playing_track_idx;
        let playing_track = playing_track_idx.and_then(|i| self.tracks.get(i)).cloned();
        let is_playing = self.audio.state() == PlaybackState::Playing;

        // Fixed vertical cost: collapse row + title/artist/album + actions +
        // seek + transport rows plus their paddings (~334 at full scale).
        let fixed_h = 334.0 * vscale;
        // Art grows to fill whatever space the pane has left, on both axes.
        let art_size = (left_inner.width() - 40.0)
            .min(left_inner.height() - fixed_h)
            .max(80.0);

        left_ui.add_space(((left_inner.height() - art_size - fixed_h) * 0.30).max(0.0));
        left_ui.vertical_centered(|ui| {
            let (art_rect, _) = ui.allocate_exact_size(Vec2::splat(art_size), Sense::hover());
            // Prefer the original-resolution cover; fall back to 512px, then cached thumbnail.
            let art = self
                .album_art_full
                .as_ref()
                .or(self.album_art.as_ref())
                .or_else(|| {
                    self.album_art_path
                        .as_ref()
                        .and_then(|p| self.art_cache.get(p).and_then(|o| o.as_ref()))
                });
            if art.is_some() {
                ui_kit::paint_rounded_art(ui, art_rect, theme, art, 14, Icon::MusicNote);
            } else {
                ui_kit::paint_album_tile(
                    ui,
                    art_rect,
                    theme,
                    None,
                    is_playing,
                    playing_track.is_some(),
                    ui.ctx().input(|i| i.time),
                );
            }

            ui.add_space(16.0 * vscale);
            if let Some(ref tr) = playing_track {
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(&tr.title)
                            .size(22.0)
                            .strong()
                            .color(theme.text_primary),
                    )
                    .wrap(),
                );
                let has_artist = !tr.artist.is_empty();
                let artist_txt = if has_artist {
                    tr.artist.as_str()
                } else {
                    self.tr("unknown_artist")
                };
                let artist_resp = ui
                    .add(
                        egui::Label::new(
                            egui::RichText::new(artist_txt)
                                .size(15.0)
                                .color(theme.text_secondary),
                        )
                        .wrap()
                        .sense(if has_artist { Sense::click() } else { Sense::hover() }),
                    )
                    .on_hover_cursor(if has_artist {
                        egui::CursorIcon::PointingHand
                    } else {
                        egui::CursorIcon::Default
                    });
                if artist_resp.clicked() && has_artist {
                    if let Some(name) = Self::split_artists(artist_txt).first() {
                        open_artist = Some(name.clone());
                    }
                }
                if !tr.album.is_empty() {
                    let album_lbl = Self::track_album_label(tr, self.lang());
                    let album_resp = ui
                        .add(
                            egui::Label::new(
                                egui::RichText::new(album_lbl)
                                    .size(12.5)
                                    .color(theme.text_muted),
                            )
                            .wrap()
                            .sense(Sense::click()),
                        )
                        .on_hover_cursor(egui::CursorIcon::PointingHand);
                    if album_resp.clicked() {
                        let (alb, aa) = tr.album_identity();
                        open_album = Some((alb.to_string(), aa.to_string()));
                    }
                }

                ui.add_space(8.0 * vscale);
                let liked = self.is_liked(&tr.path);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    let edit_w = ui_kit::measure_button_width(
                        ui,
                        self.tr("btn_edit_metadata"),
                        Some(Icon::Edit),
                        30.0,
                    );
                    let total_btns_w = 32.0 + 10.0 + edit_w + 10.0 + 28.0;
                    ui.add_space(((ui.available_width() - total_btns_w) * 0.5).max(0.0));
                    if ui_kit::icon_button(
                        ui,
                        theme,
                        if liked { Icon::HeartFilled } else { Icon::Heart },
                        liked,
                        32.0,
                        16.0,
                    )
                    .on_hover_text(if liked { self.tr("tip_unlike") } else { self.tr("tip_like") })
                    .clicked()
                    {
                        self.toggle_like(&tr.path);
                    }

                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("btn_edit_metadata"),
                        Some(Icon::Edit),
                        ButtonVariant::Secondary,
                        30.0,
                    )
                    .clicked()
                    {
                        if let Some(ti) = playing_track_idx {
                            self.open_metadata_for_track(ti, true);
                        }
                    }

                    self.draw_add_to_playlist_button(
                        ui,
                        theme,
                        &tr.path,
                        "expanded_add_to_playlist",
                    );
                });

                ui.add_space(10.0 * vscale);
                // Seek bar spans 1.2x the album art width, never wider than the pane.
                let seek_w = (art_size * 1.2).min(left_inner.width());
                ui.horizontal(|ui| {
                    // Center it like the album art and transport row below
                    ui.add_space(((ui.available_width() - seek_w) * 0.5).max(0.0));
                    self.draw_seek_bar(ui, theme, seek_w);
                });
                ui.add_space(4.0 * vscale);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    let row_w = 40.0 * 5.0 + 12.0 * 4.0;
                    ui.add_space(((ui.available_width() - row_w) * 0.5).max(0.0));
                    self.draw_transport_controls(ui, theme, 40.0, 12.0);
                });
            } else {
                ui.label(
                    egui::RichText::new(self.tr("player_empty_title"))
                        .size(18.0)
                        .strong()
                        .color(theme.text_secondary),
                );
            }
        });

        if let Some(name) = open_artist {
            self.active_view = ActiveView::ArtistDetail(name);
            self.artist_open_album = None;
            self.now_playing_expanded = false;
            self.rebuild_filter();
        } else if let Some((name, album_artist)) = open_album {
            self.album_detail_from_recent = false;
            self.active_view = ActiveView::AlbumDetail(name, album_artist);
            self.now_playing_expanded = false;
            self.rebuild_filter();
        }

        // Right Pane: Full-height Lyrics Stage
        self.draw_lyrics_pane(ui, right_rect);
    }

    /// Single-column Expanded Now Playing for narrow / mobile viewports (`width < 720px`)
    /// with a segmented Player | Lyrics switcher at the top.
    fn draw_expanded_now_playing_mobile(&mut self, ui: &mut Ui, body_rect: Rect) {
        let theme = self.theme;
        let card = Rect::from_min_max(
            Pos2::new(body_rect.left() + 8.0, body_rect.top() + 2.0),
            Pos2::new(body_rect.right() - 8.0, body_rect.bottom() - 8.0),
        );
        ui.painter()
            .rect_filled(card, CornerRadius::same(14), theme.bg_surface);

        let header_h = 44.0;
        let header_rect = Rect::from_min_max(
            Pos2::new(card.left() + 12.0, card.top() + 8.0),
            Pos2::new(card.right() - 12.0, card.top() + 8.0 + header_h),
        );
        let content_rect = Rect::from_min_max(
            Pos2::new(card.left(), header_rect.bottom() + 4.0),
            card.max,
        );

        let mut hdr_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(header_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        if ui_kit::icon_button(
            &mut hdr_ui,
            theme,
            Icon::ChevronDown,
            false,
            32.0,
            16.0,
        )
        .on_hover_text(self.tr("btn_collapse"))
        .clicked()
        {
            self.now_playing_expanded = false;
        }

        // Centered Player / Lyrics segmented tabs
        let tab_w = 180.0_f32.min((header_rect.width() - 80.0).max(120.0));
        let tab_rect = Rect::from_center_size(header_rect.center(), Vec2::new(tab_w, 32.0));
        let mut tab_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(tab_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        let half_w = (tab_w - 6.0) * 0.5;
        tab_ui.spacing_mut().item_spacing.x = 6.0;
        let player_active = self.mobile_expanded_tab == MobileExpandedTab::Player;
        if tab_ui
            .add_sized(
                Vec2::new(half_w, 30.0),
                egui::Button::new(
                    egui::RichText::new(self.tr("nav_all"))
                        .size(12.0)
                        .strong()
                        .color(if player_active { Color32::WHITE } else { theme.text_secondary }),
                )
                .fill(if player_active { theme.accent } else { theme.bg_elevated })
                .corner_radius(CornerRadius::same(8)),
            )
            .clicked()
        {
            self.mobile_expanded_tab = MobileExpandedTab::Player;
        }
        let lyrics_active = self.mobile_expanded_tab == MobileExpandedTab::Lyrics;
        if tab_ui
            .add_sized(
                Vec2::new(half_w, 30.0),
                egui::Button::new(
                    egui::RichText::new(self.tr("tab_lyrics"))
                        .size(12.0)
                        .strong()
                        .color(if lyrics_active { Color32::WHITE } else { theme.text_secondary }),
                )
                .fill(if lyrics_active { theme.accent } else { theme.bg_elevated })
                .corner_radius(CornerRadius::same(8)),
            )
            .clicked()
        {
            self.mobile_expanded_tab = MobileExpandedTab::Lyrics;
        }

        if self.mobile_expanded_tab == MobileExpandedTab::Lyrics {
            self.draw_lyrics_pane(ui, content_rect);
            return;
        }

        let inner = content_rect.shrink2(Vec2::new(20.0, 10.0));
        let mut player_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(Layout::top_down(Align::Center)),
        );
        player_ui.set_clip_rect(inner);
        let vscale = (inner.height() / 480.0).clamp(0.55, 1.0);
        player_ui.spacing_mut().item_spacing = Vec2::new(8.0, 10.0 * vscale);

        let playing_track_idx = self.playing_track_idx;
        let playing_track = playing_track_idx.and_then(|i| self.tracks.get(i)).cloned();
        let is_playing = self.audio.state() == PlaybackState::Playing;

        let fixed_h = 270.0 * vscale;
        let art_size = (inner.width() - 24.0)
            .min(inner.height() - fixed_h)
            .clamp(96.0, 320.0);

        player_ui.add_space(((inner.height() - art_size - fixed_h) * 0.25).max(4.0));
        let (art_rect, _) = player_ui.allocate_exact_size(Vec2::splat(art_size), Sense::hover());
        let art = self
            .album_art_full
            .as_ref()
            .or(self.album_art.as_ref())
            .or_else(|| {
                self.album_art_path
                    .as_ref()
                    .and_then(|p| self.art_cache.get(p).and_then(|o| o.as_ref()))
            });
        if art.is_some() {
            ui_kit::paint_rounded_art(&player_ui, art_rect, theme, art, 14, Icon::MusicNote);
        } else {
            ui_kit::paint_album_tile(
                &player_ui,
                art_rect,
                theme,
                None,
                is_playing,
                playing_track.is_some(),
                player_ui.ctx().input(|i| i.time),
            );
        }

        player_ui.add_space(12.0 * vscale);
        let mut open_artist: Option<String> = None;
        let mut open_album: Option<(String, String)> = None;

        if let Some(ref tr) = playing_track {
            player_ui.add(
                egui::Label::new(
                    egui::RichText::new(&tr.title)
                        .size(19.0)
                        .strong()
                        .color(theme.text_primary),
                )
                .truncate(),
            );
            let has_artist = !tr.artist.is_empty();
            let artist_txt = if has_artist {
                tr.artist.as_str()
            } else {
                self.tr("unknown_artist")
            };
            let artist_resp = player_ui.add(
                egui::Label::new(
                    egui::RichText::new(artist_txt)
                        .size(14.0)
                        .color(theme.text_secondary),
                )
                .truncate()
                .sense(if has_artist { Sense::click() } else { Sense::hover() }),
            );
            if artist_resp.clicked() && has_artist {
                if let Some(name) = Self::split_artists(artist_txt).first() {
                    open_artist = Some(name.clone());
                }
            }
            if !tr.album.is_empty() {
                let album_lbl = Self::track_album_label(tr, self.lang());
                if player_ui
                    .add(
                        egui::Label::new(
                            egui::RichText::new(album_lbl)
                                .size(12.0)
                                .color(theme.text_muted),
                        )
                        .truncate()
                        .sense(Sense::click()),
                    )
                    .clicked()
                {
                    let (alb, aa) = tr.album_identity();
                    open_album = Some((alb.to_string(), aa.to_string()));
                }
            }

            player_ui.add_space(6.0 * vscale);
            let liked = self.is_liked(&tr.path);
            player_ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let total_btns_w = 34.0 + 12.0 + 34.0 + 12.0 + 28.0;
                ui.add_space(((ui.available_width() - total_btns_w) * 0.5).max(0.0));
                if ui_kit::icon_button(
                    ui,
                    theme,
                    if liked { Icon::HeartFilled } else { Icon::Heart },
                    liked,
                    34.0,
                    17.0,
                )
                .clicked()
                {
                    self.toggle_like(&tr.path);
                }
                if ui_kit::icon_button(ui, theme, Icon::Edit, false, 34.0, 15.0)
                    .on_hover_text(self.tr("btn_edit_metadata"))
                    .clicked()
                {
                    if let Some(ti) = playing_track_idx {
                        self.open_metadata_for_track(ti, true);
                    }
                }
                self.draw_add_to_playlist_button(
                    ui,
                    theme,
                    &tr.path,
                    "mobile_expanded_add_to_playlist",
                );
            });

            player_ui.add_space(8.0 * vscale);
            let seek_w = (inner.width() - 8.0).max(160.0);
            player_ui.horizontal(|ui| {
                ui.add_space(((ui.available_width() - seek_w) * 0.5).max(0.0));
                self.draw_seek_bar(ui, theme, seek_w);
            });
            player_ui.add_space(6.0 * vscale);
            player_ui.horizontal(|ui| {
                let btn_sz = if inner.width() < 340.0 { 36.0 } else { 42.0 };
                let gap = if inner.width() < 340.0 { 8.0 } else { 12.0 };
                ui.spacing_mut().item_spacing.x = gap;
                let row_w = btn_sz * 5.0 + gap * 4.0;
                ui.add_space(((ui.available_width() - row_w) * 0.5).max(0.0));
                self.draw_transport_controls(ui, theme, btn_sz, gap);
            });
        } else {
            player_ui.label(
                egui::RichText::new(self.tr("player_empty_title"))
                    .size(16.0)
                    .strong()
                    .color(theme.text_secondary),
            );
        }

        if let Some(name) = open_artist {
            self.active_view = ActiveView::ArtistDetail(name);
            self.artist_open_album = None;
            self.now_playing_expanded = false;
            self.rebuild_filter();
        } else if let Some((name, album_artist)) = open_album {
            self.album_detail_from_recent = false;
            self.active_view = ActiveView::AlbumDetail(name, album_artist);
            self.now_playing_expanded = false;
            self.rebuild_filter();
        }
    }

    fn draw_add_to_playlist_button(
        &mut self,
        ui: &mut Ui,
        theme: Theme,
        track_path: &Path,
        id_salt: &str,
    ) {
        let pl_resp = ui_kit::icon_button(ui, theme, Icon::Plus, false, 28.0, 14.0)
            .on_hover_text(self.tr("tip_add_to_pl"));
        let pl_popup_id = pl_resp.id.with(id_salt);
        if pl_resp.clicked() {
            ui.memory_mut(|mem| mem.toggle_popup(pl_popup_id));
        }
        let playlists_snapshot: Vec<(usize, String, bool)> = self
            .playlists
            .iter()
            .enumerate()
            .map(|(i, p)| {
                (
                    i,
                    p.name.clone(),
                    p.tracks.iter().any(|t| paths_equal(t, track_path)),
                )
            })
            .collect();
        let mut add_to_pl: Option<usize> = None;
        let mut confirm_dup: Option<usize> = None;
        let mut open_new_playlist = false;
        egui::popup::popup_above_or_below_widget(
            ui,
            pl_popup_id,
            &pl_resp,
            egui::AboveOrBelow::Above,
            egui::popup::PopupCloseBehavior::CloseOnClickOutside,
            |pui| {
                pui.set_min_width(200.0);
                if playlists_snapshot.is_empty() {
                    pui.label(self.tr("pl_popup_empty"));
                } else {
                    for (pi, pname, contains) in &playlists_snapshot {
                        let icon = if *contains { Some(Icon::Check) } else { None };
                        if ui_kit::button(pui, theme, pname, icon, ButtonVariant::Ghost, 26.0)
                            .clicked()
                        {
                            if *contains {
                                confirm_dup = Some(*pi);
                            } else {
                                add_to_pl = Some(*pi);
                            }
                        }
                    }
                }
                pui.separator();
                if pui.button(self.tr("menu_new_pl")).clicked() {
                    open_new_playlist = true;
                }
            },
        );
        if let Some(pi) = add_to_pl {
            self.add_track_to_playlist(pi, track_path, false);
        }
        if let Some(pi) = confirm_dup {
            self.confirm_dup_pl = Some(pi);
            self.pending_playlist_track = Some(track_path.to_path_buf());
        }
        if open_new_playlist {
            ui.memory_mut(|mem| mem.toggle_popup(pl_popup_id));
            self.new_playlist_name.clear();
            self.pending_playlist_track = Some(track_path.to_path_buf());
            self.show_new_playlist_modal = true;
        }
    }

    fn draw_transport_controls(
        &mut self,
        ui: &mut Ui,
        theme: Theme,
        size: f32,
        gap: f32,
    ) {
        ui.spacing_mut().item_spacing.x = gap;
        if ui_kit::transport_button(
            ui,
            theme,
            Icon::Shuffle,
            false,
            self.config.shuffle,
            size,
        )
        .on_hover_text(self.tr("tip_shuffle"))
        .clicked()
        {
            self.config.shuffle = !self.config.shuffle;
            if self.config.shuffle {
                let anchor = self
                    .playing_track_idx
                    .and_then(|i| self.tracks.get(i))
                    .map(|t| t.path.clone());
                self.build_shuffle_queue_from_filtered(anchor.as_deref(), None);
            } else {
                self.shuffle_queue.clear();
            }
            self.config.save();
            crate::cloud::set_active_sources(&self.config.cloud_sources);
        }

        if ui_kit::transport_button(ui, theme, Icon::Prev, false, false, size)
            .on_hover_text(self.tr("tip_prev"))
            .clicked()
        {
            self.play_prev();
        }

        let play_icon = if self.audio.state() == PlaybackState::Playing {
            Icon::Pause
        } else {
            Icon::Play
        };
        if ui_kit::transport_button(ui, theme, play_icon, true, false, size)
            .on_hover_text(self.tr("tip_play_pause"))
            .clicked()
        {
            self.toggle_play_pause_or_start();
        }

        if ui_kit::transport_button(ui, theme, Icon::Next, false, false, size)
            .on_hover_text(self.tr("tip_next"))
            .clicked()
        {
            self.play_next(false);
        }

        let rep_icon = if self.config.repeat_mode == RepeatMode::One {
            Icon::RepeatOne
        } else {
            Icon::Repeat
        };
        let rep_tip = match self.config.repeat_mode {
            RepeatMode::Off => self.tr("repeat_off"),
            RepeatMode::All => self.tr("repeat_all"),
            RepeatMode::One => self.tr("repeat_one"),
        };
        if ui_kit::transport_button(
            ui,
            theme,
            rep_icon,
            false,
            self.config.repeat_mode != RepeatMode::Off,
            size,
        )
        .on_hover_text(rep_tip)
        .clicked()
        {
            self.config.repeat_mode = match self.config.repeat_mode {
                RepeatMode::Off => RepeatMode::All,
                RepeatMode::All => RepeatMode::One,
                RepeatMode::One => RepeatMode::Off,
            };
            self.config.save();
            crate::cloud::set_active_sources(&self.config.cloud_sources);
        }
    }

    fn draw_seek_bar(&mut self, ui: &mut Ui, theme: Theme, width: f32) {
        let pos_secs = self.current_position_secs();
        let total_secs = self.current_total_secs();
        ui.spacing_mut().item_spacing.x = 8.0;
        let time_w = 42.0;
        let slider_w = (width - time_w * 2.0 - 16.0).max(80.0);

        let (el_rect, _) = ui.allocate_exact_size(Vec2::new(time_w, 18.0), Sense::hover());
        ui.painter().text(
            Pos2::new(el_rect.right(), el_rect.center().y),
            Align2::RIGHT_CENTER,
            format_duration(pos_secs),
            FontId::proportional(11.0),
            theme.text_secondary,
        );

        let mut seek_val = pos_secs;
        let max_seek = if total_secs > 0.0 { total_secs } else { 1.0 };
        let (resp, changed) =
            ui_kit::modern_slider(ui, theme, &mut seek_val, 0.0, max_seek, slider_w);
        if resp.dragged() {
            self.is_seeking = true;
            self.seek_preview_secs = seek_val;
        } else if resp.drag_stopped() || (resp.clicked() && changed) {
            self.is_seeking = false;
            if total_secs > 0.0 {
                if let Err(e) = self.audio.seek(seek_val) {
                    self.show_toast(e);
                }
            }
        } else if !resp.is_pointer_button_down_on() {
            self.is_seeking = false;
        }

        let (tot_rect, _) = ui.allocate_exact_size(Vec2::new(time_w, 18.0), Sense::hover());
        ui.painter().text(
            Pos2::new(tot_rect.left(), tot_rect.center().y),
            Align2::LEFT_CENTER,
            format_duration(total_secs),
            FontId::proportional(11.0),
            theme.text_muted,
        );
    }

    /// Sleek Bottom Now Playing Bar (Click Left Info Area to Expand Cover + Lyrics)
    fn draw_player_bar(&mut self, ui: &mut Ui, bar_rect: Rect) {
        let theme = self.theme;
        let playing_track = self.playing_track_idx.and_then(|i| self.tracks.get(i)).cloned();

        ui.painter().rect_filled(bar_rect, CornerRadius::ZERO, theme.bg_shell);

        let inner = bar_rect.shrink2(Vec2::new(14.0, 10.0));
        let show_vol_slider = inner.width() >= 760.0;
        let left_w = if inner.width() < 860.0 {
            (inner.width() * 0.27).clamp(160.0, 230.0)
        } else {
            (inner.width() * 0.29).clamp(210.0, 330.0)
        };
        let right_w = if show_vol_slider {
            left_w
        } else {
            (inner.width() * 0.18).clamp(108.0, 160.0)
        };
        let center_w = (inner.width() - left_w - right_w - 24.0).max(200.0);

        let left_rect = Rect::from_min_size(inner.min, Vec2::new(left_w, inner.height()));
        let center_rect = Rect::from_min_size(
            Pos2::new(left_rect.right() + 12.0, inner.top()),
            // Taller than inner so the transport row can sit on the bar's
            // center line while the seek row tucks in below it.
            Vec2::new(center_w, inner.height() + 20.0),
        );
        let right_rect = Rect::from_min_size(
            Pos2::new(center_rect.right() + 12.0, inner.top()),
            Vec2::new((inner.right() - (center_rect.right() + 12.0)).max(96.0), inner.height()),
        );

        // Left: Clickable Album Artwork Tile + Track Info + Like / Playlist Buttons
        let like_btn_w = if playing_track.is_some() { 68.0 } else { 0.0 };
        let info_click_rect = Rect::from_min_max(
            left_rect.min,
            Pos2::new(left_rect.right() - like_btn_w - 4.0, left_rect.bottom()),
        );
        let info_resp = ui.interact(
            info_click_rect,
            Id::new("now_playing_expand_trigger"),
            Sense::click(),
        );
        if info_resp.hovered() {
            ui.painter().rect_filled(
                info_click_rect.expand(4.0),
                CornerRadius::same(8),
                theme.hover_fill,
            );
        }
        let info_hover = info_resp.clone().on_hover_text(if self.now_playing_expanded {
            self.tr("tip_collapse_bar")
        } else {
            self.tr("tip_expand_bar")
        });
        if info_hover.clicked() {
            self.now_playing_expanded = !self.now_playing_expanded;
        }

        let mut left_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(info_click_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        left_ui.set_clip_rect(info_click_rect);
        left_ui.spacing_mut().item_spacing = Vec2::new(12.0, 4.0);
        // Track title/artist are display-only: no text selection / I-beam cursor on hover.
        left_ui.style_mut().interaction.selectable_labels = false;
        {
            let art_size = inner.height() - 8.0;
            let (art_rect, _) = left_ui.allocate_exact_size(Vec2::splat(art_size), Sense::hover());
            let bar_art = self.album_art.as_ref().or_else(|| {
                self.album_art_path
                    .as_ref()
                    .and_then(|p| self.art_cache.get(p).and_then(|o| o.as_ref()))
            });
            ui_kit::paint_album_tile(
                &left_ui,
                art_rect,
                theme,
                bar_art,
                self.audio.state() == PlaybackState::Playing,
                playing_track.is_some(),
                left_ui.ctx().input(|i| i.time),
            );

            // Vertically center the two-line title block against the cover.
            let title_font = FontId::proportional(13.5);
            let sub_font = FontId::proportional(11.5);
            let text_h =
                left_ui.fonts(|f| f.row_height(&title_font) + f.row_height(&sub_font)) + 3.0;
            left_ui.vertical(|ui| {
                ui.spacing_mut().item_spacing.y = 3.0;
                ui.add_space(((art_size - text_h) / 2.0).max(0.0));
                let (t_title, t_sub) = if let Some(ref tr) = playing_track {
                    let sub = if tr.artist.is_empty() {
                        tr.format.clone()
                    } else {
                        format!("{} · {}", tr.artist, tr.format)
                    };
                    (tr.title.clone(), sub)
                } else {
                    (self.tr("player_empty_title").to_string(), self.tr("player_empty_sub").to_string())
                };
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(t_title)
                            .size(13.5)
                            .strong()
                            .color(theme.text_primary),
                    )
                    .truncate(),
                );
                ui.add(
                    egui::Label::new(
                        egui::RichText::new(t_sub)
                            .size(11.5)
                            .color(theme.text_secondary),
                    )
                    .truncate(),
                );
            });
        }

        if let Some(ref tr) = playing_track {
            let heart_rect = Rect::from_min_max(
                Pos2::new(info_click_rect.right() + 4.0, left_rect.top()),
                left_rect.max,
            );
            let mut heart_ui = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(heart_rect)
                    .layout(Layout::left_to_right(Align::Center)),
            );
            heart_ui.spacing_mut().item_spacing.x = 6.0;
            let liked = self.is_liked(&tr.path);
            if ui_kit::icon_button(
                &mut heart_ui,
                theme,
                if liked { Icon::HeartFilled } else { Icon::Heart },
                liked,
                28.0,
                14.0,
            )
            .on_hover_text(if liked { self.tr("tip_unlike") } else { self.tr("tip_like") })
            .clicked()
            {
                self.toggle_like(&tr.path);
            }
            self.draw_add_to_playlist_button(
                &mut heart_ui,
                theme,
                &tr.path,
                "player_add_to_playlist",
            );
        }

        // Center: Transport Icons + Accurate Non-Clipping Scrubber
        let mut center_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(center_rect)
                .layout(Layout::top_down(Align::Center)),
        );
        center_ui.set_clip_rect(center_rect);
        center_ui.spacing_mut().item_spacing = Vec2::new(8.0, 2.0);
        {
            // Push the transport row down so its icon center line matches the
            // bar center (same line as the artwork tile and volume controls).
            center_ui.add_space(12.0);
            center_ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 12.0;
                let row_w = 40.0 * 5.0 + 12.0 * 4.0;
                let pad_left = ((center_w - row_w) * 0.5).max(0.0);
                ui.add_space(pad_left);
                self.draw_transport_controls(ui, theme, 40.0, 12.0);
            });

            center_ui.horizontal(|ui| {
                self.draw_seek_bar(ui, theme, center_w);
            });
        }

        // Right: Expand Now Playing + Volume Slider + Mute Icon
        let mut right_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        right_ui.set_clip_rect(right_rect);
        right_ui.spacing_mut().item_spacing.x = 8.0;
        {
            // Sleep timer (leftmost of the right cluster)
            let sleep_active = self.sleep_timer_ends.is_some();
            let sleep_tip = if let Some(end) = self.sleep_timer_ends {
                let left = ((end - Instant::now()).as_secs_f64() / 60.0).ceil() as u32;
                format!(
                    "{} — {}",
                    self.tr("sleep_timer"),
                    self.tr("sleep_minutes").replace("{m}", &left.to_string())
                )
            } else {
                self.tr("sleep_timer").to_string()
            };
            let sleep_resp = ui_kit::icon_button(
                &mut right_ui,
                theme,
                Icon::Moon,
                sleep_active,
                28.0,
                14.0,
            )
            .on_hover_text(sleep_tip);
            let sleep_popup_id = sleep_resp.id.with("sleep_timer_popup");
            if sleep_resp.clicked() {
                right_ui.memory_mut(|mem| mem.toggle_popup(sleep_popup_id));
            }
            let mut sleep_set: Option<u32> = None;
            egui::popup::popup_above_or_below_widget(
                &mut right_ui,
                sleep_popup_id,
                &sleep_resp,
                egui::AboveOrBelow::Above,
                egui::popup::PopupCloseBehavior::CloseOnClickOutside,
                |pui| {
                    pui.set_min_width(150.0);
                    pui.label(
                        egui::RichText::new(self.tr("sleep_timer"))
                            .size(11.5)
                            .color(theme.text_muted),
                    );
                    for mins in [0u32, 15, 30, 45, 60, 90] {
                        let text = if mins == 0 {
                            self.tr("sleep_off").to_string()
                        } else {
                            self.tr("sleep_minutes").replace("{m}", &mins.to_string())
                        };
                        if ui_kit::button(pui, theme, &text, None, ButtonVariant::Ghost, 26.0)
                            .clicked()
                        {
                            sleep_set = Some(mins);
                        }
                    }
                },
            );
            if let Some(mins) = sleep_set {
                self.sleep_timer_ends = if mins == 0 {
                    None
                } else {
                    Some(Instant::now() + Duration::from_secs(mins as u64 * 60))
                };
            }

            let expand_icon = if self.now_playing_expanded {
                Icon::ChevronDown
            } else {
                Icon::ChevronUp
            };
            if ui_kit::icon_button(
                &mut right_ui,
                theme,
                expand_icon,
                self.now_playing_expanded,
                28.0,
                14.0,
            )
            .on_hover_text(self.tr("tip_expand"))
            .clicked()
            {
                self.now_playing_expanded = !self.now_playing_expanded;
            }

            if show_vol_slider {
                let mut vol = self.audio.volume() as f64;
                let (_, vol_changed) = ui_kit::modern_slider(&mut right_ui, theme, &mut vol, 0.0, 1.0, 92.0);
                if vol_changed {
                    self.audio.set_volume(vol as f32);
                    self.config.volume = vol as f32;
                }
            }
            let vol_icon = if self.audio.is_muted() || self.audio.volume() <= 0.001 {
                Icon::VolumeMuted
            } else {
                Icon::Volume
            };
            if ui_kit::icon_button(&mut right_ui, theme, vol_icon, self.audio.is_muted(), 28.0, 15.0)
                .on_hover_text(self.tr("tip_mute"))
                .clicked()
            {
                self.audio.toggle_mute();
            }
        }
    }

    /// Floating mini-player bar shown above the bottom tab bar on Mobile (`width < 640px`).
    fn draw_mobile_mini_player(&mut self, ui: &mut Ui, bar_rect: Rect) {
        let theme = self.theme;
        let playing_track = self.playing_track_idx.and_then(|i| self.tracks.get(i)).cloned();
        let is_playing = self.audio.state() == PlaybackState::Playing;

        let pill = bar_rect.shrink2(Vec2::new(8.0, 3.0));
        ui.painter()
            .rect_filled(pill, CornerRadius::same(12), theme.bg_elevated);
        ui.painter().rect_stroke(
            pill,
            CornerRadius::same(12),
            Stroke::new(1.0_f32, theme.separator),
            egui::StrokeKind::Inside,
        );

        // Thin playback progress strip along the top edge of the mini-player
        let dur = self.audio.duration_secs().unwrap_or(0.0);
        let pos = self.audio.position_secs();
        let frac = if dur > 0.01 { (pos / dur).clamp(0.0, 1.0) as f32 } else { 0.0 };
        if frac > 0.0 {
            let prog_rect = Rect::from_min_max(
                Pos2::new(pill.left() + 10.0, pill.top() + 1.0),
                Pos2::new(pill.left() + 10.0 + (pill.width() - 20.0) * frac, pill.top() + 3.0),
            );
            ui.painter()
                .rect_filled(prog_rect, CornerRadius::same(1), theme.accent);
        }

        let controls_w = 84.0;
        let info_rect = Rect::from_min_max(
            Pos2::new(pill.left() + 8.0, pill.top() + 4.0),
            Pos2::new((pill.right() - controls_w - 6.0).max(pill.left() + 60.0), pill.bottom() - 4.0),
        );
        let info_resp = ui.interact(
            info_rect,
            Id::new("mobile_mini_player_expand"),
            Sense::click(),
        );
        if info_resp.clicked() {
            self.now_playing_expanded = true;
            self.mobile_drawer_open = false;
        }

        let mut info_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(info_rect)
                .layout(Layout::left_to_right(Align::Center)),
        );
        info_ui.set_clip_rect(info_rect);
        info_ui.spacing_mut().item_spacing.x = 10.0;
        info_ui.style_mut().interaction.selectable_labels = false;
        let art_sz = (info_rect.height() - 4.0).clamp(34.0, 44.0);
        let (art_rect, _) = info_ui.allocate_exact_size(Vec2::splat(art_sz), Sense::hover());
        let bar_art = self.album_art.as_ref().or_else(|| {
            self.album_art_path
                .as_ref()
                .and_then(|p| self.art_cache.get(p).and_then(|o| o.as_ref()))
        });
        ui_kit::paint_album_tile(
            &info_ui,
            art_rect,
            theme,
            bar_art,
            is_playing,
            playing_track.is_some(),
            info_ui.ctx().input(|i| i.time),
        );
        info_ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            let (t_title, t_sub) = if let Some(ref tr) = playing_track {
                let sub = if tr.artist.is_empty() {
                    tr.format.clone()
                } else {
                    tr.artist.clone()
                };
                (tr.title.clone(), sub)
            } else {
                (
                    self.tr("player_empty_title").to_string(),
                    self.tr("player_empty_sub").to_string(),
                )
            };
            ui.add(
                egui::Label::new(
                    egui::RichText::new(t_title)
                        .size(13.0)
                        .strong()
                        .color(theme.text_primary),
                )
                .truncate(),
            );
            ui.add(
                egui::Label::new(
                    egui::RichText::new(t_sub)
                        .size(11.0)
                        .color(theme.text_secondary),
                )
                .truncate(),
            );
        });

        let ctrl_rect = Rect::from_min_max(
            Pos2::new(pill.right() - controls_w, pill.top()),
            Pos2::new(pill.right() - 6.0, pill.bottom()),
        );
        let mut ctrl_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(ctrl_rect)
                .layout(Layout::right_to_left(Align::Center)),
        );
        ctrl_ui.spacing_mut().item_spacing.x = 6.0;
        if ui_kit::icon_button(&mut ctrl_ui, theme, Icon::Next, false, 34.0, 16.0).clicked() {
            self.play_next(false);
        }
        let play_icon = if is_playing { Icon::Pause } else { Icon::Play };
        if ui_kit::icon_button(&mut ctrl_ui, theme, play_icon, is_playing, 36.0, 17.0).clicked() {
            if self.playing_track_idx.is_none() {
                if self.config.shuffle {
                    self.start_shuffled_playback();
                } else if let Some(&first) = self.filtered_indices.first() {
                    self.play_track_index(first);
                }
            } else {
                self.audio.toggle_play_pause();
            }
        }
    }

    /// 5-tab mobile bottom navigation bar (Home, Songs, Albums, Lyrics/Queue, Menu).
    fn draw_mobile_bottom_nav(&mut self, ui: &mut Ui, nav_rect: Rect) {
        let theme = self.theme;
        ui.painter()
            .rect_filled(nav_rect, CornerRadius::ZERO, theme.bg_shell);
        ui.painter().line_segment(
            [
                Pos2::new(nav_rect.left(), nav_rect.top()),
                Pos2::new(nav_rect.right(), nav_rect.top()),
            ],
            Stroke::new(1.0_f32, theme.separator),
        );

        let items = [
            (0usize, Icon::Home, self.tr("nav_home").to_string(), !self.mobile_lyrics_open && self.active_view == ActiveView::Home),
            (1, Icon::MusicNote, self.tr("nav_all").to_string(), !self.mobile_lyrics_open && self.active_view == ActiveView::AllSongs),
            (2, Icon::Album, self.tr("nav_albums").to_string(), !self.mobile_lyrics_open && matches!(self.active_view, ActiveView::Albums | ActiveView::AlbumDetail(..))),
            (3, Icon::Lyrics, self.tr("tab_lyrics").to_string(), self.mobile_lyrics_open),
            (4, Icon::Playlist, self.tr("nav_playlists").to_string(), self.mobile_drawer_open),
        ];

        let tab_w = nav_rect.width() / items.len() as f32;
        for (idx, icon, label, active) in items {
            let r = Rect::from_min_size(
                Pos2::new(nav_rect.left() + tab_w * idx as f32, nav_rect.top()),
                Vec2::new(tab_w, nav_rect.height()),
            );
            let resp = ui.interact(r, Id::new(("mobile_nav_tab", idx)), Sense::click());
            let col = if active {
                theme.accent_text
            } else if resp.hovered() {
                theme.text_primary
            } else {
                theme.text_muted
            };
            ui_kit::paint_icon(
                ui.painter(),
                Pos2::new(r.center().x, r.top() + 19.0),
                17.0,
                icon,
                col,
            );
            ui.painter().text(
                Pos2::new(r.center().x, r.bottom() - 12.0),
                Align2::CENTER_CENTER,
                label,
                FontId::proportional(10.0),
                col,
            );
            if resp.clicked() {
                match idx {
                    0 => {
                        self.active_view = ActiveView::Home;
                        self.mobile_lyrics_open = false;
                        self.mobile_drawer_open = false;
                        self.rebuild_filter();
                    }
                    1 => {
                        self.active_view = ActiveView::AllSongs;
                        self.mobile_lyrics_open = false;
                        self.mobile_drawer_open = false;
                        self.rebuild_filter();
                    }
                    2 => {
                        self.active_view = ActiveView::Albums;
                        self.mobile_lyrics_open = false;
                        self.mobile_drawer_open = false;
                        self.rebuild_filter();
                    }
                    3 => {
                        self.mobile_lyrics_open = !self.mobile_lyrics_open;
                        self.mobile_drawer_open = false;
                    }
                    4 => {
                        self.mobile_drawer_open = !self.mobile_drawer_open;
                    }
                    _ => {}
                }
            }
        }
    }

    /// Slide-over navigation drawer for Mobile and Compact viewports.
    fn draw_mobile_drawer(&mut self, ctx: &egui::Context, body_rect: Rect) {
        if !self.mobile_drawer_open {
            return;
        }
        let theme = self.theme;
        let drawer_w = (body_rect.width() * 0.78).clamp(220.0, 290.0);
        let drawer_rect = Rect::from_min_max(
            body_rect.min,
            Pos2::new(body_rect.left() + drawer_w, body_rect.bottom()),
        );
        let backdrop_rect = Rect::from_min_max(
            Pos2::new(drawer_rect.right(), body_rect.top()),
            body_rect.max,
        );

        let prev_view = self.active_view.clone();
        let prev_settings = self.show_settings;

        egui::Area::new(Id::new("mobile_nav_drawer_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(backdrop_rect.min)
            .show(ctx, |ui| {
                let (r, resp) = ui.allocate_exact_size(backdrop_rect.size(), Sense::click());
                ui.painter()
                    .rect_filled(r, CornerRadius::ZERO, Color32::from_black_alpha(120));
                if resp.clicked() {
                    self.mobile_drawer_open = false;
                }
            });

        egui::Area::new(Id::new("mobile_nav_drawer_panel"))
            .order(egui::Order::Foreground)
            .fixed_pos(drawer_rect.min)
            .show(ctx, |ui| {
                ui.set_min_size(drawer_rect.size());
                ui.set_max_size(drawer_rect.size());
                let frame = egui::Frame::NONE
                    .fill(theme.bg_shell)
                    .stroke(Stroke::new(1.0_f32, theme.separator));
                frame.show(ui, |ui| {
                    ui.set_min_size(drawer_rect.size());
                    ui.set_max_size(drawer_rect.size());
                    self.draw_sidebar(ui);
                });
            });

        // Auto-close the drawer after choosing a destination or opening settings
        if self.active_view != prev_view || (!prev_settings && self.show_settings) {
            self.mobile_drawer_open = false;
            self.mobile_lyrics_open = false;
        }
    }

    fn draw_settings_modal(&mut self, ctx: &egui::Context) {
        if !self.show_settings {
            return;
        }
        let theme = self.theme;
        let modal_frame = egui::Frame::NONE
            .fill(theme.bg_surface)
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::same(20))
            .stroke(egui::Stroke::new(1.0_f32, theme.separator))
            .shadow(egui::epaint::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(140),
            });
        let screen = ctx.screen_rect();
        let modal_w = (screen.width() - 24.0).max(300.0).min(700.0);
        let modal_h = (screen.height() - 40.0).max(320.0).min(500.0);
        egui::Window::new("settings_modal")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .fixed_size(Vec2::new(modal_w, modal_h))
            .frame(modal_frame)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(self.tr("settings_title"))
                            .size(18.0)
                            .strong()
                            .color(theme.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui_kit::icon_button(ui, theme, Icon::Close, false, 34.0, 17.0)
                            .on_hover_text(self.tr("btn_close"))
                            .clicked()
                        {
                            self.show_settings = false;
                        }
                    });
                });

                ui.horizontal_top(|ui| {
                    ui.spacing_mut().item_spacing.x = 16.0;
                    egui::Frame::NONE
                        .fill(theme.bg_elevated)
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(egui::Margin::same(8))
                        .show(ui, |ui| {
                            ui.vertical(|ui| {
                                ui.set_width(140.0);
                                ui.set_min_height(364.0);
                                ui.spacing_mut().item_spacing.y = 4.0;
                                let tabs = [
                                    (SettingsTab::General, "settings_tab_general", Icon::Sliders),
                                    (SettingsTab::Playback, "settings_tab_playback", Icon::Play),
                                    (SettingsTab::Library, "settings_tab_library", Icon::Folder),
                                    (SettingsTab::Lyrics, "settings_tab_lyrics", Icon::Lyrics),
                                    (SettingsTab::Data, "settings_tab_data", Icon::Home),
                                    (SettingsTab::About, "settings_tab_about", Icon::Help),
                                ];
                                for (tab, key, icon) in tabs {
                                    let variant = if self.settings_tab == tab {
                                        ButtonVariant::Primary
                                    } else {
                                        ButtonVariant::Ghost
                                    };
                                    if ui_kit::button_sized_aligned(
                                        ui,
                                        theme,
                                        self.tr(key),
                                        Some(icon),
                                        variant,
                                        34.0,
                                        Some(140.0),
                                        true,
                                    )
                                    .clicked()
                                    {
                                        self.settings_tab = tab;
                                        self.confirm_reset_settings = false;
                                    }
                                }
                            });
                        });
                    let settings_tab_out = ScrollArea::vertical()
                        .id_salt("settings_tab_scroll")
                        .auto_shrink([false, false])
                        .max_height(364.0)
                        .show(ui, |ui| {
                            ui.set_min_width(480.0);
                            ui.vertical(|ui| {
                                ui.set_width(ui.available_width());
                                ui.spacing_mut().item_spacing.y = 8.0;
                                match self.settings_tab {
                                    SettingsTab::General => {
                                        settings_card(ui, theme, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(settings_row_text(theme, self.tr("settings_language")));
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    let cur_lang = self.lang();
                                                    egui::ComboBox::from_id_salt("settings_language")
                                                        .selected_text(cur_lang.label())
                                                        .show_ui(ui, |ui| {
                                                            for lang in Lang::all() {
                                                                if ui
                                                                    .selectable_label(
                                                                        lang == cur_lang,
                                                                        lang.label(),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    self.config.language =
                                                                        lang.code().to_string();
                                                                    self.config.save();
                                                                    self.audio.set_lang(lang);
                                                                }
                                                            }
                                                        });
                                                });
                                            });
                                        });

                                        ui.add_space(2.0);
                                        settings_card(ui, theme, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(settings_row_text(theme, self.tr("settings_theme")));
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    let current = self.config.theme_mode.unwrap_or(
                                                        if self.config.dark_mode {
                                                            ThemeMode::Dark
                                                        } else {
                                                            ThemeMode::Light
                                                        },
                                                    );
                                                    for (mode, key) in [
                                                        (ThemeMode::System, "theme_system"),
                                                        (ThemeMode::Light, "theme_light"),
                                                        (ThemeMode::Dark, "theme_dark"),
                                                    ] {
                                                        let variant = if current == mode {
                                                            ButtonVariant::Primary
                                                        } else {
                                                            ButtonVariant::Secondary
                                                        };
                                                        if ui_kit::button(
                                                            ui,
                                                            theme,
                                                            self.tr(key),
                                                            None,
                                                            variant,
                                                            26.0,
                                                        )
                                                        .clicked()
                                                            && current != mode
                                                        {
                                                            self.set_theme_mode(ctx, mode);
                                                        }
                                                    }
                                                });
                                            });
                                        });

                                        settings_section_label(ui, theme, self.tr("settings_section_behavior"));
                                        let label = self.tr("settings_show_sidebar");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.show_sidebar_panel,
                                        ) {
                                            self.config.save();
                                        }
                                        let label = self.tr("settings_show_right_panel");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.show_subtitle_panel,
                                        ) {
                                            self.config.save();
                                        }
                                        let mut scale = self.config.ui_scale as f64;
                                        if settings_slider_row(
                                            ui,
                                            theme,
                                            self.tr("settings_ui_scale"),
                                            &format!(
                                                "{}%",
                                                (self.config.ui_scale * 100.0).round() as i32
                                            ),
                                            &mut scale,
                                            0.8,
                                            1.4,
                                            170.0,
                                        ) {
                                            self.config.ui_scale =
                                                ((scale as f32) * 20.0).round() / 20.0;
                                            ctx.set_zoom_factor(self.config.ui_scale);
                                            self.config.save();
                                        }
                                    }
                                    SettingsTab::Playback => {
                                        settings_card(ui, theme, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.horizontal(|ui| {
                                                ui.label(settings_row_text(theme, self.tr("settings_seek_step")));
                                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                    for step in [30.0_f64, 10.0, 5.0] {
                                                        let selected =
                                                            (self.config.seek_step_secs - step).abs() < 0.5;
                                                        let variant = if selected {
                                                            ButtonVariant::Primary
                                                        } else {
                                                            ButtonVariant::Secondary
                                                        };
                                                        let text = format!("{:.0}s", step);
                                                        if ui_kit::button(
                                                            ui,
                                                            theme,
                                                            &text,
                                                            None,
                                                            variant,
                                                            26.0,
                                                        )
                                                        .clicked()
                                                            && !selected
                                                        {
                                                            self.config.seek_step_secs = step;
                                                            self.config.save();
                                                        }
                                                    }
                                                });
                                            });
                                        });
                                        let label = self.tr("settings_resume_last_track");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.resume_last_track,
                                        ) {
                                            self.config.save();
                                        }

                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            self.tr("settings_normalize_volume"),
                                            &mut self.config.normalize_volume,
                                        ) {
                                            self.config.save();
                                            self.audio.set_dsp(
                                                self.config.eq_enabled,
                                                self.config.eq_gains,
                                                self.config.eq_q,
                                                self.config.eq_preamp,
                                                self.config.normalize_volume,
                                            );
                                        }

                                        settings_section_label(
                                            ui,
                                            theme,
                                            self.tr("settings_section_sound"),
                                        );
                                        if ui_kit::button(
                                            ui,
                                            theme,
                                            self.tr("settings_eq_open"),
                                            Some(Icon::Sliders),
                                            ButtonVariant::Secondary,
                                            32.0,
                                        )
                                        .clicked()
                                        {
                                            self.show_eq_window = true;
                                        }
                                    }
                                    SettingsTab::Library => {
                                        let label = self.tr("settings_scan_on_startup");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.scan_on_startup,
                                        ) {
                                            self.config.save();
                                        }
                                        let label = self.tr("settings_likes_autosync");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.likes_autosync,
                                        ) {
                                            self.config.save();
                                        }

                                        settings_section_label(ui, theme, self.tr("nav_folders"));
                                        let dirs = self.config.directories.clone();
                                        let mut remove_idx = None;
                                        settings_card(ui, theme, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            if dirs.is_empty() {
                                                ui.label(
                                                    egui::RichText::new(self.tr("empty_folders"))
                                                        .size(12.0)
                                                        .color(theme.text_muted),
                                                );
                                            } else {
                                                let settings_folders_out = ScrollArea::vertical()
                                                    .id_salt("settings_folders_scroll")
                                                    .max_height(110.0)
                                                    .show(ui, |ui| {
                                                        for (idx, dir) in dirs.iter().enumerate() {
                                                            ui.horizontal(|ui| {
                                                                ui.add(
                                                                    egui::Label::new(
                                                                        egui::RichText::new(
                                                                            dir.display().to_string(),
                                                                        )
                                                                        .size(12.0)
                                                                        .color(theme.text_primary),
                                                                    )
                                                                    .truncate(),
                                                                );
                                                                ui.with_layout(
                                                                    Layout::right_to_left(Align::Center),
                                                                    |ui| {
                                                                        if ui_kit::button(
                                                                            ui,
                                                                            theme,
                                                                            self.tr("btn_delete"),
                                                                            None,
                                                                            ButtonVariant::Destructive,
                                                                            24.0,
                                                                        )
                                                                        .clicked()
                                                                        {
                                                                            remove_idx = Some(idx);
                                                                        }
                                                                    },
                                                                );
                                                            });
                                                        }
                                                    });
                                                self.paint_scroll_fades(ui, &settings_folders_out, theme.bg_elevated, 0.0, 0.0);
                                            }
                                        });
                                        if let Some(idx) = remove_idx {
                                            if idx < self.config.directories.len() {
                                                self.config.directories.remove(idx);
                                                self.config.save();
                                                self.start_rescan();
                                            }
                                        }
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("btn_add_folder2"),
                                                Some(Icon::Plus),
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                self.add_directory();
                                            }
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("btn_rescan2"),
                                                Some(Icon::Refresh),
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                self.start_rescan();
                                            }
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("settings_playlist_folder"),
                                                Some(Icon::Folder),
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                open_folder_in_os(&default_playlists_dir());
                                            }
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("settings_clear_cache"),
                                                None,
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                let _ = std::fs::remove_file(library_cache_path());
                                                self.show_toast(self.tr("toast_cache_cleared"));
                                            }
                                        });
                                    }
                                    SettingsTab::Lyrics => {
                                        let label = self.tr("lyrics_autosync");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.auto_fetch_synced_lyrics,
                                        ) {
                                            self.config.save();
                                        }
                                        let label = self.tr("lyrics_autoscroll");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.auto_scroll_subtitles,
                                        ) {
                                            self.config.save();
                                        }
                                        let label = self.tr("settings_show_right_panel");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.show_subtitle_panel,
                                        ) {
                                            self.config.save();
                                        }

                                        ui.add_space(2.0);
                                        let mut font_size = self.config.subtitle_font_size as f64;
                                        if settings_slider_row(
                                            ui,
                                            theme,
                                            self.tr("lyrics_font_size"),
                                            &format!("{:.0}px", self.config.subtitle_font_size),
                                            &mut font_size,
                                            14.0,
                                            30.0,
                                            170.0,
                                        ) {
                                            self.config.subtitle_font_size =
                                                (font_size as f32).round().clamp(14.0, 30.0);
                                            self.config.save();
                                        }

                                        let mut offset = self.config.lyrics_sync_offset_ms as f64;
                                        if settings_slider_row(
                                            ui,
                                            theme,
                                            self.tr("settings_lyrics_offset"),
                                            &format!(
                                                "{:+} ms",
                                                self.config.lyrics_sync_offset_ms
                                            ),
                                            &mut offset,
                                            -500.0,
                                            500.0,
                                            170.0,
                                        ) {
                                            let val = ((offset / 50.0).round() * 50.0) as i64;
                                            if val != self.config.lyrics_sync_offset_ms {
                                                self.config.lyrics_sync_offset_ms = val;
                                                self.subtitle_offset_ms = val;
                                                self.config.save();
                                            }
                                        }
                                    }
                                    SettingsTab::Data => {
                                        let label = self.tr("settings_recommendations");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.recommendations_enabled,
                                        ) {
                                            self.home_dirty = true;
                                            self.config.save();
                                        }
                                        let label = self.tr("settings_record_history");
                                        if settings_toggle_row(
                                            ui,
                                            theme,
                                            label,
                                            &mut self.config.record_history,
                                        ) {
                                            if !self.config.record_history {
                                                self.listen_session = ListenSession::default();
                                            }
                                            self.config.save();
                                        }

                                        settings_section_label(ui, theme, self.tr("settings_section_manage"));
                                        ui.horizontal_wrapped(|ui| {
                                            ui.spacing_mut().item_spacing = Vec2::new(8.0, 8.0);
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("settings_clear_history"),
                                                None,
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                self.history = ListeningHistory::default();
                                                self.history.dirty = true;
                                                self.history.save_if_dirty();
                                                self.listen_session = ListenSession::default();
                                                self.home_dirty = true;
                                                self.show_toast(self.tr("toast_history_cleared"));
                                            }
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("settings_clear_analysis"),
                                                None,
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                self.analysis = AnalysisStore::default();
                                                self.analysis.dirty = true;
                                                self.analysis.save_if_dirty();
                                                self.analysis_scheduled.clear();
                                                self.home_analysis_dirty = true;
                                                self.home_dirty = true;
                                                self.schedule_analysis();
                                                self.show_toast(self.tr("toast_analysis_cleared"));
                                            }
                                        });
                                    }
                                    SettingsTab::About => {
                                        settings_card(ui, theme, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            ui.label(
                                                egui::RichText::new(format!(
                                                    "Rust Music v{}",
                                                    env!("CARGO_PKG_VERSION")
                                                ))
                                                .size(16.0)
                                                .strong()
                                                .color(theme.text_primary),
                                            );
                                            ui.label(
                                                egui::RichText::new(self.tr("settings_about_desc"))
                                                    .size(12.0)
                                                    .color(theme.text_secondary),
                                            );
                                        });

                                        settings_section_label(
                                            ui,
                                            theme,
                                            self.tr("settings_config_path"),
                                        );
                                        settings_card(ui, theme, |ui| {
                                            ui.set_min_width(ui.available_width());
                                            let cfg_path = AppConfig::config_path();
                                            ui.label(
                                                egui::RichText::new(cfg_path.display().to_string())
                                                    .size(11.5)
                                                    .color(theme.text_muted),
                                            );
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("settings_open_config_folder"),
                                                Some(Icon::Folder),
                                                ButtonVariant::Secondary,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                if let Some(parent) = cfg_path.parent() {
                                                    open_folder_in_os(parent);
                                                }
                                            }
                                        });

                                        settings_section_label(ui, theme, self.tr("settings_reset"));
                                        if !self.confirm_reset_settings {
                                            if ui_kit::button(
                                                ui,
                                                theme,
                                                self.tr("settings_reset"),
                                                None,
                                                ButtonVariant::Destructive,
                                                30.0,
                                            )
                                            .clicked()
                                            {
                                                self.confirm_reset_settings = true;
                                            }
                                        } else {
                                            ui.label(
                                                egui::RichText::new(self.tr("settings_reset_confirm"))
                                                    .size(12.0)
                                                    .color(theme.destructive),
                                            );
                                            ui.horizontal(|ui| {
                                                ui.spacing_mut().item_spacing.x = 8.0;
                                                if ui_kit::button(
                                                    ui,
                                                    theme,
                                                    self.tr("settings_reset"),
                                                    None,
                                                    ButtonVariant::Destructive,
                                                    30.0,
                                                )
                                                .clicked()
                                                {
                                                    let old = std::mem::replace(
                                                        &mut self.config,
                                                        AppConfig::default(),
                                                    );
                                                    self.config.directories = old.directories;
                                                    self.config.liked_paths = old.liked_paths;
                                                    self.config.last_track_path =
                                                        old.last_track_path;
                                                    self.config.save();
                                                    self.apply_theme(ctx, true);
                                                    ctx.set_zoom_factor(self.config.ui_scale);
                                                    self.subtitle_offset_ms = 0;
                                                    self.audio.set_lang(Lang::from_code(
                                                        &self.config.language,
                                                    ));
                                                    self.home_dirty = true;
                                                    self.confirm_reset_settings = false;
                                                    self.settings_tab = SettingsTab::General;
                                                    self.show_toast(
                                                        self.tr("toast_settings_reset"),
                                                    );
                                                }
                                                if ui_kit::button(
                                                    ui,
                                                    theme,
                                                    self.tr("btn_cancel"),
                                                    None,
                                                    ButtonVariant::Secondary,
                                                    30.0,
                                                )
                                                .clicked()
                                                {
                                                    self.confirm_reset_settings = false;
                                                }
                                            });
                                        }
                                    }
                                }
                            });
                        });
                    self.paint_scroll_fades(ui, &settings_tab_out, theme.bg_surface, 0.0, 0.0);
                });
            });
    }

    /// Standalone equalizer window (Settings → Playback → "Equalizer Settings"):
    /// live frequency-response curve, per-band gain + Q faders, preamp and presets.
    fn draw_eq_window(&mut self, ctx: &egui::Context) {
        if !self.show_eq_window {
            return;
        }
        let theme = self.theme;
        let modal_frame = egui::Frame::NONE
            .fill(theme.bg_surface)
            .corner_radius(CornerRadius::same(18))
            .inner_margin(egui::Margin::same(20))
            .stroke(egui::Stroke::new(1.0_f32, theme.separator))
            .shadow(egui::epaint::Shadow {
                offset: [0, 12],
                blur: 32,
                spread: 0,
                color: Color32::from_black_alpha(140),
            });
        let mut apply_dsp = false;
        let screen = ctx.screen_rect();
        let eq_w = (screen.width() - 24.0).max(300.0).min(800.0);
        let eq_h = (screen.height() - 40.0).max(340.0).min(620.0);
        egui::Window::new("eq_window")
            .title_bar(false)
            .collapsible(false)
            .resizable(false)
            .fixed_size(Vec2::new(eq_w, eq_h))
            .frame(modal_frame)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.spacing_mut().item_spacing.y = 12.0;

                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(self.tr("eq_window_title"))
                            .size(18.0)
                            .strong()
                            .color(theme.text_primary),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        if ui_kit::icon_button(ui, theme, Icon::Close, false, 34.0, 17.0)
                            .on_hover_text(self.tr("btn_close"))
                            .clicked()
                        {
                            self.show_eq_window = false;
                        }
                        let mut enabled = self.config.eq_enabled;
                        if ui_kit::toggle_switch(ui, theme, &mut enabled).clicked() {
                            self.config.eq_enabled = enabled;
                            apply_dsp = true;
                        }
                        ui.label(settings_row_text(theme, self.tr("eq_enable")));
                    });
                });

                ui.label(settings_row_text(theme, self.tr("eq_presets")));
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = Vec2::new(6.0, 6.0);
                    for (name, gains) in crate::audio::EQ_PRESETS {
                        if ui_kit::button(
                            ui,
                            theme,
                            name,
                            None,
                            ButtonVariant::Secondary,
                            26.0,
                        )
                        .clicked()
                        {
                            self.config.eq_gains = gains;
                            apply_dsp = true;
                        }
                    }
                });

                settings_card(ui, theme, |ui| {
                    ui.set_min_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(settings_row_text(theme, self.tr("eq_preamp")));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            let mut v = self.config.eq_preamp as f64;
                            let (resp, changed) =
                                ui_kit::modern_slider(ui, theme, &mut v, -12.0, 12.0, 200.0);
                            if changed {
                                self.config.eq_preamp = v as f32;
                            }
                            if resp.drag_stopped() || resp.clicked() {
                                apply_dsp = true;
                            }
                            ui.label(
                                egui::RichText::new(format!(
                                    "{:+.1} dB",
                                    self.config.eq_preamp
                                ))
                                .size(12.0)
                                .color(theme.text_secondary),
                            );
                        });
                    });
                });

                // Frequency-response curve (44.1 kHz assumed; per-track rate
                // differences are negligible on the plot).
                let (rect, _) = ui.allocate_exact_size(
                    Vec2::new(ui.available_width(), 130.0),
                    Sense::hover(),
                );
                if ui.is_rect_visible(rect) {
                    let painter = ui.painter();
                    painter.rect_filled(rect, CornerRadius::same(10), theme.bg_input);
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(10),
                        Stroke::new(1.0_f32, theme.separator),
                        StrokeKind::Inside,
                    );
                    let (db_min, db_max) = (-16.0f32, 16.0f32);
                    let (f_min, f_max) = (20.0f32, 20_000.0f32);
                    let y_of = |db: f32| {
                        rect.bottom()
                            - (db.clamp(db_min, db_max) - db_min) / (db_max - db_min)
                                * rect.height()
                    };
                    let x_of = |f: f32| {
                        rect.left()
                            + (f.clamp(f_min, f_max).log10() - f_min.log10())
                                / (f_max.log10() - f_min.log10())
                                * rect.width()
                    };
                    let grid = theme.separator.gamma_multiply(0.55);
                    for db in [-12.0f32, -6.0, 0.0, 6.0, 12.0] {
                        let y = y_of(db);
                        painter.hline(
                            rect.left() + 10.0..=rect.right() - 36.0,
                            y,
                            Stroke::new(
                                1.0_f32,
                                if db == 0.0 { theme.separator } else { grid },
                            ),
                        );
                        painter.text(
                            Pos2::new(rect.right() - 32.0, y),
                            Align2::LEFT_CENTER,
                            format!("{db:+.0}"),
                            FontId::proportional(9.5),
                            theme.text_muted,
                        );
                    }
                    for f in [100.0f32, 1000.0, 10_000.0] {
                        let x = x_of(f);
                        painter.vline(
                            x,
                            rect.top() + 8.0..=rect.bottom() - 20.0,
                            Stroke::new(1.0_f32, grid),
                        );
                        painter.text(
                            Pos2::new(x, rect.bottom() - 16.0),
                            Align2::CENTER_BOTTOM,
                            if f >= 1000.0 {
                                format!("{}k", f as i32 / 1000)
                            } else {
                                format!("{f:.0}")
                            },
                            FontId::proportional(9.5),
                            theme.text_muted,
                        );
                    }
                    let n = 120;
                    let freqs: Vec<f32> = (0..n)
                        .map(|i| f_min * (f_max / f_min).powf(i as f32 / (n - 1) as f32))
                        .collect();
                    let resp_db = crate::audio::eq_response_db(
                        self.config.eq_gains,
                        self.config.eq_q,
                        self.config.eq_preamp,
                        &freqs,
                        44100,
                    );
                    let pts: Vec<Pos2> = freqs
                        .iter()
                        .zip(&resp_db)
                        .map(|(&f, &db)| Pos2::new(x_of(f), y_of(db)))
                        .collect();
                    painter.add(egui::Shape::line(
                        pts,
                        Stroke::new(2.0_f32, theme.accent),
                    ));
                    let band_db = crate::audio::eq_response_db(
                        self.config.eq_gains,
                        self.config.eq_q,
                        self.config.eq_preamp,
                        &crate::audio::EQ_FREQS,
                        44100,
                    );
                    for (i, &f) in crate::audio::EQ_FREQS.iter().enumerate() {
                        painter.circle_filled(Pos2::new(x_of(f), y_of(band_db[i])), 3.0, theme.accent);
                    }
                }

                // Band faders: gain (left) + bandwidth Q (right) per band.
                let hint = self.tr("eq_band_hint");
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    for (i, freq) in crate::audio::EQ_FREQS.iter().enumerate() {
                        ui.vertical(|ui| {
                            ui.set_width(64.0);
                            ui.horizontal(|ui| {
                                ui.set_height(160.0);
                                ui.set_width(36.0);
                                let mut g = self.config.eq_gains[i];
                                let g_resp = ui
                                    .add(egui::Slider::vertical(
                                        egui::Slider::new(&mut g, -15.0..=15.0).text(""),
                                    ))
                                    .on_hover_text(hint);
                                if g_resp.changed() {
                                    self.config.eq_gains[i] = g;
                                }
                                ui.set_width(26.0);
                                let mut q = self.config.eq_q[i];
                                let q_resp = ui
                                    .add(egui::Slider::vertical(
                                        egui::Slider::new(&mut q, 0.3..=4.0).text(""),
                                    ))
                                    .on_hover_text(hint);
                                if q_resp.changed() {
                                    self.config.eq_q[i] = q;
                                }
                                if g_resp.secondary_clicked() || q_resp.secondary_clicked() {
                                    self.config.eq_gains[i] = 0.0;
                                    self.config.eq_q[i] = 1.0;
                                    apply_dsp = true;
                                }
                                if g_resp.drag_stopped()
                                    || g_resp.clicked()
                                    || q_resp.drag_stopped()
                                    || q_resp.clicked()
                                {
                                    apply_dsp = true;
                                }
                            });
                            ui.with_layout(Layout::top_down(Align::Center), |ui| {
                                ui.label(
                                    egui::RichText::new(format!(
                                        "{:+.1}",
                                        self.config.eq_gains[i]
                                    ))
                                    .size(10.5)
                                    .color(theme.text_secondary),
                                );
                                ui.label(
                                    egui::RichText::new(if *freq >= 1000.0 {
                                        format!("{}k", *freq as i32 / 1000)
                                    } else {
                                        format!("{freq:.0}")
                                    })
                                    .size(10.5)
                                    .color(theme.text_muted),
                                );
                                ui.label(
                                    egui::RichText::new(format!("Q {:.2}", self.config.eq_q[i]))
                                        .size(10.0)
                                        .color(theme.text_muted),
                                );
                            });
                        });
                    }
                });

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("settings_eq_reset"),
                        None,
                        ButtonVariant::Secondary,
                        28.0,
                    )
                    .clicked()
                    {
                        self.config.eq_gains = [0.0; 10];
                        self.config.eq_q = [1.0; 10];
                        self.config.eq_preamp = 0.0;
                        apply_dsp = true;
                    }
                    ui.label(
                        egui::RichText::new(hint)
                            .size(11.0)
                            .color(theme.text_muted),
                    );
                });
            });

        if apply_dsp {
            self.config.save();
            self.audio.set_dsp(
                self.config.eq_enabled,
                self.config.eq_gains,
                self.config.eq_q,
                self.config.eq_preamp,
                self.config.normalize_volume,
            );
        }
    }

    fn export_sync_data(&mut self) {
        let target_dir = self
            .selected_dir_idx
            .and_then(|i| self.config.directories.get(i).cloned())
            .or_else(|| {
                self.config
                    .directories
                    .iter()
                    .find(|d| crate::cloud::is_cloud_mount_path(d))
                    .cloned()
            })
            .or_else(|| crate::platform::pick_folder(self.tr("dlg_pick_folder")));
        let Some(dir) = target_dir else {
            return;
        };
        match crate::cloud_sync::export_to_local_dir(
            &dir,
            &self.tracks,
            &self.config.liked_paths,
            &self.playlists,
        ) {
            Ok((ti, li, pi)) => {
                self.show_toast(
                    self.tr("sync_export_ok")
                        .replace("{tracks}", &ti.to_string())
                        .replace("{likes}", &li.to_string())
                        .replace("{playlists}", &pi.to_string()),
                );
            }
            Err(e) => {
                self.show_toast(self.tr("sync_export_err").replace("{msg}", &e));
            }
        }
    }

    fn import_sync_data(&mut self) {
        let mut total_likes = 0usize;
        let mut total_pls = 0usize;
        let mut found_any = false;
        let lang = self.lang();

        for dir in self.config.directories.clone() {
            let snap = crate::cloud_sync::load_from_local_dir(&dir);
            if snap.likes.is_some() || snap.playlists.is_some() || snap.index.is_some() {
                found_any = true;
                let (l, p) = crate::cloud_sync::apply_likes_and_playlists(
                    &self.tracks,
                    &mut self.config.liked_paths,
                    &mut self.playlists,
                    &snap,
                    lang,
                );
                total_likes += l;
                total_pls += p;
            }
        }

        let mut token_changed = false;
        for src in self.config.cloud_sources.iter_mut() {
            let old_tok = src.access_token.clone();
            let snap = crate::cloud_sync::load_from_cloud_source(src);
            if src.access_token != old_tok {
                token_changed = true;
            }
            if snap.likes.is_some() || snap.playlists.is_some() || snap.index.is_some() {
                found_any = true;
                let (l, p) = crate::cloud_sync::apply_likes_and_playlists(
                    &self.tracks,
                    &mut self.config.liked_paths,
                    &mut self.playlists,
                    &snap,
                    lang,
                );
                total_likes += l;
                total_pls += p;
            }
        }

        if token_changed || total_likes > 0 {
            self.config.save();
        }
        if total_likes > 0 && self.config.likes_autosync {
            sync_favorites_wpl(&self.config.liked_paths);
        }
        if found_any {
            self.home_dirty = true;
            self.show_toast(
                self.tr("sync_import_ok")
                    .replace("{likes}", &total_likes.to_string())
                    .replace("{playlists}", &total_pls.to_string()),
            );
        } else {
            self.show_toast(self.tr("sync_not_found"));
        }
    }

    fn draw_add_cloud_modal(&mut self, ctx: &egui::Context) {
        if !self.show_add_cloud_modal {
            return;
        }
        let theme = self.theme;
        let max_w = (ctx.screen_rect().width() - 36.0).max(260.0).min(380.0);
        egui::Window::new(self.tr("cloud_modal_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(max_w);
                ui.set_max_width(max_w);
                ui.spacing_mut().item_spacing.y = 8.0;

                // Source type switch
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    if ui_kit::button(
                        ui,
                        theme,
                        "WebDAV",
                        None,
                        if self.cloud_draft_kind == CloudSourceKind::WebDav {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        },
                        28.0,
                    )
                    .clicked()
                    {
                        self.cloud_draft_kind = CloudSourceKind::WebDav;
                    }
                    if ui_kit::button(
                        ui,
                        theme,
                        "Google Drive",
                        None,
                        if self.cloud_draft_kind == CloudSourceKind::GoogleDrive {
                            ButtonVariant::Primary
                        } else {
                            ButtonVariant::Secondary
                        },
                        28.0,
                    )
                    .clicked()
                    {
                        self.cloud_draft_kind = CloudSourceKind::GoogleDrive;
                    }
                });

                let field = |ui: &mut Ui, label: &str, buf: &mut String, hint: &str, password: bool| {
                    ui.label(egui::RichText::new(label).size(11.5).color(theme.text_secondary));
                    egui::Frame::NONE
                        .fill(theme.bg_input)
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(egui::Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.add(
                                TextEdit::singleline(buf)
                                    .frame(false)
                                    .password(password)
                                    .desired_width(ui.available_width())
                                    .hint_text(hint),
                            );
                        });
                };

                field(ui, self.tr("cloud_field_name"), &mut self.cloud_draft_name, "My Cloud Music", false);

                match self.cloud_draft_kind {
                    CloudSourceKind::WebDav => {
                        field(ui, "WebDAV URL", &mut self.cloud_draft_url, "https://nas.example.com/music", false);
                        field(ui, self.tr("cloud_field_user"), &mut self.cloud_draft_user, "username", false);
                        field(ui, self.tr("cloud_field_pass"), &mut self.cloud_draft_pass, "password", true);
                    }
                    CloudSourceKind::GoogleDrive => {
                        field(ui, "Google OAuth Client ID", &mut self.cloud_draft_client_id, "xxxx.apps.googleusercontent.com", false);
                        field(ui, "Client Secret", &mut self.cloud_draft_client_secret, "(optional)", true);
                        field(ui, self.tr("cloud_field_folder_id"), &mut self.cloud_draft_folder_id, "root", false);
                        ui.label(
                            egui::RichText::new(self.tr("cloud_gdrive_hint"))
                                .size(11.0)
                                .color(theme.text_muted),
                        );
                    }
                }

                ui.add_space(4.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    match self.cloud_draft_kind {
                        CloudSourceKind::WebDav => {
                            if ui_kit::button(ui, theme, self.tr("btn_create"), Some(Icon::Check), ButtonVariant::Primary, 30.0)
                                .clicked()
                            {
                                let url = self.cloud_draft_url.trim().to_string();
                                if !url.starts_with("http://") && !url.starts_with("https://") {
                                    self.show_toast(self.tr("cloud_invalid_url"));
                                } else {
                                    let name = if self.cloud_draft_name.trim().is_empty() {
                                        "WebDAV".to_string()
                                    } else {
                                        self.cloud_draft_name.trim().to_string()
                                    };
                                    self.config.cloud_sources.push(CloudSourceConfig {
                                        id: crate::cloud::generate_source_id(),
                                        name,
                                        kind: CloudSourceKind::WebDav,
                                        url,
                                        username: self.cloud_draft_user.trim().to_string(),
                                        password: self.cloud_draft_pass.clone(),
                                        client_id: String::new(),
                                        client_secret: String::new(),
                                        folder_id: String::new(),
                                        refresh_token: String::new(),
                                        access_token: String::new(),
                                        token_expires_at: 0,
                                    });
                                    self.config.save();
                                    self.show_add_cloud_modal = false;
                                    self.show_toast(self.tr("cloud_added"));
                                    self.start_rescan();
                                }
                            }
                        }
                        CloudSourceKind::GoogleDrive => {
                            let label = if self.cloud_oauth_pending {
                                self.tr("cloud_oauth_waiting")
                            } else {
                                self.tr("cloud_btn_auth")
                            };
                            if ui_kit::button(ui, theme, label, Some(Icon::Check), ButtonVariant::Primary, 30.0)
                                .clicked()
                                && !self.cloud_oauth_pending
                            {
                                let cid = self.cloud_draft_client_id.trim().to_string();
                                let csec = self.cloud_draft_client_secret.trim().to_string();
                                if cid.is_empty() {
                                    self.show_toast(self.tr("cloud_missing_client_id"));
                                } else {
                                    let (tx, rx) = mpsc::channel();
                                    self.cloud_oauth_rx = Some(rx);
                                    self.cloud_oauth_pending = true;
                                    std::thread::spawn(move || {
                                        let _ = tx.send(crate::cloud::gdrive_oauth_authorize(&cid, &csec));
                                    });
                                }
                            }
                        }
                    }
                    if ui_kit::button(ui, theme, self.tr("btn_cancel"), None, ButtonVariant::Secondary, 30.0)
                        .clicked()
                    {
                        self.show_add_cloud_modal = false;
                        self.cloud_oauth_pending = false;
                        self.cloud_oauth_rx = None;
                    }
                });
            });
    }

    fn draw_new_playlist_modal(&mut self, ctx: &egui::Context) {
        if !self.show_new_playlist_modal {
            return;
        }
        let theme = self.theme;
        let pl_name_hint = self.tr("pl_name_hint");
        let max_w = (ctx.screen_rect().width() - 36.0).max(260.0).min(320.0);
        egui::Window::new(self.tr("modal_new_pl"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(max_w);
                ui.set_max_width(max_w);
                ui.spacing_mut().item_spacing.y = 10.0;
                ui.label(
                    egui::RichText::new(self.tr("modal_new_pl_desc"))
                        .size(12.0)
                        .color(theme.text_secondary),
                );
                egui::Frame::NONE
                    .fill(theme.bg_input)
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(egui::Margin::symmetric(10, 7))
                    .show(ui, |ui| {
                        let r = ui.add(
                            TextEdit::singleline(&mut self.new_playlist_name)
                                .frame(false)
                                .desired_width(ui.available_width())
                                .hint_text(pl_name_hint),
                        );
                        if r.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                            self.submit_new_playlist();
                        }
                    });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui_kit::button(ui, theme, self.tr("btn_create"), Some(Icon::Check), ButtonVariant::Primary, 30.0)
                        .clicked()
                    {
                        self.submit_new_playlist();
                    }
                    if ui_kit::button(ui, theme, self.tr("btn_cancel"), None, ButtonVariant::Secondary, 30.0).clicked() {
                        self.show_new_playlist_modal = false;
                        self.pending_playlist_track = None;
                    }
                });
            });
    }

    fn submit_new_playlist(&mut self) {
        match create_wpl_playlist(&self.new_playlist_name, self.lang()) {
            Ok(pl) => {
                let name = pl.name.clone();
                self.playlists = load_all_playlists();
                self.home_dirty = true;
                let pending_track = self.pending_playlist_track.take();
                if let Some(idx) = self.playlists.iter().position(|p| paths_equal(&p.path, &pl.path)) {
                    self.active_view = ActiveView::Playlist(idx);
                    self.rebuild_filter();
                    if let Some(track_path) = pending_track {
                        self.add_track_to_playlist(idx, &track_path, false);
                    } else {
                        self.show_toast(self.tr("toast_pl_created").replace("{name}", &name));
                    }
                } else {
                    self.show_toast(self.tr("toast_pl_created").replace("{name}", &name));
                }
                self.show_new_playlist_modal = false;
                self.schedule_musicolet_backup();
            }
            Err(e) => self.show_toast(e),
        }
    }

    /// Clean floating toast notification
    fn draw_confirm_dup_playlist_modal(&mut self, ctx: &egui::Context) {
        let Some(pl_idx) = self.confirm_dup_pl else {
            return;
        };
        let Some(pl) = self.playlists.get(pl_idx) else {
            self.confirm_dup_pl = None;
            return;
        };
        let theme = self.theme;
        let name = pl.name.clone();
        let msg = self.tr("pl_dup_confirm").replace("{name}", &name);
        let max_w = (ctx.screen_rect().width() - 36.0).max(260.0).min(340.0);
        egui::Window::new(self.tr("modal_dup_pl"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(max_w);
                ui.set_max_width(max_w);
                ui.spacing_mut().item_spacing.y = 12.0;
                ui.label(
                    egui::RichText::new(msg)
                        .size(12.5)
                        .color(theme.text_primary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("btn_add_again"),
                        Some(Icon::Plus),
                        ButtonVariant::Primary,
                        30.0,
                    )
                    .clicked()
                    {
                        if let Some(track) = self.pending_playlist_track.take() {
                            self.add_track_to_playlist(pl_idx, &track, true);
                        }
                        self.confirm_dup_pl = None;
                    }
                    if ui_kit::button(
                        ui,
                        theme,
                        self.tr("btn_cancel"),
                        None,
                        ButtonVariant::Secondary,
                        30.0,
                    )
                    .clicked()
                    {
                        self.confirm_dup_pl = None;
                        self.pending_playlist_track = None;
                    }
                });
            });
    }

    fn draw_toast(&mut self, ctx: &egui::Context) {
        let Some((msg, created_at)) = self.toast.clone() else {
            return;
        };
        let age = created_at.elapsed().as_secs_f32();
        let hold = 2.6_f32;
        let enter_dur = 0.20_f32;
        let exit_dur = 0.16_f32;

        if age >= hold + exit_dur {
            self.toast = None;
            return;
        }
        ctx.request_repaint();

        let (progress, y_off) = if age < enter_dur {
            let e = ui_kit::ease_out_cubic(age / enter_dur);
            (e, (1.0 - e) * 10.0)
        } else if age > hold {
            let e = ui_kit::ease_out_cubic((age - hold) / exit_dur);
            (1.0 - e, e * 8.0)
        } else {
            (1.0, 0.0)
        };

        let theme = self.theme;
        let screen = ctx.screen_rect();
        let painter = ctx.layer_painter(egui::LayerId::new(
            egui::Order::Foreground,
            Id::new("music_toast_layer"),
        ));

        let galley = painter.layout_no_wrap(
            msg,
            FontId::proportional(12.5),
            theme.text_primary.gamma_multiply(progress),
        );
        let w = (galley.size().x + 42.0).clamp(180.0, (screen.width() - 24.0).clamp(180.0, 340.0));
        let is_mobile_layout = layout_mode_for_width(screen.width()) == LayoutMode::Mobile;
        let (_, safe_bottom) = crate::platform::safe_area_insets();
        let center_x = if is_mobile_layout {
            screen.center().x
        } else {
            screen.right() - w * 0.5 - 20.0
        };
        let bottom_offset = if is_mobile_layout {
            136.0 + safe_bottom
        } else {
            104.0
        };
        let rect = Rect::from_center_size(
            Pos2::new(center_x, screen.bottom() - bottom_offset + y_off),
            Vec2::new(w, 38.0),
        );

        painter.rect_filled(
            rect.translate(Vec2::new(0.0, 4.0)),
            CornerRadius::same(9),
            Color32::from_rgba_unmultiplied(0, 0, 0, (70.0 * progress) as u8),
        );
        painter.rect_filled(
            rect,
            CornerRadius::same(9),
            theme.bg_elevated.gamma_multiply(progress),
        );
        painter.circle_filled(
            Pos2::new(rect.left() + 14.0, rect.center().y),
            3.5,
            theme.accent.gamma_multiply(progress),
        );
        painter.galley(
            Pos2::new(rect.left() + 26.0, rect.center().y - galley.size().y * 0.5),
            galley,
            theme.text_primary.gamma_multiply(progress),
        );

        if ctx.input(|i| i.pointer.primary_clicked()) {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                if rect.contains(pos) {
                    self.toast = None;
                }
            }
        }
    }

    fn draw_search_help_sheet(&mut self, ctx: &egui::Context) {
        if !self.show_search_help {
            return;
        }
        let theme = self.theme;
        let max_w = (ctx.screen_rect().width() - 36.0).max(260.0).min(380.0);
        egui::Window::new(self.tr("help_title"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                ui.set_min_width(max_w);
                ui.set_max_width(max_w);
                ui.label(
                    egui::RichText::new(self.tr("help_desc"))
                        .size(13.0)
                        .color(theme.text_primary),
                );
                ui.add_space(8.0);
                for line in [
                    "artist:아이유  /  아티스트:아이유",
                    "album:LILAC   /  앨범:LILAC",
                    "title:라일락   /  제목:라일락",
                    "genre:K-Pop   /  장르:발라드",
                    "year:2021     /  연도:2021",
                    "lyrics:꽃가루  /  자막:꽃가루",
                    "format:flac   /  형식:mp3",
                    "tag:EDAM      (모든 커스텀 태그 키·값 검색)",
                ] {
                    ui.label(
                        egui::RichText::new(line)
                            .monospace()
                            .size(12.0)
                            .color(theme.text_secondary),
                    );
                }
                ui.add_space(12.0);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if ui_kit::button(ui, theme, self.tr("btn_close"), None, ButtonVariant::Primary, 30.0).clicked() {
                        self.show_search_help = false;
                    }
                });
            });
    }
}

impl eframe::App for MusicPlayerApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if self.config.theme_mode == Some(ThemeMode::System) {
            if let Some(dark) = ctx.system_theme().map(|t| t == egui::Theme::Dark) {
                if dark != self.config.dark_mode {
                    self.apply_theme(ctx, dark);
                }
            }
        }
        self.poll_startup_library_load();
        self.audio.poll_init();
        self.poll_scan();
        self.poll_musicolet_backup(ctx);
        self.poll_cloud_download();
        self.poll_cloud_oauth();
        self.poll_meta_hydrate();
        self.poll_art_thumbs(ctx);
        self.poll_lyrics_fetch();
        self.poll_analysis(ctx);
        self.poll_media_keys();
        self.tick_listening();
        self.sync_album_art();
        self.handle_shortcuts(ctx);
        self.handle_window_resize_edges(ctx);
        #[cfg(target_os = "macos")]
        if let Some(v) = self.macos_ns_view {
            crate::position_macos_traffic_lights(v, crate::TITLEBAR_HEIGHT);
        }

        self.startup_frames += 1;
        if self.startup_frames <= 8 {
            let t = crate::PROC_START.get().map(|s| s.elapsed()).unwrap_or_default();
            crate::slog(&format!("frame {} at {t:?}", self.startup_frames));
        }
        if self.startup_frames == 2 && !self.tracks.is_empty() {
            crate::slog("track list visible");
        }

        if self.audio.is_finished() {
            self.play_next(true);
        }

        if let Some(end) = self.sleep_timer_ends {
            if Instant::now() >= end {
                self.sleep_timer_ends = None;
                self.audio.stop();
            }
        }

        if self.audio.state() == PlaybackState::Playing
            || self.sleep_timer_ends.is_some()
            || self.is_scanning
            || self.is_fetching_lyrics
            || self.library_load_rx.is_some()
            || self.cloud_dl_active
            || self.cloud_oauth_pending
        {
            ctx.request_repaint_after(std::time::Duration::from_millis(50));
        }

        let theme = self.theme;
        let panel_frame = egui::Frame::NONE.fill(theme.bg_shell);
        let mut drawer_body_rect: Option<Rect> = None;

        egui::CentralPanel::default().frame(panel_frame).show(ctx, |ui| {
            let raw_screen = ctx.screen_rect();
            let (safe_top, safe_bottom) = crate::platform::safe_area_insets();
            let screen = Rect::from_min_max(
                Pos2::new(raw_screen.left(), raw_screen.top() + safe_top),
                Pos2::new(raw_screen.right(), (raw_screen.bottom() - safe_bottom).max(raw_screen.top() + safe_top + 200.0)),
            );
            let layout_mode = layout_mode_for_width(screen.width());
            if layout_mode == LayoutMode::Desktop {
                self.mobile_drawer_open = false;
                self.mobile_lyrics_open = false;
            }

            let titlebar_h = crate::TITLEBAR_HEIGHT;
            let mobile_nav_h = if layout_mode == LayoutMode::Mobile && !self.now_playing_expanded {
                56.0
            } else {
                0.0
            };
            let player_h = if self.now_playing_expanded {
                0.0
            } else if layout_mode == LayoutMode::Mobile {
                60.0
            } else {
                84.0
            };

            let titlebar_rect = Rect::from_min_max(
                screen.min,
                Pos2::new(screen.right(), screen.top() + titlebar_h),
            );
            let bottom_nav_rect = Rect::from_min_max(
                Pos2::new(screen.left(), screen.bottom() - mobile_nav_h),
                screen.max,
            );
            let player_rect = Rect::from_min_max(
                Pos2::new(screen.left(), bottom_nav_rect.top() - player_h),
                Pos2::new(screen.right(), bottom_nav_rect.top()),
            );
            let body_rect = Rect::from_min_max(
                Pos2::new(screen.left(), titlebar_rect.bottom()),
                Pos2::new(screen.right(), player_rect.top()),
            );

            // 1. Titlebar
            self.draw_titlebar(ctx, ui, titlebar_rect, layout_mode);

            // 2. Main Body (Expanded Now Playing / Responsive Mobile, Compact, or Desktop Layout)
            if self.now_playing_expanded {
                self.draw_expanded_now_playing(ui, body_rect);
            } else if layout_mode == LayoutMode::Mobile {
                let card = Rect::from_min_max(
                    Pos2::new(body_rect.left() + 6.0, body_rect.top() + 2.0),
                    Pos2::new(body_rect.right() - 6.0, body_rect.bottom() - 4.0),
                );
                if self.mobile_lyrics_open {
                    self.draw_right_panel(ui, card);
                } else {
                    self.draw_content_pane(ui, card);
                }
                drawer_body_rect = Some(body_rect);
            } else if layout_mode == LayoutMode::Compact {
                let gap = 10.0;
                let pad = 10.0;
                if self.config.show_subtitle_panel && body_rect.width() >= 760.0 {
                    let right_w = (body_rect.width() * 0.36).clamp(RIGHT_PANEL_MIN_W, 340.0);
                    let content_card = Rect::from_min_max(
                        Pos2::new(body_rect.left() + pad, body_rect.top() + 2.0),
                        Pos2::new(
                            (body_rect.right() - pad - right_w - gap).max(body_rect.left() + pad + 200.0),
                            body_rect.bottom() - 4.0,
                        ),
                    );
                    let right_card = Rect::from_min_max(
                        Pos2::new(content_card.right() + gap, body_rect.top() + 2.0),
                        Pos2::new(body_rect.right() - pad, body_rect.bottom() - 4.0),
                    );
                    self.draw_content_pane(ui, content_card);
                    self.draw_right_panel(ui, right_card);
                } else if self.config.show_subtitle_panel {
                    let card = Rect::from_min_max(
                        Pos2::new(body_rect.left() + pad, body_rect.top() + 2.0),
                        Pos2::new(body_rect.right() - pad, body_rect.bottom() - 4.0),
                    );
                    self.draw_right_panel(ui, card);
                } else {
                    let card = Rect::from_min_max(
                        Pos2::new(body_rect.left() + pad, body_rect.top() + 2.0),
                        Pos2::new(body_rect.right() - pad, body_rect.bottom() - 4.0),
                    );
                    self.draw_content_pane(ui, card);
                }
                drawer_body_rect = Some(body_rect);
            } else {
                let total_w = body_rect.width();
                let gap = 10.0;
                let right_pad = 10.0;
                let (mut sidebar_w, sidebar_max, mut lyrics_w, lyrics_max) =
                    self.compute_panel_bounds(total_w, gap, right_pad);

                let mut save_needed = false;
                let (left_hovered, left_dragged) = if self.config.show_sidebar_panel {
                    let line_x = body_rect.left() + sidebar_w;
                    let hit_rect = Rect::from_min_max(
                        Pos2::new(line_x - 5.0, body_rect.top() + 2.0),
                        Pos2::new(line_x + 5.0, body_rect.bottom() - 4.0),
                    );
                    let (h, d, s) = Self::interact_vertical_splitter(
                        ctx,
                        ui,
                        "left_panel_splitter",
                        hit_rect,
                        sidebar_w,
                        default_sidebar_width(),
                        SIDEBAR_MIN_W,
                        sidebar_max,
                        1.0,
                        &mut self.config.sidebar_width,
                    );
                    save_needed |= s;
                    (h, d)
                } else {
                    (false, false)
                };

                let (right_hovered, right_dragged) = if self.config.show_subtitle_panel {
                    let line_x = body_rect.right() - right_pad - lyrics_w - gap * 0.5;
                    let hit_rect = Rect::from_min_max(
                        Pos2::new(line_x - 5.0, body_rect.top() + 2.0),
                        Pos2::new(line_x + 5.0, body_rect.bottom() - 4.0),
                    );
                    let (h, d, s) = Self::interact_vertical_splitter(
                        ctx,
                        ui,
                        "right_panel_splitter",
                        hit_rect,
                        lyrics_w,
                        default_right_panel_width(),
                        RIGHT_PANEL_MIN_W,
                        lyrics_max,
                        -1.0,
                        &mut self.config.right_panel_width,
                    );
                    save_needed |= s;
                    (h, d)
                } else {
                    (false, false)
                };

                if left_dragged || right_dragged || save_needed {
                    let (sw, _, lw, _) = self.compute_panel_bounds(total_w, gap, right_pad);
                    sidebar_w = sw;
                    lyrics_w = lw;
                    if save_needed {
                        self.config.save();
                    }
                }

                let sidebar_rect = Rect::from_min_max(
                    body_rect.min,
                    Pos2::new(body_rect.left() + sidebar_w, body_rect.bottom()),
                );
                if self.config.show_sidebar_panel {
                    let mut sb_ui = ui.new_child(
                        egui::UiBuilder::new()
                            .max_rect(sidebar_rect)
                            .layout(Layout::top_down(Align::Min)),
                    );
                    sb_ui.set_clip_rect(sidebar_rect);
                    self.draw_sidebar(&mut sb_ui);
                }

                let content_left = if self.config.show_sidebar_panel {
                    sidebar_rect.right()
                } else {
                    body_rect.left() + 10.0
                };

                if self.config.show_subtitle_panel {
                    let content_right = (body_rect.right() - right_pad - lyrics_w - gap)
                        .max(content_left + 160.0);
                    let content_card = Rect::from_min_max(
                        Pos2::new(content_left, body_rect.top() + 2.0),
                        Pos2::new(content_right, body_rect.bottom() - 4.0),
                    );
                    let right_card = Rect::from_min_max(
                        Pos2::new(content_card.right() + gap, body_rect.top() + 2.0),
                        Pos2::new(body_rect.right() - right_pad, body_rect.bottom() - 4.0),
                    );
                    self.draw_content_pane(ui, content_card);
                    self.draw_right_panel(ui, right_card);
                    Self::paint_splitter_indicator(
                        ui,
                        theme,
                        content_card.right() + gap * 0.5,
                        body_rect.top() + 2.0,
                        body_rect.bottom() - 4.0,
                        right_hovered,
                        right_dragged,
                    );
                } else {
                    let content_card = Rect::from_min_max(
                        Pos2::new(content_left, body_rect.top() + 2.0),
                        Pos2::new(body_rect.right() - right_pad, body_rect.bottom() - 4.0),
                    );
                    self.draw_content_pane(ui, content_card);
                }

                if self.config.show_sidebar_panel {
                    Self::paint_splitter_indicator(
                        ui,
                        theme,
                        sidebar_rect.right(),
                        body_rect.top() + 2.0,
                        body_rect.bottom() - 4.0,
                        left_hovered,
                        left_dragged,
                    );
                }
            }

            // 3. Bottom Bar (Desktop/Compact Player Bar or Mobile Mini-Player + Bottom Nav)
            if !self.now_playing_expanded {
                if layout_mode == LayoutMode::Mobile {
                    self.draw_mobile_mini_player(ui, player_rect);
                    self.draw_mobile_bottom_nav(ui, bottom_nav_rect);
                } else {
                    self.draw_player_bar(ui, player_rect);
                }
            }
        });

        if let Some(body_rect) = drawer_body_rect {
            self.draw_mobile_drawer(ctx, body_rect);
        }

        self.draw_toast(ctx);
        self.draw_search_help_sheet(ctx);
        self.draw_new_playlist_modal(ctx);
        self.draw_add_cloud_modal(ctx);
        self.draw_confirm_dup_playlist_modal(ctx);
        self.draw_settings_modal(ctx);
        self.draw_eq_window(ctx);
    }

    #[cfg(not(target_os = "ios"))]
    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.save_on_exit();
    }

    #[cfg(target_os = "ios")]
    fn on_exit(&mut self) {
        self.save_on_exit();
    }
}

impl MusicPlayerApp {
    fn save_on_exit(&mut self) {
        self.audio.stop();
        crate::cloud::cleanup_temp_cache();
        self.finalize_listen_session();
        self.history.save_if_dirty();
        self.analysis.save_if_dirty();
        self.config.save();
    }
}

/// Picks the widest lyrics-header tier (0 = full, 1 = compact, 2 = minimal)
/// whose left-hand items plus the right-aligned action group fit in `avail` px.
/// Each tier is a list of item widths; consecutive widgets — and the gap
/// before the right group — are separated by `sp` px of item spacing.
fn lyrics_header_tier(tiers: [&[f32]; 3], sp: f32, right_w: f32, avail: f32) -> usize {
    for (i, items) in tiers.iter().enumerate() {
        let left = if items.is_empty() {
            0.0
        } else {
            items.iter().sum::<f32>() + sp * (items.len() as f32 - 1.0) + sp
        };
        if left + right_w <= avail {
            return i;
        }
    }
    2
}

/// Returns `true` when a section title and its right-aligned buttons fit on one
/// row with at least `min_gap` px between them.
fn section_header_inline_fits(
    title_w: f32,
    button_widths: &[f32],
    btn_gap: f32,
    min_gap: f32,
    avail_w: f32,
) -> bool {
    if button_widths.is_empty() {
        return true;
    }
    let buttons_w = button_widths.iter().sum::<f32>()
        + btn_gap * (button_widths.len().saturating_sub(1) as f32);
    title_w + min_gap + buttons_w <= avail_w
}

/// Paints a single line clipped to `clip_rect` with an ellipsis when it exceeds
/// the available width. Returns `true` if the text was truncated.
fn paint_single_line_truncated(
    painter: &egui::Painter,
    clip_rect: Rect,
    left_x: f32,
    center_y: f32,
    text: &str,
    font: FontId,
    color: Color32,
) -> bool {
    let max_w = (clip_rect.right() - left_x).max(0.0);
    if max_w <= 1.0 {
        return !text.is_empty();
    }
    let full_w = painter
        .layout_no_wrap(text.to_string(), font.clone(), color)
        .size()
        .x;
    let mut job = egui::text::LayoutJob::single_section(
        text.to_string(),
        egui::TextFormat::simple(font, color),
    );
    job.wrap.max_width = max_w;
    job.wrap.max_rows = 1;
    job.wrap.break_anywhere = true;
    job.wrap.overflow_character = Some('…');
    let galley = painter.layout_job(job);
    painter.with_clip_rect(clip_rect).galley(
        Pos2::new(left_x, center_y - galley.size().y * 0.5),
        galley,
        color,
    );
    full_w > max_w
}

fn settings_section_label(ui: &mut Ui, theme: Theme, text: &str) {
    ui.add_space(4.0);
    ui.label(
        egui::RichText::new(text)
            .size(11.5)
            .strong()
            .color(theme.text_muted),
    );
}

fn settings_row_text(theme: Theme, text: &str) -> egui::RichText {
    egui::RichText::new(text)
        .size(12.5)
        .color(theme.text_primary)
}

fn settings_card<R>(
    ui: &mut Ui,
    theme: Theme,
    add_contents: impl FnOnce(&mut Ui) -> R,
) -> R {
    egui::Frame::NONE
        .fill(theme.bg_elevated)
        .corner_radius(CornerRadius::same(10))
        .inner_margin(egui::Margin::symmetric(12, 9))
        .show(ui, add_contents)
        .inner
}

fn settings_toggle_row(ui: &mut Ui, theme: Theme, label: &str, value: &mut bool) -> bool {
    let mut changed = false;
    settings_card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(settings_row_text(theme, label));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui_kit::toggle_switch(ui, theme, value).clicked() {
                    changed = true;
                }
            });
        });
    });
    changed
}

fn settings_slider_row(
    ui: &mut Ui,
    theme: Theme,
    label: &str,
    value_text: &str,
    value: &mut f64,
    min: f64,
    max: f64,
    slider_width: f32,
) -> bool {
    let mut changed = false;
    settings_card(ui, theme, |ui| {
        ui.set_min_width(ui.available_width());
        ui.horizontal(|ui| {
            ui.label(settings_row_text(theme, label));
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.label(
                    egui::RichText::new(value_text)
                        .size(12.0)
                        .color(theme.text_secondary),
                );
                let (_, slider_changed) =
                    ui_kit::modern_slider(ui, theme, value, min, max, slider_width);
                if slider_changed {
                    changed = true;
                }
            });
        });
    });
    changed
}

fn reveal_file_in_os(path: &Path) {
    crate::platform::reveal_file_in_os(path);
}

fn open_folder_in_os(path: &Path) {
    crate::platform::open_folder_in_os(path);
}

const SIDEBAR_MIN_W: f32 = 172.0;
const SIDEBAR_MAX_W: f32 = 360.0;
const RIGHT_PANEL_MIN_W: f32 = 240.0;
const RIGHT_PANEL_MAX_W: f32 = 600.0;
const CONTENT_MIN_W: f32 = 260.0;

impl MusicPlayerApp {
    fn compute_panel_bounds(&self, total_w: f32, gap: f32, right_pad: f32) -> (f32, f32, f32, f32) {
        let sidebar_w;
        let sidebar_max;
        if self.config.show_sidebar_panel {
            let reserve_right = if self.config.show_subtitle_panel {
                RIGHT_PANEL_MIN_W + gap
            } else {
                0.0
            };
            let avail_sidebar = (total_w - right_pad - CONTENT_MIN_W - reserve_right).max(SIDEBAR_MIN_W);
            sidebar_max = avail_sidebar.min(SIDEBAR_MAX_W).max(SIDEBAR_MIN_W);
            sidebar_w = self.config.sidebar_width.clamp(SIDEBAR_MIN_W, sidebar_max);
        } else {
            sidebar_max = SIDEBAR_MAX_W;
            sidebar_w = 0.0;
        }

        let lyrics_w;
        let lyrics_max;
        if self.config.show_subtitle_panel {
            let left_used = if self.config.show_sidebar_panel {
                sidebar_w
            } else {
                10.0
            };
            let avail_right = (total_w - left_used - gap - right_pad - CONTENT_MIN_W).max(RIGHT_PANEL_MIN_W);
            lyrics_max = avail_right.min(RIGHT_PANEL_MAX_W).max(RIGHT_PANEL_MIN_W);
            lyrics_w = self.config.right_panel_width.clamp(RIGHT_PANEL_MIN_W, lyrics_max);
        } else {
            lyrics_max = RIGHT_PANEL_MAX_W;
            lyrics_w = 0.0;
        }

        (sidebar_w, sidebar_max, lyrics_w, lyrics_max)
    }

    #[allow(clippy::too_many_arguments)]
    fn interact_vertical_splitter(
        ctx: &egui::Context,
        ui: &mut Ui,
        id_salt: &str,
        hit_rect: Rect,
        current_w: f32,
        default_w: f32,
        min_w: f32,
        max_w: f32,
        grow_sign: f32,
        width_out: &mut f32,
    ) -> (bool, bool, bool) {
        let id = Id::new(id_salt);
        let resp = ui.interact(hit_rect, id, Sense::click_and_drag());
        let mut save_needed = false;

        if resp.drag_started() {
            if let Some(pos) = ctx.input(|i| i.pointer.interact_pos()) {
                ctx.data_mut(|d| d.insert_temp(id, (pos.x, current_w)));
            }
        }
        if resp.dragged() {
            if let (Some(pos), Some((start_x, start_w))) = (
                ctx.input(|i| i.pointer.interact_pos()),
                ctx.data(|d| d.get_temp::<(f32, f32)>(id)),
            ) {
                *width_out = (start_w + (pos.x - start_x) * grow_sign).clamp(min_w, max_w);
            }
        }
        if resp.drag_stopped() {
            ctx.data_mut(|d| d.remove::<(f32, f32)>(id));
            save_needed = true;
        }
        if resp.double_clicked() {
            *width_out = default_w.clamp(min_w, max_w);
            save_needed = true;
        }

        let hovered = resp.hovered();
        let dragged = resp.dragged();
        if hovered || dragged {
            ctx.set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
        }
        (hovered, dragged, save_needed)
    }

    fn paint_splitter_indicator(
        ui: &Ui,
        theme: Theme,
        line_x: f32,
        top: f32,
        bottom: f32,
        hovered: bool,
        dragged: bool,
    ) {
        if !hovered && !dragged {
            return;
        }
        let (half_w, color) = if dragged {
            (1.5, theme.accent)
        } else {
            let c = theme.text_secondary;
            (1.0, Color32::from_rgba_unmultiplied(c.r(), c.g(), c.b(), 140))
        };
        let bar = Rect::from_min_max(
            Pos2::new(line_x - half_w, top + 8.0),
            Pos2::new(line_x + half_w, (bottom - 8.0).max(top + 16.0)),
        );
        ui.painter().rect_filled(bar, CornerRadius::same(2), color);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolver<'a>(tracks: &'a [PathBuf]) -> impl Fn(&Path) -> Option<usize> + 'a {
        move |p| tracks.iter().position(|t| t == p)
    }

    #[test]
    fn recent_added_ranges_respect_age_and_unknown_dates() {
        let now = 1_000_000_000u64;
        let day = 86_400u64;
        assert!(AddedWithin::Day.includes(now - day, now));
        assert!(!AddedWithin::Day.includes(now - day - 1, now));
        assert!(AddedWithin::Week.includes(now - 7 * day, now));
        assert!(!AddedWithin::Week.includes(now - 7 * day - 1, now));
        assert!(AddedWithin::Month.includes(now - 30 * day, now));
        assert!(!AddedWithin::Year.includes(now - 366 * day, now));
        assert!(AddedWithin::Year.includes(now, now));
        assert!(!AddedWithin::Day.includes(0, now));
        assert!(AddedWithin::All.includes(0, now));
    }

    #[test]
    fn layout_mode_adapts_to_viewport_width() {
        assert_eq!(layout_mode_for_width(375.0), LayoutMode::Mobile);
        assert_eq!(layout_mode_for_width(639.0), LayoutMode::Mobile);
        assert_eq!(layout_mode_for_width(640.0), LayoutMode::Compact);
        assert_eq!(layout_mode_for_width(820.0), LayoutMode::Compact);
        assert_eq!(layout_mode_for_width(959.0), LayoutMode::Compact);
        assert_eq!(layout_mode_for_width(960.0), LayoutMode::Desktop);
        assert_eq!(layout_mode_for_width(1440.0), LayoutMode::Desktop);
    }

    #[test]
    fn playback_history_navigates_prev_and_next_in_shuffle() {
        let tracks: Vec<PathBuf> = ["a.mp3", "b.mp3", "c.mp3", "d.mp3"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let resolve = resolver(&tracks);

        let mut h = PlaybackHistory::default();
        h.push(tracks[2].clone()); // c
        h.push(tracks[0].clone()); // a
        h.push(tracks[3].clone()); // d
        assert_eq!(h.cursor, Some(2));

        // Prev -> a
        let (pos, idx) = h.prev_candidate(&resolve).unwrap();
        assert_eq!((pos, idx), (1, 0));
        h.set_cursor(pos);

        // Prev -> c
        let (pos, idx) = h.prev_candidate(&resolve).unwrap();
        assert_eq!((pos, idx), (0, 2));
        h.set_cursor(pos);

        // Prev at start -> None
        assert!(h.prev_candidate(&resolve).is_none());

        // Next -> a
        let (pos, idx) = h.next_candidate(&resolve).unwrap();
        assert_eq!((pos, idx), (1, 0));
        h.set_cursor(pos);

        // Playing a new track 'b' from middle truncates 'd'
        h.push(tracks[1].clone());
        assert_eq!(h.entries, vec![tracks[2].clone(), tracks[0].clone(), tracks[1].clone()]);
        assert_eq!(h.cursor, Some(2));
        assert!(h.next_candidate(&resolve).is_none());
    }

    #[test]
    fn playback_history_skips_missing_tracks() {
        let tracks: Vec<PathBuf> = ["a.mp3", "c.mp3"].iter().map(PathBuf::from).collect();
        let resolve = resolver(&tracks);

        let mut h = PlaybackHistory::default();
        h.push(PathBuf::from("a.mp3"));
        h.push(PathBuf::from("deleted.mp3"));
        h.push(PathBuf::from("c.mp3"));

        let (pos, idx) = h.prev_candidate(&resolve).unwrap();
        assert_eq!((pos, idx), (0, 0));
    }

    #[test]
    fn lyrics_header_tier_picks_first_fitting_tier() {
        let sp = 8.0;
        let right = 190.0;
        // Full: title 100 + space 4, dot 8 + status 60, labeled toggle 130
        // -> 302 + 4*8 + 8 + 190 = 532
        let full = [100.0f32, 4.0, 8.0, 60.0, 130.0];
        // Compact: title + space, dot, icon-only toggle
        // -> 136 + 3*8 + 8 + 190 = 358
        let compact = [100.0f32, 4.0, 8.0, 24.0];
        // Minimal: icon-only toggle -> 24 + 8 + 190 = 222
        let minimal = [24.0f32];
        let tiers = [&full[..], &compact[..], &minimal[..]];

        assert_eq!(lyrics_header_tier(tiers, sp, right, 532.0), 0);
        assert_eq!(lyrics_header_tier(tiers, sp, right, 531.0), 1);
        assert_eq!(lyrics_header_tier(tiers, sp, right, 358.0), 1);
        assert_eq!(lyrics_header_tier(tiers, sp, right, 357.0), 2);
        // Below even the minimal tier: last resort, still 2.
        assert_eq!(lyrics_header_tier(tiers, sp, right, 222.0), 2);
        assert_eq!(lyrics_header_tier(tiers, sp, right, 100.0), 2);

        // An empty tier only needs room for the right group.
        let empty_tiers: [&[f32]; 3] = [&[], &[24.0], &[24.0]];
        assert_eq!(lyrics_header_tier(empty_tiers, sp, right, 190.0), 0);
    }

    #[test]
    fn section_header_inline_fits_respects_available_width() {
        // Title 100 + min_gap 16 + buttons (100 + 110 + 90) + gaps (2 * 8) = 432
        let three_buttons = [100.0f32, 110.0, 90.0];
        assert!(section_header_inline_fits(100.0, &three_buttons, 8.0, 16.0, 620.0));
        assert!(section_header_inline_fits(100.0, &three_buttons, 8.0, 16.0, 432.0));
        assert!(!section_header_inline_fits(100.0, &three_buttons, 8.0, 16.0, 431.9));

        // Adding a 4th Delete button increases needed width to 432 + 8 + 60 = 500
        let four_buttons = [100.0f32, 110.0, 90.0, 60.0];
        assert!(!section_header_inline_fits(100.0, &four_buttons, 8.0, 16.0, 480.0));
        assert!(section_header_inline_fits(100.0, &four_buttons, 8.0, 16.0, 500.0));

        // No buttons always fit inline.
        assert!(section_header_inline_fits(100.0, &[], 8.0, 16.0, 50.0));
    }

    #[test]
    fn shuffle_queue_plays_each_track_once_without_repeats() {
        let mut paths: Vec<PathBuf> = (0..50).map(|i| PathBuf::from(format!("t{i}.mp3"))).collect();
        paths.push(PathBuf::from("t0.mp3")); // duplicate should be deduplicated
        let lookup: HashMap<PathBuf, usize> = paths
            .iter()
            .take(50)
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let resolve = |p: &Path| lookup.get(p).copied();

        let mut q = ShuffleQueue::default();
        q.build(paths, None, None);
        assert_eq!(q.order.len(), 50);

        let mut played = Vec::new();
        let (first_pos, first_idx) = q.first_candidate(resolve).unwrap();
        q.set_cursor(first_pos);
        played.push(first_idx);

        while let Some((next_pos, next_idx)) = q.next_candidate(resolve) {
            assert_eq!(q.upcoming_paths().first().map(|p| resolve(p).unwrap()), Some(next_idx));
            q.set_cursor(next_pos);
            played.push(next_idx);
        }

        assert_eq!(played.len(), 50);
        let unique: HashSet<usize> = played.into_iter().collect();
        assert_eq!(unique.len(), 50);
        assert!(q.upcoming_paths().is_empty());
    }

    #[test]
    fn shuffle_queue_anchors_current_track_at_front() {
        let paths: Vec<PathBuf> = (0..20).map(|i| PathBuf::from(format!("s{i}.flac"))).collect();
        let anchor = paths[7].clone();

        let mut q = ShuffleQueue::default();
        q.build(paths, Some(&anchor), None);

        assert_eq!(q.order.len(), 20);
        assert_eq!(q.order[0], anchor);
        assert_eq!(q.cursor, Some(0));
        assert_eq!(q.upcoming_paths().len(), 19);
        assert!(!q.upcoming_paths().contains(&anchor));
        let unique: HashSet<&PathBuf> = q.order.iter().collect();
        assert_eq!(unique.len(), 20);
    }

    #[test]
    fn shuffle_queue_navigates_prev_and_next_consistently() {
        let paths = vec![
            PathBuf::from("a.mp3"),
            PathBuf::from("b.mp3"),
            PathBuf::from("c.mp3"),
            PathBuf::from("d.mp3"),
        ];
        let lookup: HashMap<PathBuf, usize> = paths
            .iter()
            .enumerate()
            .map(|(i, p)| (p.clone(), i))
            .collect();
        let resolve = |p: &Path| lookup.get(p).copied();

        let mut q = ShuffleQueue::default();
        q.build(paths, None, None);
        q.set_cursor(0);
        assert!(q.prev_candidate(resolve).is_none());

        let (p1, i1) = q.next_candidate(resolve).unwrap();
        assert_eq!(p1, 1);
        q.set_cursor(p1);
        let (p2, i2) = q.next_candidate(resolve).unwrap();
        assert_eq!(p2, 2);
        q.set_cursor(p2);

        let (back_p, back_i) = q.prev_candidate(resolve).unwrap();
        assert_eq!((back_p, back_i), (1, i1));
        q.set_cursor(back_p);
        assert_eq!(q.next_candidate(resolve), Some((2, i2)));
        assert_eq!(q.upcoming_paths()[0], q.order[2]);
    }

    #[test]
    fn shuffle_queue_skips_missing_tracks_and_avoids_back_to_back_repeat() {
        let paths = vec![
            PathBuf::from("a.mp3"),
            PathBuf::from("deleted.mp3"),
            PathBuf::from("c.mp3"),
        ];
        let mut q = ShuffleQueue::default();
        q.order = paths;
        q.cursor = Some(0);
        let resolve = |p: &Path| match p.to_str() {
            Some("a.mp3") => Some(0),
            Some("c.mp3") => Some(2),
            _ => None,
        };
        assert_eq!(q.next_candidate(resolve), Some((2, 2)));

        let last = PathBuf::from("a.mp3");
        for _ in 0..20 {
            q.build(
                vec![PathBuf::from("a.mp3"), PathBuf::from("b.mp3")],
                None,
                Some(&last),
            );
            assert_eq!(q.order[0], PathBuf::from("b.mp3"));
        }
    }
}
