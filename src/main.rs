#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod app;
mod apple_ui;
mod audio;
mod config;
mod i18n;
mod metadata;
mod playlists;
mod recommend;
mod subtitles;

use app::MusicPlayerApp;
use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

pub static PROC_START: OnceLock<Instant> = OnceLock::new();

/// User data folder under %APPDATA%.
pub const APPDATA_DIR: &str = "RustMusic";
const LEGACY_APPDATA_DIR: &str = "NTMusicPlayer";

fn migrate_legacy_dir(base: &std::path::Path) {
    let new_dir = base.join(APPDATA_DIR);
    let old_dir = base.join(LEGACY_APPDATA_DIR);
    if !new_dir.exists() && old_dir.is_dir() {
        let _ = std::fs::rename(&old_dir, &new_dir);
    }
}

/// Move pre-rename data to the new location so existing config, cache and playlists survive.
fn migrate_legacy_data() {
    if let Ok(appdata) = std::env::var("APPDATA") {
        migrate_legacy_dir(&std::path::PathBuf::from(appdata));
    }
    for (old, new) in [
        ("nt_music_player_config.json", "rustmusic_config.json"),
        ("nt_music_player_cache.json", "rustmusic_cache.json"),
    ] {
        if !std::path::Path::new(new).exists() && std::path::Path::new(old).exists() {
            let _ = std::fs::rename(old, new);
        }
    }
}

/// Startup instrumentation: writes timestamped lines to
/// %APPDATA%\RustMusic\startup.log (rewritten each launch).
pub fn slog(msg: &str) {
    use std::sync::Mutex;
    static LINES: Mutex<Option<Vec<String>>> = Mutex::new(None);
    let t = PROC_START.get().map(|s| s.elapsed()).unwrap_or_default();
    let line = format!("[{:>9.1?}] {msg}", t);
    eprintln!("{line}");
    let mut guard = LINES.lock().unwrap();
    let buf = guard.get_or_insert_with(Vec::new);
    buf.push(line);
    let text = buf.join("\n");
    if let Ok(appdata) = std::env::var("APPDATA") {
        let dir = std::path::PathBuf::from(appdata).join(APPDATA_DIR);
        if let Ok(mut f) = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(true)
            .open(dir.join("startup.log"))
        {
            use std::io::Write;
            let _ = writeln!(f, "{text}");
        }
    }
}

/// Time from OS process creation to now (includes exe load + AV scan before main).
#[cfg(target_os = "windows")]
fn loader_elapsed() -> Option<std::time::Duration> {
    use std::time::{SystemTime, UNIX_EPOCH};
    #[link(name = "kernel32")]
    extern "system" {
        fn GetProcessTimes(
            process: *mut std::ffi::c_void,
            creation: *mut i64,
            exit: *mut i64,
            kernel: *mut i64,
            user: *mut i64,
        ) -> i32;
    }
    unsafe {
        let mut creation: i64 = 0;
        let mut exit: i64 = 0;
        let mut kernel: i64 = 0;
        let mut user: i64 = 0;
        if GetProcessTimes(-1i64 as *mut _, &mut creation, &mut exit, &mut kernel, &mut user) == 0 {
            return None;
        }
        // FILETIME epoch (1601) -> SystemTime epoch (1970), in nanoseconds
        const FILETIME_TO_UNIX: u64 = 11_644_473_600_000_000_000;
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()?
            .as_nanos() as u64
            + FILETIME_TO_UNIX;
        Some(std::time::Duration::from_nanos(now - (creation as u64) * 100))
    }
}

#[cfg(not(target_os = "windows"))]
fn loader_elapsed() -> Option<std::time::Duration> {
    None
}

