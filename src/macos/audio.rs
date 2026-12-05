//! Audio capture through GStreamer's CoreAudio source on macOS.
//!
//! CoreAudio exposes microphones through `osxaudiosrc`. Desktop and per-application audio need a
//! virtual loopback device or ScreenCaptureKit's audio stream, so those channels are reported as
//! unavailable instead of silently recording the microphone twice.

use std::error::Error;

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;

use crate::audio::{CHANNELS, Device, InputKind, InputShared, SAMPLE_RATE};

pub fn list_devices(kind: InputKind) -> Vec<Device> {
    if !matches!(kind, InputKind::Microphone) || gst::init().is_err() {
        return Vec::new();
    }
    let monitor = gst::DeviceMonitor::new();
    monitor.add_filter(Some("Audio/Source"), None);
    monitor.set_show_all_devices(true);
    if monitor.start().is_err() {
        return Vec::new();
    }
    let devices = monitor.devices();
    monitor.stop();
    devices
        .into_iter()
        .map(|device| {
            let id = device
                .properties()
                .and_then(|properties| properties.get::<String>("device.uid").ok())
                .or_else(|| device.properties().and_then(|properties| properties.get::<String>("device").ok()))
                .unwrap_or_default();
            Device { id, name: device.display_name().to_string() }
        })
        .collect()
}

pub fn capture(kind: InputKind, device_id: Option<&str>, shared: &InputShared) -> Result<(), Box<dyn Error>> {
    gst::init()?;
    if !matches!(kind, InputKind::Microphone) {
        return Err(super::not_yet().into());
    }
    let pipeline = gst::parse::launch(&format!(
        "osxaudiosrc name=src ! audioconvert ! audioresample ! audio/x-raw,format=F32LE,layout=interleaved,rate={SAMPLE_RATE},channels={CHANNELS} ! appsink name=sink sync=false"
    ))?
    .downcast::<gst::Pipeline>()
    .map_err(|_| "not a pipeline")?;
    if let Some(id) = device_id.filter(|id| !id.is_empty())
        && let Some(src) = pipeline.by_name("src")
        && src.find_property("device").is_some()
    {
        src.set_property("device", id);
    }
    let sink = pipeline.by_name("sink").and_then(|element| element.downcast::<gst_app::AppSink>().ok()).ok_or("no sink")?;
    super::encoder::play(&pipeline)?;
    let bus = pipeline.bus().ok_or("no bus")?;
    let mut result: Result<(), Box<dyn Error>> = Ok(());
    while !shared.stopped() {
        if let Some(message) = bus.pop_filtered(&[gst::MessageType::Error]) {
            if let gst::MessageView::Error(error) = message.view() {
                result = Err(error.error().to_string().into());
            }
            break;
        }
        match sink.try_pull_sample(gst::ClockTime::from_mseconds(50)) {
            Some(sample) => {
                let Some(map) = sample.buffer().and_then(|buffer| buffer.map_readable().ok()) else { continue };
                shared.deliver(map.as_slice().as_chunks::<4>().0.iter().map(|bytes| f32::from_le_bytes(*bytes)).collect());
            }
            None if sink.is_eos() => break,
            None => shared.silent(),
        }
    }
    let _ = pipeline.set_state(gst::State::Null);
    result
}
