pub mod app;
pub mod apple_ui;
pub mod audio;
pub mod cloud;
pub mod cloud_sync;
pub mod config;
pub mod i18n;
pub mod metadata;
pub mod musicolet_backup;
pub mod platform;
pub mod playlists;
pub mod recommend;
pub mod subtitles;

use app::MusicPlayerApp;
use egui::{FontData, FontDefinitions, FontFamily};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

pub static PROC_START: OnceLock<Instant> = OnceLock::new();

/// User data folder:
/// - Windows: `%APPDATA%\RustMusic`
/// - macOS / iOS: `~/Library/Application Support/RustMusic`
/// - Android: `<internal_data_path>/RustMusic`
/// - Linux/other Unix: `$XDG_DATA_HOME/RustMusic` or `~/.local/share/RustMusic`
pub const APPDATA_DIR: &str = "RustMusic";
const LEGACY_APPDATA_DIR: &str = "NTMusicPlayer";

fn user_data_base() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return std::env::var_os("APPDATA").map(std::path::PathBuf::from);
    }
    #[cfg(any(target_os = "macos", target_os = "ios"))]
    {
        return std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join("Library").join("Application Support"));
    }
    #[cfg(target_os = "android")]
    {
        if let Some(dir) = platform::android_data_dir() {
            return Some(dir);
        }
        return std::env::var_os("HOME").map(std::path::PathBuf::from);
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "ios"), not(target_os = "android")))]
    {
        if let Some(xdg) = std::env::var_os("XDG_DATA_HOME") {
            let p = std::path::PathBuf::from(xdg);
            if p.is_absolute() {
                return Some(p);
            }
        }
        return std::env::var_os("HOME")
            .map(|h| std::path::PathBuf::from(h).join(".local").join("share"));
    }
}

/// Returns the app's persistent data directory, creating it if needed.
pub fn app_data_dir() -> std::path::PathBuf {
    let dir = match user_data_base() {
        Some(base) => base.join(APPDATA_DIR),
        None => std::path::PathBuf::from("."),
    };
    let _ = std::fs::create_dir_all(&dir);
    dir
}

/// Returns the user's Music directory if available on the current platform.
/// - Windows: `%USERPROFILE%\Music`
/// - macOS / Linux: `$HOME/Music`
/// - iOS: `$HOME/Documents` (exposed in the iOS Files app via `UIFileSharingEnabled`)
/// - Android: `/storage/emulated/0/Music` (falling back to app external files dir)
pub fn user_music_dir() -> Option<std::path::PathBuf> {
    #[cfg(target_os = "windows")]
    {
        return std::env::var_os("USERPROFILE").map(|h| std::path::PathBuf::from(h).join("Music"));
    }
    #[cfg(target_os = "ios")]
    {
        let dir = std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Documents"));
        if let Some(ref d) = dir {
            let _ = std::fs::create_dir_all(d);
        }
        return dir;
    }
    #[cfg(target_os = "android")]
    {
        let shared = std::path::PathBuf::from("/storage/emulated/0/Music");
        if shared.is_dir() {
            return Some(shared);
        }
        if let Some(ext) = platform::android_external_dir() {
            let m = ext.join("Music");
            let _ = std::fs::create_dir_all(&m);
            return Some(m);
        }
        return Some(app_data_dir().join("Music"));
    }
    #[cfg(not(any(target_os = "windows", target_os = "ios", target_os = "android")))]
    {
        std::env::var_os("HOME").map(|h| std::path::PathBuf::from(h).join("Music"))
    }
}

fn migrate_legacy_dir(base: &std::path::Path) {
    let new_dir = base.join(APPDATA_DIR);
    let old_dir = base.join(LEGACY_APPDATA_DIR);
    if !new_dir.exists() && old_dir.is_dir() {
        let _ = std::fs::rename(&old_dir, &new_dir);
    }
}