fn build_font_definitions(include_fallbacks: bool) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();

    // 1. All Pretendard weights, embedded in the binary (SIL OFL licensed).
    let weights: Vec<(String, &'static [u8])> = vec![
        ("pretendard_thin".to_owned(), include_bytes!("../assets/fonts/Pretendard-Thin.otf") as &'static [u8]),
        ("pretendard_extralight".to_owned(), include_bytes!("../assets/fonts/Pretendard-ExtraLight.otf") as &'static [u8]),
        ("pretendard_light".to_owned(), include_bytes!("../assets/fonts/Pretendard-Light.otf") as &'static [u8]),
        ("pretendard_regular".to_owned(), include_bytes!("../assets/fonts/Pretendard-Regular.otf") as &'static [u8]),
        ("pretendard_medium".to_owned(), include_bytes!("../assets/fonts/Pretendard-Medium.otf") as &'static [u8]),
        ("pretendard_semibold".to_owned(), include_bytes!("../assets/fonts/Pretendard-SemiBold.otf") as &'static [u8]),
        ("pretendard_bold".to_owned(), include_bytes!("../assets/fonts/Pretendard-Bold.otf") as &'static [u8]),
        ("pretendard_extrabold".to_owned(), include_bytes!("../assets/fonts/Pretendard-ExtraBold.otf") as &'static [u8]),
        ("pretendard_black".to_owned(), include_bytes!("../assets/fonts/Pretendard-Black.otf") as &'static [u8]),
    ];
    for (name, bytes) in &weights {
        fonts
            .font_data
            .insert(name.clone(), Arc::new(FontData::from_static(bytes)));
    }

    let mut fallbacks: Vec<String> = Vec::new();
    if include_fallbacks {
        // 2. World-script fallbacks (Noto Sans, embedded; SIL OFL licensed).
        // Covers every script used by languages with 10M+ speakers.
        // Only used for glyphs Pretendard lacks; kept last in every family.
        macro_rules! noto {
            ($id:literal, $file:literal) => {
                fonts.font_data.insert(
                    $id.to_owned(),
                    Arc::new(FontData::from_static(include_bytes!($file))),
                );
            };
        }
        noto!("latinext_fb", "../assets/fonts/NotoSans-LatinExt.ttf");
        noto!("vietnamese_fb", "../assets/fonts/NotoSans-Vietnamese.ttf");
        noto!("cyrillic_fb", "../assets/fonts/NotoSans-Cyrillic.ttf");
        noto!("cyrillicext_fb", "../assets/fonts/NotoSans-CyrillicExt.ttf");
        noto!("greek_fb", "../assets/fonts/NotoSans-Greek.ttf");
        noto!("arabic_fb", "../assets/fonts/NotoSansArabic-Regular.ttf");
        noto!("devanagari_fb", "../assets/fonts/NotoSansDevanagari-Regular.ttf");
        noto!("bengali_fb", "../assets/fonts/NotoSansBengali-Regular.ttf");
        noto!("gurmukhi_fb", "../assets/fonts/NotoSansGurmukhi-Regular.ttf");
        noto!("gujarati_fb", "../assets/fonts/NotoSansGujarati-Regular.ttf");
        noto!("oriya_fb", "../assets/fonts/NotoSansOriya-Regular.ttf");
        noto!("tamil_fb", "../assets/fonts/NotoSansTamil-Regular.ttf");
        noto!("telugu_fb", "../assets/fonts/NotoSansTelugu-Regular.ttf");
        noto!("kannada_fb", "../assets/fonts/NotoSansKannada-Regular.ttf");
        noto!("malayalam_fb", "../assets/fonts/NotoSansMalayalam-Regular.ttf");
        noto!("sinhala_fb", "../assets/fonts/NotoSansSinhala-Regular.ttf");
        noto!("thai_fb", "../assets/fonts/NotoSansThai-Regular.ttf");
        noto!("myanmar_fb", "../assets/fonts/NotoSansMyanmar-Regular.ttf");
        noto!("khmer_fb", "../assets/fonts/NotoSansKhmer-Regular.ttf");
        noto!("ethiopic_fb", "../assets/fonts/NotoSansEthiopic-Regular.ttf");
        noto!("jp_fb", "../assets/fonts/NotoSansJP-Regular.ttf");
        noto!("sc_fb", "../assets/fonts/NotoSansSC-Regular.ttf");
        noto!("tc_fb", "../assets/fonts/NotoSansTC-Regular.ttf");
        fallbacks = vec![
            "latinext_fb".to_owned(),
            "vietnamese_fb".to_owned(),
            "cyrillic_fb".to_owned(),
            "cyrillicext_fb".to_owned(),
            "greek_fb".to_owned(),
            "arabic_fb".to_owned(),
            "devanagari_fb".to_owned(),
            "bengali_fb".to_owned(),
            "gurmukhi_fb".to_owned(),
            "gujarati_fb".to_owned(),
            "oriya_fb".to_owned(),
            "tamil_fb".to_owned(),
            "telugu_fb".to_owned(),
            "kannada_fb".to_owned(),
            "malayalam_fb".to_owned(),
            "sinhala_fb".to_owned(),
            "thai_fb".to_owned(),
            "myanmar_fb".to_owned(),
            "khmer_fb".to_owned(),
            "ethiopic_fb".to_owned(),
            "jp_fb".to_owned(),
            "sc_fb".to_owned(),
            "tc_fb".to_owned(),
        ];
    }

    // 3. Every family starts with a Pretendard weight. Short names expose all weights.
    let mut proportional = vec!["pretendard_regular".to_owned()];
    proportional.extend(fallbacks.iter().cloned());
    fonts.families.insert(FontFamily::Proportional, proportional.clone());
    fonts.families.insert(FontFamily::Monospace, proportional);
    for (family, weight) in [
        ("thin", "pretendard_thin"),
        ("extralight", "pretendard_extralight"),
        ("light", "pretendard_light"),
        ("medium", "pretendard_medium"),
        ("semibold", "pretendard_semibold"),
        ("bold", "pretendard_bold"),
        ("extra_bold", "pretendard_extrabold"),
        ("black", "pretendard_black"),
    ] {
        let mut fam = vec![weight.to_owned()];
        fam.extend(fallbacks.iter().cloned());
        fonts.families.insert(FontFamily::Name(family.into()), fam);
    }

    fonts
}

fn load_app_fonts(ctx: &egui::Context) {
    // Parse only Regular+Bold synchronously (OTF parsing is the startup bottleneck);
    // everything else loads in the background and repaints when ready.
    let mut fonts = FontDefinitions::default();
    fonts.font_data.insert(
        "pretendard_regular".to_owned(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Pretendard-Regular.otf"))),
    );
    fonts.font_data.insert(
        "pretendard_bold".to_owned(),
        Arc::new(FontData::from_static(include_bytes!("../assets/fonts/Pretendard-Bold.otf"))),
    );
    fonts.families.insert(
        FontFamily::Proportional,
        vec!["pretendard_regular".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Monospace,
        vec!["pretendard_regular".to_owned()],
    );
    fonts.families.insert(
        FontFamily::Name("bold".into()),
        vec!["pretendard_bold".to_owned()],
    );
    ctx.set_fonts(fonts);

    let ctx = ctx.clone();
    std::thread::spawn(move || {
        ctx.set_fonts(build_font_definitions(true));
        crate::slog("full font set installed");
        ctx.request_repaint();
    });
}

#[cfg(target_os = "windows")]
pub fn set_windows_window_border(hwnd: isize, dark: bool) {
    use std::ffi::c_void;

    #[link(name = "dwmapi")]
    extern "system" {
        fn DwmSetWindowAttribute(
            hwnd: *mut c_void,
            dw_attribute: u32,
            pv_attribute: *const c_void,
            cb_attribute: u32,
        ) -> i32;
    }

    const DWMWA_WINDOW_CORNER_PREFERENCE: u32 = 33;
    const DWMWCP_ROUND: u32 = 2;
    const DWMWA_BORDER_COLOR: u32 = 34;
    // Crisp subtle border (Win32 COLORREF 0x00BBGGRR)
    const BORDER_DARK: u32 = 0x00484242;
    const BORDER_LIGHT: u32 = 0x00C8C4C4;

    let hwnd_ptr = hwnd as *mut c_void;
    let border_color = if dark { BORDER_DARK } else { BORDER_LIGHT };
    unsafe {
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd_ptr,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
        let _ = DwmSetWindowAttribute(
            hwnd_ptr,
            DWMWA_BORDER_COLOR,
            &border_color as *const u32 as *const c_void,
            std::mem::size_of::<u32>() as u32,
        );
    }
}

#[cfg(not(target_os = "windows"))]
pub fn set_windows_window_border(_hwnd: isize, _dark: bool) {}

/// Paint the window's class background with the app shell color so the borderless
/// window reads as a solid dark panel immediately, instead of transparent until
/// egui's first (slow on some GPU/driver combos) paint.
#[cfg(target_os = "windows")]
fn set_window_class_bg(hwnd: isize, dark: bool) {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn SetClassLongPtrW(hwnd: *mut c_void, index: i32, new_value: isize) -> isize;
        fn CreateSolidBrush(color: u32) -> *mut c_void;
    }
    const GCL_HBRBACKGROUND: i32 = -10;
    // COLORREF is 0x00BBGGRR; shell bg is rgb(17,17,21) dark / rgb(243,243,247) light.
    let color: u32 = if dark { 0x0015_1111 } else { 0x00F7_F3F3 };
    unsafe {
        let brush = CreateSolidBrush(color);
        SetClassLongPtrW(hwnd as *mut c_void, GCL_HBRBACKGROUND, brush as isize);
    }
}

#[cfg(not(target_os = "windows"))]
fn set_window_class_bg(_hwnd: isize, _dark: bool) {}

#[cfg(target_os = "windows")]
fn extract_win32_hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::Win32(win32) = handle.as_raw() {
            return Some(win32.hwnd.get());
        }
    }
    None
}

#[cfg(not(target_os = "windows"))]
fn extract_win32_hwnd(_cc: &eframe::CreationContext<'_>) -> Option<isize> {
    None
}

fn load_window_icon() -> Option<Arc<egui::IconData>> {
    let img = image::load_from_memory(include_bytes!("../assets/icon.png"))
        .ok()?
        .into_rgba8();
    let (width, height) = img.dimensions();
    Some(Arc::new(egui::IconData {
        rgba: img.into_raw(),
        width,
        height,
    }))
}

fn main() -> eframe::Result<()> {
    migrate_legacy_data();
    PROC_START.set(Instant::now()).ok();
    if let Some(d) = loader_elapsed() {
        slog(&format!("main entry (process creation -> main: {d:?})"));
    } else {
        slog("main entry");
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Rust Music")
        .with_inner_size([1240.0, 780.0])
        .with_min_inner_size([880.0, 560.0])
        .with_decorations(false);
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }
    slog("viewport ready");
    let options = eframe::NativeOptions {
        viewport,
        // wgpu first-paints in ~0.7s on this machine; glow (OpenGL) stalls its
        // first draw ~4s here (driver/shader issue on this hybrid-GPU setup).
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    eframe::run_native(
        "Rust Music",
        options,
        Box::new(move |cc| {
            slog("run_native callback entered (window created)");
            let hwnd = extract_win32_hwnd(cc);
            let cfg = config::AppConfig::load();
            if let Some(h) = hwnd {
                set_windows_window_border(h, cfg.dark_mode);
                set_window_class_bg(h, cfg.dark_mode);
            }
            load_app_fonts(&cc.egui_ctx);
            let app = MusicPlayerApp::new(cc, hwnd);
            slog("app constructed");
            Ok(Box::new(app))
        }),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn legacy_appdata_moves_to_new_dir() {
        let base = std::env::temp_dir().join(format!("rustmusic_migrate_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        let old = base.join(LEGACY_APPDATA_DIR);
        std::fs::create_dir_all(old.join("Playlists")).unwrap();
        std::fs::write(old.join("config.json"), "keep").unwrap();

        migrate_legacy_dir(&base);

        assert_eq!(
            std::fs::read_to_string(base.join(APPDATA_DIR).join("config.json")).unwrap(),
            "keep"
        );
        assert!(!old.exists());
        let _ = std::fs::remove_dir_all(&base);
    }
}
