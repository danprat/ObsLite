//! Webcam capture through GStreamer's AVFoundation source on macOS.

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;
use gstreamer_video::prelude::*;

use crate::camera::{CameraDevice, CameraFrame, CameraShared};
use crate::i18n::tr;

pub const OPENING_ASKS_USER: bool = false;

pub fn list_devices() -> Vec<CameraDevice> {
    if gst::init().is_err() || gst::ElementFactory::find("avfvideosrc").is_none() {
        return Vec::new();
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Video/Source"), None);
    monitor.set_show_all_devices(true);
    if monitor.start().is_err() {
        return vec![CameraDevice { id: String::new(), name: tr!("Cámara", "Camera").to_owned() }];
    }
    let devices = monitor.devices();
    monitor.stop();
    if devices.is_empty() {
        vec![CameraDevice { id: String::new(), name: tr!("Cámara predeterminada", "Default Camera").to_owned() }]
    } else {
        devices
            .into_iter()
            .map(|device| {
                let id = device
                    .properties()
                    .and_then(|properties| properties.get::<String>("device.uid").ok())
                    .unwrap_or_default();
                CameraDevice { id, name: device.display_name().to_string() }
            })
            .collect()
    }
}

pub fn capture(device: &str, shared: &CameraShared, repaint: Option<&eframe::egui::Context>) -> Result<(), String> {
    gst::init().map_err(|e| e.to_string())?;
    let pipeline = gst::parse::launch("avfvideosrc name=src ! videoconvert ! video/x-raw,format=BGRA ! appsink name=sink max-buffers=1 drop=true sync=false")
        .map_err(|e| e.to_string())?
        .downcast::<gst::Pipeline>()
        .map_err(|_| "not a pipeline".to_owned())?;
    if let Some(src) = pipeline.by_name("src")
        && !device.is_empty()
        && src.find_property("device-uid").is_some()
    {
        src.set_property("device-uid", device);
    }
    shared.set_opened();
    let sink = pipeline.by_name("sink").and_then(|element| element.downcast::<gst_app::AppSink>().ok()).ok_or("no sink")?;
    super::encoder::play(&pipeline)?;
    let bus = pipeline.bus().ok_or("no bus")?;
    let mut result = Ok(());
    while !shared.stopped() {
        if let Some(message) = bus.pop_filtered(&[gst::MessageType::Error, gst::MessageType::Eos]) {
            if let gst::MessageView::Error(error) = message.view() {
                result = Err(error.error().to_string());
            }
            break;
        }
        let Some(sample) = sink.try_pull_sample(gst::ClockTime::from_mseconds(100)) else { continue };
        if let Some(frame) = to_frame(&sample) {
            shared.deliver(frame, repaint);
        }
    }
    let _ = pipeline.set_state(gst::State::Null);
    result
}

fn to_frame(sample: &gst::Sample) -> Option<CameraFrame> {
    let info = gst_video::VideoInfo::from_caps(sample.caps()?).ok()?;
    let frame = gst_video::VideoFrameRef::from_buffer_ref_readable(sample.buffer()?, &info).ok()?;
    let (width, height) = (info.width(), info.height());
    let stride = frame.plane_stride()[0] as usize;
    let data = frame.plane_data(0).ok()?;
    let row = width as usize * 4;
    if stride < row || data.len() < stride * (height as usize).saturating_sub(1) + row {
        return None;
    }
    let bgra = data.chunks(stride).take(height as usize).flat_map(|line| &line[..row]).copied().collect();
    Some(CameraFrame { width, height, bgra })
}
