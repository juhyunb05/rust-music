use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RepeatMode {
    Off,
    All,
    One,
}

impl Default for RepeatMode {
    fn default() -> Self {
        RepeatMode::Off
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    Light,
    Dark,
    System,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct AppConfig {
    pub directories: Vec<PathBuf>,
    pub volume: f32,
    pub repeat_mode: RepeatMode,
    pub shuffle: bool,
    pub auto_scroll_subtitles: bool,
    pub subtitle_font_size: f32,
    pub show_subtitle_panel: bool,
    #[serde(default = "default_true")]
    pub show_sidebar_panel: bool,
    #[serde(default = "default_sidebar_width")]
    pub sidebar_width: f32,
    #[serde(default = "default_right_panel_width")]
    pub right_panel_width: f32,
    #[serde(default = "default_true")]
    pub dark_mode: bool,
    #[serde(default)]
    pub theme_mode: Option<ThemeMode>,
    #[serde(default = "default_true")]
    pub auto_fetch_synced_lyrics: bool,
    #[serde(default)]
    pub liked_paths: Vec<PathBuf>,
    #[serde(default = "default_lang")]
    pub language: String,
    #[serde(default = "default_ui_scale")]
    pub ui_scale: f32,
    #[serde(default = "default_seek_step")]
    pub seek_step_secs: f64,
    #[serde(default)]
    pub resume_last_track: bool,
    #[serde(default)]
    pub last_track_path: Option<PathBuf>,
    #[serde(default = "default_true")]
    pub scan_on_startup: bool,
    #[serde(default = "default_true")]
    pub likes_autosync: bool,
    #[serde(default)]
    pub lyrics_sync_offset_ms: i64,
    #[serde(default = "default_true")]
    pub recommendations_enabled: bool,
    #[serde(default = "default_true")]
    pub record_history: bool,
    #[serde(default)]
    pub eq_enabled: bool,
    #[serde(default = "default_eq_gains")]
    pub eq_gains: [f32; 10],
    /// Per-band bandwidth (Q). 1.0 is the neutral default.
    #[serde(default = "default_eq_q")]
    pub eq_q: [f32; 10],
    /// Global EQ output trim in dB, applied before the band chain.
    #[serde(default)]
    pub eq_preamp: f32,
    #[serde(default)]
    pub normalize_volume: bool,
}

fn default_true() -> bool {
    true
}

fn default_ui_scale() -> f32 {
    1.0
}

fn default_seek_step() -> f64 {
    5.0
}

fn default_lang() -> String {
    "ko".to_owned()
}

fn default_eq_gains() -> [f32; 10] {
    [0.0; 10]
}

fn default_eq_q() -> [f32; 10] {
    [1.0; 10]
}

pub fn default_sidebar_width() -> f32 {
    212.0
}

pub fn default_right_panel_width() -> f32 {
    340.0
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            directories: Vec::new(),
            volume: 0.85,
            repeat_mode: RepeatMode::Off,
            shuffle: false,
            auto_scroll_subtitles: true,
            subtitle_font_size: 20.0,
            show_subtitle_panel: true,
            show_sidebar_panel: true,
            sidebar_width: default_sidebar_width(),
            right_panel_width: default_right_panel_width(),
            dark_mode: true,
            theme_mode: None,
            auto_fetch_synced_lyrics: true,
            liked_paths: Vec::new(),
            language: default_lang(),
            ui_scale: default_ui_scale(),
            seek_step_secs: default_seek_step(),
            resume_last_track: false,
            last_track_path: None,
            scan_on_startup: true,
            likes_autosync: true,
            lyrics_sync_offset_ms: 0,
            recommendations_enabled: true,
            record_history: true,
            eq_enabled: false,
            eq_gains: default_eq_gains(),
            eq_q: default_eq_q(),
            eq_preamp: 0.0,
            normalize_volume: false,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let dir = PathBuf::from(appdata).join(crate::APPDATA_DIR);
            let _ = std::fs::create_dir_all(&dir);
            return dir.join("config.json");
        }
        PathBuf::from("rustmusic_config.json")
    }

    pub fn load() -> Self {
        let path = Self::config_path();
        if let Ok(data) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<AppConfig>(&data) {
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = Self::config_path();
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}
