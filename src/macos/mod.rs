//! macOS implementation using AVFoundation/CoreAudio through GStreamer and VideoToolbox.

pub mod audio;
pub mod camera;
pub mod capture;
pub mod encoder;
pub mod gpu;
pub mod hotkeys;
pub mod sys;

fn not_yet() -> String {
    crate::i18n::tr!("todavía no disponible en macOS", "not available on macOS yet").to_owned()
}
