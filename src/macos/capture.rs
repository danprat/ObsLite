//! Screen capture through GStreamer's AVFoundation source on macOS.
//!
//! macOS asks for Screen Recording permission the first time the AVFoundation source starts. The
//! source delivers BGRA frames in memory, which are shared with the preview and the GStreamer
//! encoder. Window capture and application-audio capture are intentionally left out because the
//! AVFoundation source does not expose those streams through this backend.

use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gstreamer_video as gst_video;

use super::encoder::{Encoder, EncoderSettings, FrameRef, Outputs};
use crate::capture::{
    AudioApp, PREVIEW_DEFAULT_WIDTH, PreviewFrame, RecordConfig, SessionOptions, Source, SourceId, bgra_to_rgba, downscale,
};
use crate::i18n::tr;
use crate::media::Clock;

type Size = (u32, u32);

/// macOS exposes the main display through AVFoundation's screen source. Additional monitors are
/// intentionally represented by the same source until a ScreenCaptureKit backend is added.
pub fn list_sources() -> Vec<Source> {
    vec![Source { id: SourceId::Monitor(0), label: tr!("Captura de pantalla", "Display Capture").to_owned() }]
}

pub fn list_audio_apps() -> Vec<AudioApp> {
    Vec::new()
}

pub struct Shared {
    pub preview: Mutex<Option<PreviewFrame>>,
    pub preview_width: AtomicUsize,
    pub preview_hidden: AtomicBool,
    pub frames: AtomicU64,
    pub clock: Arc<Clock>,
    pub encoder_ready: Arc<AtomicBool>,
    pub encoder: Mutex<Option<Encoder>>,
    pub outputs: Arc<Mutex<Outputs>>,
    pub sizes: Mutex<Option<(Size, Size)>>,
    last_frame: Mutex<Option<gst::Sample>>,
    finished: AtomicBool,
    error: Mutex<Option<String>>,
    repaint: Option<eframe::egui::Context>,
}

impl Shared {
    fn new(repaint: Option<eframe::egui::Context>) -> Self {
        Self {
            preview: Mutex::new(None),
            preview_width: AtomicUsize::new(PREVIEW_DEFAULT_WIDTH),
            preview_hidden: AtomicBool::new(false),
            frames: AtomicU64::new(0),
            clock: Arc::new(Clock::new()),
            encoder_ready: Arc::new(AtomicBool::new(false)),
            encoder: Mutex::new(None),
            outputs: Arc::default(),
            sizes: Mutex::new(None),
            last_frame: Mutex::new(None),
            finished: AtomicBool::new(false),
            error: Mutex::new(None),
            repaint,
        }
    }
}

struct Handler {
    shared: Arc<Shared>,
    record: Option<RecordConfig>,
    fps: u32,
    preview_interval: Option<Duration>,
    last_preview: Option<Instant>,
}

impl Handler {
    fn new(shared: Arc<Shared>, record: Option<RecordConfig>, fps: u32, preview_fps: u32) -> Self {
        Self {
            shared,
            record,
            fps,
            preview_interval: (preview_fps > 0).then(|| Duration::from_secs_f64(1.0 / preview_fps as f64)),
            last_preview: None,
        }
    }

    fn on_frame(&mut self, sample: &gst::Sample) -> Result<(), String> {
        let Some(buffer) = sample.buffer() else { return Ok(()) };
        let Some(size) = frame_size(sample) else { return Ok(()) };
        if buffer.flags().contains(gst::BufferFlags::CORRUPTED) {
            return Ok(());
        }
        let Some((offset, stride)) = rows(buffer, size) else { return Ok(()) };
        self.shared.frames.fetch_add(1, Ordering::Relaxed);
        *self.shared.last_frame.lock().unwrap() = Some(sample.clone());

        let map = buffer.map_readable().map_err(|e| e.to_string())?;
        let frame = FrameRef { data: &map.as_slice()[offset..], size, stride };
        if self.record.is_some() {
            self.ensure_encoder(size)?;
            if let Some(encoder) = self.shared.encoder.lock().unwrap().as_ref() {
                encoder.push_frame(&frame);
            }
        }
        if let Some((pw, ph)) = self.preview_due(size) {
            show_preview(&self.shared, (pw, ph), downscale(frame.data, (size.0 as usize, size.1 as usize), frame.stride, (pw as usize, ph as usize)));
        }
        Ok(())
    }