/// Move pre-rename data to the new location so existing config, cache and playlists survive.
fn migrate_legacy_data() {
    if let Some(base) = user_data_base() {
        migrate_legacy_dir(&base);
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
/// `<app_data_dir>/startup.log` (rewritten each launch).
pub fn slog(msg: &str) {
    use std::sync::Mutex;
    static LINES: Mutex<Option<Vec<String>>> = Mutex::new(None);
    let t = PROC_START.get().map(|s| s.elapsed()).unwrap_or_default();
    let line = format!("[{:>9.1?}] {msg}", t);
    #[cfg(target_os = "android")]
    log::info!("{line}");
    #[cfg(not(target_os = "android"))]
    eprintln!("{line}");
    let mut guard = LINES.lock().unwrap();
    let buf = guard.get_or_insert_with(Vec::new);
    buf.push(line);
    let text = buf.join("\n");
    if let Some(base) = user_data_base() {
        let dir = base.join(APPDATA_DIR);
        let _ = std::fs::create_dir_all(&dir);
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

const CRASH_LOG_FILE: &str = "crash.log";
const RUNNING_MARKER_FILE: &str = "session.running";

fn utc_timestamp(now: std::time::SystemTime) -> String {
    let secs = now
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let days = (secs / 86_400) as i64;
    let sod = secs % 86_400;
    let z = days + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + if month <= 2 { 1 } else { 0 };
    format!(
        "{year:04}-{month:02}-{day:02} {:02}:{:02}:{:02} UTC",
        sod / 3600,
        (sod % 3600) / 60,
        sod % 60
    )
}

fn crash_record(dir: &std::path::Path, kind: &str, body: &str) {
    use std::io::Write;
    let _ = std::fs::create_dir_all(dir);
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(dir.join(CRASH_LOG_FILE))
    {
        let _ = writeln!(
            f,
            "\n===== {kind} | {} =====",
            utc_timestamp(std::time::SystemTime::now())
        );
        let _ = writeln!(f, "{body}");
    }
}

fn append_startup_tail(dir: &std::path::Path, body: &mut String) {
    let Ok(text) = std::fs::read_to_string(dir.join("startup.log")) else {
        return;
    };
    let lines: Vec<&str> = text.lines().collect();
    let start = lines.len().saturating_sub(40);
    if start < lines.len() {
        body.push_str("--- previous startup.log tail ---\n");
        for line in &lines[start..] {
            body.push_str(line);
            body.push('\n');
        }
    }
}

fn running_marker_path(dir: &std::path::Path) -> std::path::PathBuf {
    dir.join(RUNNING_MARKER_FILE)
}

fn write_running_marker(dir: &std::path::Path) {
    let started = std::time::SystemTime::now();
    let unix = started
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0);
    let content = format!(
        "pid={}\nstarted_unix={unix}\nstarted_utc={}\n",
        std::process::id(),
        utc_timestamp(started)
    );
    let _ = std::fs::write(running_marker_path(dir), content);
}

fn marker_is_current_process(dir: &std::path::Path) -> bool {
    let pid_line = format!("pid={}", std::process::id());
    std::fs::read_to_string(running_marker_path(dir))
        .map(|s| s.lines().any(|l| l.trim() == pid_line))
        .unwrap_or(false)
}

fn check_previous_session(dir: &std::path::Path) {
    let Ok(prev) = std::fs::read_to_string(running_marker_path(dir)) else {
        return;
    };
    let mut body = String::from(
        "reason: previous session ended without a normal window close\n--- previous session ---\n",
    );
    body.push_str(prev.trim_end());
    body.push('\n');
    append_startup_tail(dir, &mut body);
    crash_record(dir, "ABNORMAL EXIT", &body);
}

/// Starts session tracking and installs a panic hook that appends to `<app_data_dir>/crash.log`.
pub fn install_crash_logging() {
    let dir = app_data_dir();
    check_previous_session(&dir);
    write_running_marker(&dir);
    let previous_hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info
            .payload()
            .downcast_ref::<&str>()
            .map(|s| (*s).to_string())
            .or_else(|| info.payload().downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "non-string panic payload".to_string());
        let location = info
            .location()
            .map(|l| format!("{}:{}:{}", l.file(), l.line(), l.column()))
            .unwrap_or_else(|| "unknown".to_string());
        let thread = std::thread::current();
        let body = format!(
            "pid={}\nthread={:?} ({})\nlocation={location}\nmessage={payload}\nbacktrace:\n{}",
            std::process::id(),
            thread.id(),
            thread.name().unwrap_or("<unnamed>"),
            std::backtrace::Backtrace::force_capture()
        );
        crash_record(&app_data_dir(), "PANIC", &body);
        previous_hook(info);
    }));
}

/// Removes the running marker after a normal window close.
pub fn mark_clean_exit() {
    mark_clean_exit_in(&app_data_dir());
}

fn mark_clean_exit_in(dir: &std::path::Path) {
    if marker_is_current_process(dir) {
        let _ = std::fs::remove_file(running_marker_path(dir));
    }
}

