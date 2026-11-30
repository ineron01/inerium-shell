use crate::scrcpy::preview_shm_socket;
use gdk4::prelude::*;
use gstreamer as gst;
use gstreamer::prelude::*;
use gstreamer_app as gst_app;
use gtk4::Picture;
use inerium_i18n::tr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

pub struct LivePreviewPipeline {
    pipeline: Option<gst::Pipeline>,
    bus_watch: Option<gst::bus::BusWatchGuard>,
    has_error: Arc<AtomicBool>,
}

impl LivePreviewPipeline {
    pub fn new() -> Self {
        let _ = gst::init();
        Self {
            pipeline: None,
            bus_watch: None,
            has_error: Arc::new(AtomicBool::new(false)),
        }
    }

    /// Check whether preview pipeline is already attached to SHM socket and playing
    pub fn is_running(&self) -> bool {
        if self.has_error.load(Ordering::Acquire) {
            return false;
        }
        let Some(ref pipe) = self.pipeline else {
            return false;
        };
        let (_, state, pending) = pipe.state(gst::ClockTime::ZERO);
        matches!(state, gst::State::Playing | gst::State::Paused)
            || matches!(pending, gst::State::Playing | gst::State::Paused)
    }

    /// Stop any running preview pipeline
    pub fn stop(&mut self) {
        self.bus_watch = None;
        if let Some(pipe) = self.pipeline.take() {
            let _ = pipe.set_state(gst::State::Null);
        }
        self.has_error.store(false, Ordering::Release);
    }

    /// Start preview pipeline reading unified 1920x1080 SHM stream (zero conflict with /dev/video0 readers)
    pub fn start(&mut self, picture: Picture) -> Result<(), String> {
        self.stop();

        let sock = preview_shm_socket();
        if !sock.exists() {
            return Err(tr("Preview video stream is not initialized yet", "Видеопоток превью еще не инициализирован").to_string());
        }

        let pipe_str = format!(
            "shmsrc socket-path=\"{}\" is-live=true do-timestamp=true ! \
             video/x-raw,format=I420,width=1920,height=1080,framerate=30/1 ! \
             videoscale ! video/x-raw,width=480,height=270 ! \
             videoconvert ! video/x-raw,format=RGBA ! \
             appsink name=preview_sink drop=true max-buffers=1 sync=false",
            sock.display()
        );

        let element = gst::parse::launch(&pipe_str)
            .map_err(|e| format!("{}: {}", tr("Failed to create GStreamer preview pipeline", "Ошибка создания GStreamer превью"), e))?;

        let pipeline = element
            .dynamic_cast::<gst::Pipeline>()
            .map_err(|_| tr("Failed to cast element to Pipeline", "Не удалось привести элемент к Pipeline").to_string())?;

        let sink = pipeline
            .by_name("preview_sink")
            .ok_or_else(|| tr("Element preview_sink not found", "Элемент preview_sink не найден").to_string())?
            .dynamic_cast::<gst_app::AppSink>()
            .map_err(|_| tr("Failed to cast preview_sink to AppSink", "Не удалось привести preview_sink к AppSink").to_string())?;

        // Bounded channel drops stale frames; task terminates automatically when pipeline drops
        let (tx, mut rx) = tokio::sync::mpsc::channel::<(i32, i32, Vec<u8>)>(1);

        let pic_clone = picture.clone();
        glib::spawn_future_local(async move {
            while let Some((w, h, data)) = rx.recv().await {
                if w <= 0 || h <= 0 {
                    continue;
                }
                let expected = (w as usize).saturating_mul(h as usize).saturating_mul(4);
                if data.len() != expected {
                    continue;
                }
                let bytes = glib::Bytes::from_owned(data);
                let texture = gdk4::MemoryTexture::new(
                    w,
                    h,
                    gdk4::MemoryFormat::R8g8b8a8,
                    &bytes,
                    (w * 4) as usize,
                );
                pic_clone.set_paintable(Some(&texture));
            }
        });

        sink.set_callbacks(
            gst_app::AppSinkCallbacks::builder()
                .new_sample(move |appsink| {
                    let sample = appsink.pull_sample().map_err(|_| gst::FlowError::Error)?;
                    if tx.capacity() == 0 {
                        return Ok(gst::FlowSuccess::Ok);
                    }
                    let buffer = sample.buffer().ok_or(gst::FlowError::Error)?;
                    let map = buffer.map_readable().map_err(|_| gst::FlowError::Error)?;

                    let (w, h) = sample
                        .caps()
                        .and_then(|caps| caps.structure(0))
                        .map(|s| {
                            (
                                s.get::<i32>("width").unwrap_or(480),
                                s.get::<i32>("height").unwrap_or(270),
                            )
                        })
                        .unwrap_or((480, 270));

                    let data = map.as_slice().to_vec();
                    let _ = tx.try_send((w, h, data));

                    Ok(gst::FlowSuccess::Ok)
                })
                .build(),
        );

        self.has_error.store(false, Ordering::Release);
        self.bus_watch = pipeline.bus().and_then(|bus| {
            let err_flag = self.has_error.clone();
            bus.add_watch_local(move |_, msg| match msg.view() {
                gst::MessageView::Error(_) | gst::MessageView::Eos(_) => {
                    err_flag.store(true, Ordering::Release);
                    glib::ControlFlow::Break
                }
                _ => glib::ControlFlow::Continue,
            })
            .ok()
        });

        pipeline
            .set_state(gst::State::Playing)
            .map_err(|e| format!("{}: {:?}", tr("Failed to start preview playback", "Ошибка запуска воспроизведения превью"), e))?;

        self.pipeline = Some(pipeline);
        Ok(())
    }
}

impl Default for LivePreviewPipeline {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for LivePreviewPipeline {
    fn drop(&mut self) {
        self.stop();
    }
}
