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
    #[serde(default = "default_true")]
    pub auto_fetch_synced_lyrics: bool,
    #[serde(default)]
    pub liked_paths: Vec<PathBuf>,
    #[serde(default = "default_lang")]
    pub language: String,
}

fn default_true() -> bool {
    true
}

fn default_lang() -> String {
    "ko".to_owned()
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
            auto_fetch_synced_lyrics: true,
            liked_paths: Vec::new(),
            language: default_lang(),
        }
    }
}

impl AppConfig {
    pub fn config_path() -> PathBuf {
        if let Ok(appdata) = std::env::var("APPDATA") {
            let dir = PathBuf::from(appdata).join("NTMusicPlayer");
            let _ = std::fs::create_dir_all(&dir);
            return dir.join("config.json");
        }
        PathBuf::from("nt_music_player_config.json")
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
