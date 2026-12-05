//! macOS currently hands screen frames to the CPU through GStreamer's AVFoundation source.
//!
//! The encoder is shared with the Linux GStreamer implementation, whose GPU path uses
//! VA-API-specific memory. These small stubs keep that implementation reusable while macOS uses
//! its memory path and VideoToolbox encoder.

use gstreamer as gst;

pub fn formats() -> Option<String> {
    None
}

pub fn on_gpu(_sample: &gst::Sample) -> bool {
    false
}

pub fn share_display(_pipeline: &gst::Pipeline) {}

pub struct Scaler;

impl Scaler {
    pub fn new(_on_picture: impl Fn((u32, u32), Vec<u8>) + Send + Sync + 'static) -> Result<Self, String> {
        Err("GPU preview scaling is not used on macOS".to_owned())
    }

    pub fn push(&mut self, _picture: &gst::Sample, _to: (u32, u32)) {}
}

pub fn download(_picture: &gst::Sample) -> Result<(u32, u32, Vec<u8>), String> {
    Err("GPU frames are not used on macOS".to_owned())
}

pub fn rgba(_sample: &gst::Sample) -> Option<(u32, u32, Vec<u8>)> {
    None
}