/// Records a fatal startup/event-loop error that never reached a normal close.
pub fn record_abnormal_exit(reason: &str) {
    let dir = app_data_dir();
    crash_record(
        &dir,
        "ABNORMAL EXIT",
        &format!("reason: {reason}\npid={}\n", std::process::id()),
    );
    if marker_is_current_process(&dir) {
        let _ = std::fs::remove_file(running_marker_path(&dir));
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

#[cfg(target_os = "windows")]
fn set_window_class_bg(hwnd: isize, dark: bool) {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn SetClassLongPtrW(hwnd: *mut c_void, index: i32, new_value: isize) -> isize;
        fn CreateSolidBrush(color: u32) -> *mut c_void;
    }
    const GCL_HBRBACKGROUND: i32 = -10;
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

/// Height of the custom top title bar in points (shared with `app.rs`).
pub const TITLEBAR_HEIGHT: f32 = 46.0;

#[cfg(target_os = "macos")]
pub fn extract_macos_ns_view(cc: &eframe::CreationContext<'_>) -> Option<usize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = cc.window_handle() {
        if let RawWindowHandle::AppKit(appkit) = handle.as_raw() {
            return Some(appkit.ns_view.as_ptr() as usize);
        }
    }
    None
}

#[cfg(target_os = "macos")]
pub fn position_macos_traffic_lights(ns_view_ptr: usize, titlebar_h: f32) {
    use objc2_app_kit::{NSView, NSWindowButton};
    use objc2_foundation::{NSPoint, NSRect, NSSize};

    if ns_view_ptr == 0 {
        return;
    }

    unsafe {
        let view = &*(ns_view_ptr as *const NSView);
        let Some(window) = view.window() else {
            return;
        };
        if window.styleMask().contains(objc2_app_kit::NSWindowStyleMask::FullScreen) {
            return;
        }
        let Some(close_btn) = window.standardWindowButton(NSWindowButton::CloseButton) else {
            return;
        };
        let Some(mini_btn) = window.standardWindowButton(NSWindowButton::MiniaturizeButton) else {
            return;
        };
        let Some(zoom_btn) = window.standardWindowButton(NSWindowButton::ZoomButton) else {
            return;
        };

        let Some(titlebar_view) = close_btn.superview() else {
            return;
        };
        let Some(container_view) = titlebar_view.superview() else {
            return;
        };
        let Some(root_view) = container_view.superview() else {
            return;
        };

        let target_h = titlebar_h as f64;
        let root_frame = root_view.frame();
        let mut container_frame = container_view.frame();
        let desired_container_y = if root_view.isFlipped() {
            0.0
        } else {
            (root_frame.size.height - target_h).max(0.0)
        };

        if (container_frame.size.height - target_h).abs() > 0.5
            || (container_frame.origin.y - desired_container_y).abs() > 0.5
        {
            container_frame.size.height = target_h;
            container_frame.origin.y = desired_container_y;
            container_view.setFrame(container_frame);
        }

        let mut tb_frame = titlebar_view.frame();
        if (tb_frame.size.height - target_h).abs() > 0.5 || tb_frame.origin.y.abs() > 0.5 {
            tb_frame.origin.y = 0.0;
            tb_frame.size.height = target_h;
            titlebar_view.setFrame(tb_frame);
        }

        let close_frame = close_btn.frame();
        let mini_frame = mini_btn.frame();
        let zoom_frame = zoom_btn.frame();
        let btn_h = close_frame.size.height;

        let margin = ((target_h - btn_h) / 2.0).max(0.0);
        let target_y = if titlebar_view.isFlipped() {
            margin
        } else {
            ((target_h - btn_h) / 2.0).max(0.0)
        };

        let raw_step = mini_frame.origin.x - close_frame.origin.x;
        let step = if raw_step > 1.0 && raw_step < 40.0 {
            raw_step
        } else {
            20.0
        };

        let targets = [
            (&close_btn, close_frame, margin),
            (&mini_btn, mini_frame, margin + step),
            (&zoom_btn, zoom_frame, margin + step * 2.0),
        ];

        for (btn, cur, tx) in targets {
            if (cur.origin.x - tx).abs() > 0.5 || (cur.origin.y - target_y).abs() > 0.5 {
                btn.setFrame(NSRect::new(
                    NSPoint::new(tx, target_y),
                    NSSize::new(cur.size.width, cur.size.height),
                ));
            }
        }
    }
}

#[cfg(not(target_os = "macos"))]
pub fn position_macos_traffic_lights(_ns_view_ptr: usize, _titlebar_h: f32) {}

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

fn create_app(cc: &eframe::CreationContext<'_>) -> Result<Box<dyn eframe::App>, Box<dyn std::error::Error + Send + Sync>> {
    slog("run_native callback entered (window created)");
    let hwnd = extract_win32_hwnd(cc);
    #[cfg(target_os = "macos")]
    let macos_ns_view = extract_macos_ns_view(cc);
    #[cfg(not(target_os = "macos"))]
    let macos_ns_view: Option<usize> = None;
    let cfg = config::AppConfig::load();
    if let Some(h) = hwnd {
        set_windows_window_border(h, cfg.dark_mode);
        set_window_class_bg(h, cfg.dark_mode);
    }
    if let Some(v) = macos_ns_view {
        position_macos_traffic_lights(v, TITLEBAR_HEIGHT);
    }
    load_app_fonts(&cc.egui_ctx);
    let app = MusicPlayerApp::new(cc, hwnd, macos_ns_view);
    slog("app constructed");
    Ok(Box::new(app))
}

/// Desktop entry point (Windows, macOS, Linux).
pub fn run_desktop() -> eframe::Result<()> {
    migrate_legacy_data();
    PROC_START.set(Instant::now()).ok();
    install_crash_logging();
    cloud::cleanup_temp_cache();
    if let Some(d) = loader_elapsed() {
        slog(&format!("main entry (process creation -> main: {d:?})"));
    } else {
        slog("main entry");
    }
    let mut viewport = egui::ViewportBuilder::default()
        .with_title("Rust Music")
        .with_inner_size([1240.0, 780.0])
        // Allow resizing down to mobile widths so users can switch between
        // desktop, tablet, and mobile layouts dynamically.
        .with_min_inner_size([360.0, 560.0]);
    #[cfg(target_os = "macos")]
    {
        viewport = viewport
            .with_fullsize_content_view(true)
            .with_titlebar_shown(false)
            .with_title_shown(false);
    }
    #[cfg(not(target_os = "macos"))]
    {
        viewport = viewport.with_decorations(false);
    }
    if let Some(icon) = load_window_icon() {
        viewport = viewport.with_icon(icon);
    }
    slog("viewport ready");
    let options = eframe::NativeOptions {
        viewport,
        // Windows sleep/display-off and GPU driver resets can invalidate the wgpu device;
        // the OpenGL backend recovers without terminating the process.
        renderer: eframe::Renderer::Glow,
        ..Default::default()
    };

    let result = eframe::run_native("Rust Music", options, Box::new(create_app));
    match &result {
        Ok(()) => mark_clean_exit(),
        Err(e) => record_abnormal_exit(&format!("eframe::run_native failed: {e}")),
    }
    result
}

/// Android entry point invoked by `GameActivity` (`librustmusic.so`).
#[cfg(target_os = "android")]
#[no_mangle]
pub fn android_main(app: winit::platform::android::activity::AndroidApp) {
    use winit::platform::android::EventLoopBuilderExtAndroid;

    android_logger::init_once(
        android_logger::Config::default().with_max_level(log::LevelFilter::Info),
    );
    platform::set_android_dirs(app.internal_data_path(), app.external_data_path());
    PROC_START.set(Instant::now()).ok();
    cloud::cleanup_temp_cache();
    slog("android_main entry");

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Glow,
        event_loop_builder: Some(Box::new(move |builder| {
            builder.with_android_app(app);
        })),
        ..Default::default()
    };

    if let Err(e) = eframe::run_native("Rust Music", options, Box::new(create_app)) {
        log::error!("eframe::run_native failed on Android: {e}");
    }
}