    fn ensure_encoder(&mut self, size: Size) -> Result<(), String> {
        if self.shared.encoder.lock().unwrap().is_some() {
            return Ok(());
        }
        let rec = self.record.as_ref().ok_or("not recording")?;
        let (origin, input) = match crate::capture::recorded_area(rec.region, size)? {
            Some(region) => ((region.x, region.y), (region.width, region.height)),
            None => ((0, 0), (size.0 & !1, size.1 & !1)),
        };
        let output = rec.resolution.apply(input);
        let settings = EncoderSettings {
            origin,
            input,
            output,
            fps: self.fps,
            bitrate: rec.quality.bitrate(output.0, output.1, self.fps),
            audio: rec.audio,
            overlay: rec.overlay,
            red_first: false,
            gpu: None,
        };
        let encoder = Encoder::new(settings, self.shared.clock.clone(), self.shared.encoder_ready.clone(), self.shared.outputs.clone())?;
        *self.shared.sizes.lock().unwrap() = Some((input, output));
        *self.shared.encoder.lock().unwrap() = Some(encoder);
        Ok(())
    }

    fn preview_due(&mut self, size: Size) -> Option<Size> {
        let interval = self.preview_interval?;
        if self.shared.preview_hidden.load(Ordering::Relaxed) || self.last_preview.is_some_and(|last| last.elapsed() < interval) {
            return None;
        }
        self.last_preview = Some(Instant::now());
        let width = size.0 as usize;
        let height = size.1 as usize;
        let preview_width = self.shared.preview_width.load(Ordering::Relaxed).clamp(64.min(width), width);
        Some((preview_width as u32, (height * preview_width / width).max(1) as u32))
    }
}

fn show_preview(shared: &Shared, (width, height): Size, rgba: Vec<u8>) {
    let mut preview = shared.preview.lock().unwrap();
    let seq = preview.as_ref().map_or(0, |picture| picture.seq + 1);
    *preview = Some(PreviewFrame { size: [width as usize, height as usize], rgba, seq });
    drop(preview);
    if let Some(ctx) = &shared.repaint {
        crate::capture::repaint_for_picture(ctx);
    }
}

fn frame_size(sample: &gst::Sample) -> Option<Size> {
    let structure = sample.caps()?.structure(0)?;
    Some((structure.get::<i32>("width").ok()? as u32, structure.get::<i32>("height").ok()? as u32))
}

fn rows(buffer: &gst::BufferRef, (width, height): Size) -> Option<(usize, usize)> {
    let (offset, stride) = match buffer.meta::<gst_video::VideoMeta>() {
        Some(meta) => (*meta.offset().first()?, usize::try_from(*meta.stride().first()?).ok()?),
        None => (0, buffer.size() / height.max(1) as usize),
    };
    let row = width as usize * 4;
    let end = offset.checked_add(stride.checked_mul((height as usize).checked_sub(1)?)?)?.checked_add(row)?;
    (stride >= row && end <= buffer.size()).then_some((offset, stride))
}

pub struct Session {
    pub shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
    stop: Arc<AtomicBool>,
}

