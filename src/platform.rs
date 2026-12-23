use std::path::{Path, PathBuf};
#[cfg(target_os = "android")]
use std::sync::OnceLock;

#[cfg(target_os = "android")]
static ANDROID_DATA_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(target_os = "android")]
static ANDROID_EXTERNAL_DIR: OnceLock<PathBuf> = OnceLock::new();

#[cfg(target_os = "android")]
pub fn set_android_dirs(internal: Option<PathBuf>, external: Option<PathBuf>) {
    if let Some(p) = internal {
        let _ = ANDROID_DATA_DIR.set(p);
    }
    if let Some(p) = external {
        let _ = ANDROID_EXTERNAL_DIR.set(p);
    }
}

#[cfg(target_os = "android")]
pub fn android_data_dir() -> Option<PathBuf> {
    ANDROID_DATA_DIR.get().cloned()
}

#[cfg(target_os = "android")]
pub fn android_external_dir() -> Option<PathBuf> {
    ANDROID_EXTERNAL_DIR.get().cloned()
}

/// Returns true when compiled for Android or iOS.
pub const fn is_mobile() -> bool {
    cfg!(any(target_os = "android", target_os = "ios"))
}

/// Logical top & bottom safe-area insets (status bar / notch / home indicator).
pub fn safe_area_insets() -> (f32, f32) {
    #[cfg(target_os = "ios")]
    {
        // Standard iPhone status bar / Dynamic Island + home indicator insets.
        (48.0, 24.0)
    }
    #[cfg(target_os = "android")]
    {
        // Standard Android status bar + gesture navigation bar insets.
        (28.0, 16.0)
    }
    #[cfg(not(any(target_os = "ios", target_os = "android")))]
    {
        (0.0, 0.0)
    }
}

/// Opens a native folder picker on desktop; on mobile returns the default
/// user-accessible music directory (Documents on iOS, /storage/emulated/0/Music on Android)
/// so users can add local tracks without a desktop file dialog.
pub fn pick_folder(title: &str) -> Option<PathBuf> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        rfd::FileDialog::new().set_title(title).pick_folder()
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = title;
        crate::user_music_dir()
    }
}

/// Opens a native file picker on desktop; returns `None` on mobile where
/// sandboxed file access goes through the app's Music/Documents directory.
pub fn pick_file(title: &str, filter_name: &str, extensions: &[&str]) -> Option<PathBuf> {
    #[cfg(not(any(target_os = "android", target_os = "ios")))]
    {
        rfd::FileDialog::new()
            .set_title(title)
            .add_filter(filter_name, extensions)
            .pick_file()
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = (title, filter_name, extensions);
        None
    }
}

/// Opens a URL in the system browser where supported.
pub fn open_url(url: &str) {
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(url).spawn();
    }
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("cmd")
            .args(["/C", "start", "", url])
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(url).spawn();
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = url;
    }
}

/// Reveals a file in the OS file manager (desktop only).
pub fn reveal_file_in_os(path: &Path) {
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer")
            .args(["/select,", path.display().to_string().as_str()])
            .spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open")
            .arg("-R")
            .arg(path)
            .spawn();
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
    {
        if let Some(parent) = path.parent() {
            let _ = std::process::Command::new("xdg-open").arg(parent).spawn();
        }
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = path;
    }
}

/// Opens a folder in the OS file manager (desktop only).
pub fn open_folder_in_os(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        let _ = std::process::Command::new("explorer").arg(path).spawn();
    }
    #[cfg(target_os = "macos")]
    {
        let _ = std::process::Command::new("open").arg(path).spawn();
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
    {
        let _ = std::process::Command::new("xdg-open").arg(path).spawn();
    }
    #[cfg(any(target_os = "android", target_os = "ios"))]
    {
        let _ = path;
    }
}