/// iOS C-FFI entry point invoked from the Xcode host `main.m`.
#[cfg(target_os = "ios")]
#[no_mangle]
pub extern "C" fn rustmusic_ios_main() {
    PROC_START.set(Instant::now()).ok();
    cloud::cleanup_temp_cache();
    slog("rustmusic_ios_main entry");

    let options = eframe::NativeOptions {
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };

    if let Err(e) = eframe::run_native("Rust Music", options, Box::new(create_app)) {
        eprintln!("eframe::run_native failed on iOS: {e}");
    }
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

    #[test]
    fn abnormal_exit_is_logged_and_clean_exit_clears_marker() {
        let dir = std::env::temp_dir().join(format!("rustmusic_crash_test_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("startup.log"), "old line 1\nold line 2\n").unwrap();
        std::fs::write(
            running_marker_path(&dir),
            "pid=424242\nstarted_unix=1798303408\nstarted_utc=2026-12-27 01:43:28 UTC\n",
        )
        .unwrap();

        check_previous_session(&dir);

        let log = std::fs::read_to_string(dir.join(CRASH_LOG_FILE)).unwrap();
        assert!(log.contains("ABNORMAL EXIT"));
        assert!(log.contains("pid=424242"));
        assert!(log.contains("old line 2"));

        write_running_marker(&dir);
        mark_clean_exit_in(&dir);
        assert!(!running_marker_path(&dir).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn utc_timestamp_formats_epoch() {
        let epoch = std::time::UNIX_EPOCH;
        assert_eq!(utc_timestamp(epoch), "1970-01-01 00:00:00 UTC");
        assert_eq!(
            utc_timestamp(epoch + std::time::Duration::from_secs(1_798_303_408)),
            "2026-12-26 16:43:28 UTC"
        );
    }
}
