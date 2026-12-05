//! Small system calls needed by the macOS build.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::i18n::Language;

pub fn window_handle(_cc: &eframe::CreationContext<'_>) -> Option<isize> {
    None
}

pub fn set_taskbar_button(_window: isize, _visible: bool) {}

pub fn exclude_from_capture(_window: isize, _exclude: bool) {}

pub fn process_cpu_time() -> Option<u64> {
    let mut usage = std::mem::MaybeUninit::<libc::rusage>::zeroed();
    if unsafe { libc::getrusage(libc::RUSAGE_SELF, usage.as_mut_ptr()) } != 0 {
        return None;
    }
    let usage = unsafe { usage.assume_init() };
    let micros = |time: libc::timeval| time.tv_sec as u64 * 1_000_000 + time.tv_usec as u64;
    Some((micros(usage.ru_utime) + micros(usage.ru_stime)) * 10)
}

pub fn local_time() -> [u32; 6] {
    use gstreamer::glib::DateTime;
    let Ok(time) = DateTime::now_local().or_else(|_| DateTime::now_utc()) else { return [1970, 1, 1, 0, 0, 0] };
    [time.year(), time.month(), time.day_of_month(), time.hour(), time.minute(), time.second()].map(|value| value as u32)
}

pub fn system_language() -> Language {
    let locale = std::env::var("LANG").unwrap_or_else(|_| {
        Command::new("defaults")
            .args(["read", "-g", "AppleLocale"])
            .output()
            .ok()
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .unwrap_or_default()
    });
    Language::from_locale(&locale)
}

pub fn cjk_font(_language: Language) -> Option<(Vec<u8>, u32)> {
    None
}

pub fn open_folder(dir: &Path) {
    let _ = Command::new("open").arg(dir).spawn();
}

pub fn show_in_folder(file: &Path) {
    let _ = Command::new("open").arg("-R").arg(file).spawn();
}

pub fn open_url(url: &str) {
    let _ = Command::new("open").arg(url).spawn();
}

pub fn display_path(path: &Path) -> PathBuf {
    path.to_owned()
}

pub fn volatile(_path: &Path) -> bool {
    false
}

pub fn attach_console() {}

pub fn notify(text: &str) {
    if cfg!(test) {
        return;
    }
    let _ = Command::new("osascript")
        .arg("-e")
        .arg(format!("display notification {:?} with title \"Obs Lite\"", text))
        .spawn();
}

pub fn http_get(url: &str) -> Result<String, String> {
    let output = Command::new("curl")
        .args(["--fail", "--silent", "--show-error", "--location", "--max-time", "10", "--user-agent", "obs-lite"])
        .arg(url)
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    String::from_utf8(output.stdout).map_err(|error| error.to_string())
}

pub fn not_yet() -> String {
    crate::i18n::tr!("todavía no disponible en macOS", "not available on macOS yet").to_owned()
}