impl Session {
    pub fn start(opts: SessionOptions, repaint: Option<eframe::egui::Context>) -> Result<Self, String> {
        if !matches!(opts.source, SourceId::Monitor(_)) {
            return Err(tr!("esta fuente no está disponible en macOS", "this source is not available on macOS").to_owned());
        }
        gst::init().map_err(|e| e.to_string())?;
        let shared = Arc::new(Shared::new(repaint));
        let stop = Arc::new(AtomicBool::new(false));
        let thread = thread::Builder::new()
            .name("capture".into())
            .spawn({
                let (shared, stop) = (shared.clone(), stop.clone());
                move || {
                    if let Err(error) = run(opts, &shared, &stop) {
                        *shared.error.lock().unwrap() = Some(error);
                    }
                    shared.finished.store(true, Ordering::Release);
                    if let Some(ctx) = &shared.repaint {
                        ctx.request_repaint();
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        Ok(Self { shared, thread: Some(thread), stop })
    }

    pub fn is_finished(&self) -> bool {
        self.shared.finished.load(Ordering::Acquire)
    }

    pub fn source_size(&self) -> Option<Size> {
        self.shared.last_frame.lock().unwrap().as_ref().and_then(frame_size)
    }

    pub fn snapshot(&self) -> Result<(u32, u32, Vec<u8>), String> {
        let sample = self.shared.last_frame.lock().unwrap().clone().ok_or_else(|| tr!("todavía no hay imagen de la fuente", "there is no image from the source yet").to_owned())?;
        let size = frame_size(&sample).ok_or_else(|| tr!("todavía no hay imagen de la fuente", "there is no image from the source yet").to_owned())?;
        let buffer = sample.buffer().ok_or("no frame buffer")?;
        let (offset, stride) = rows(buffer, size).ok_or("invalid frame layout")?;
        let map = buffer.map_readable().map_err(|e| e.to_string())?;
        Ok((size.0, size.1, bgra_to_rgba(&map.as_slice()[offset..], size.0 as usize, size.1 as usize, stride)))
    }

    pub fn stop(mut self) -> (Option<Encoder>, Option<String>) {
        self.halt();
        let error = self.shared.error.lock().unwrap().take();
        (self.shared.encoder.lock().unwrap().take(), error)
    }

    fn halt(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.halt();
    }
}

fn run(opts: SessionOptions, shared: &Arc<Shared>, stop: &AtomicBool) -> Result<(), String> {
    let fps = opts.fps.max(1);
    let pipeline = gst::parse::launch(&format!(
        "avfvideosrc name=src capture-screen=true capture-screen-cursor={} ! videorate max-rate={fps} ! videoconvert ! video/x-raw,format=BGRA ! appsink name=sink max-buffers=2 drop=true sync=false",
        opts.cursor
    ))
    .map_err(|e| e.to_string())?
    .downcast::<gst::Pipeline>()
    .map_err(|_| "not a pipeline".to_owned())?;
    let sink = pipeline.by_name("sink").and_then(|element| element.downcast::<gst_app::AppSink>().ok()).ok_or("no sink")?;
    let handler = Arc::new(Mutex::new(Handler::new(shared.clone(), opts.record, fps, opts.preview_fps)));
    let frames = handler.clone();
    sink.set_callbacks(
        gst_app::AppSinkCallbacks::builder()
            .new_sample(move |sink| {
                let sample = sink.pull_sample().map_err(|_| gst::FlowError::Eos)?;
                frames.lock().unwrap().on_frame(&sample).map_err(|_| gst::FlowError::Error)?;
                Ok(gst::FlowSuccess::Ok)
            })
            .build(),
    );
    super::encoder::play(&pipeline)?;
    let bus = pipeline.bus().ok_or("no bus")?;
    let mut result = Ok(());
    while !stop.load(Ordering::Acquire) {
        let Some(message) = bus.timed_pop_filtered(gst::ClockTime::from_mseconds(100), &[gst::MessageType::Eos, gst::MessageType::Error]) else {
            continue;
        };
        if let gst::MessageView::Error(error) = message.view() {
            result = Err(error.error().to_string());
        }
        break;
    }
    let _ = pipeline.set_state(gst::State::Null);
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_lists_a_single_screen_source() {
        assert_eq!(list_sources().len(), 1);
        assert!(matches!(list_sources()[0].id, SourceId::Monitor(0)));
    }
}
