use crate::i18n::{tr, Lang};
use rodio::{Decoder, OutputStream, OutputStreamHandle, Sink, Source};
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaybackState {
    Stopped,
    Playing,
    Paused,
}

pub struct AudioEngine {
    stream_handle: Option<OutputStreamHandle>,
    sink: Option<Sink>,
    state: PlaybackState,
    lang: Lang,
    volume: f32,
    muted: bool,
    current_path: Option<PathBuf>,
    duration_secs: Option<f64>,
    accumulated_secs: f64,
    playing_since: Option<Instant>,
    init_error: Option<String>,
    init_rx: Option<Receiver<Result<OutputStreamHandle, String>>>,
}

impl AudioEngine {
    pub fn new(initial_volume: f32, lang: Lang) -> Self {
        let (tx, rx) = mpsc::channel();
        let init_lang = lang;
        std::thread::spawn(move || {
            match OutputStream::try_default() {
                Ok((_stream, handle)) => {
                    let _ = tx.send(Ok(handle));
                    // Keep the stream alive on this thread for the app lifetime.
                    std::thread::park();
                }
                Err(e) => {
                    let _ = tx.send(Err(
                        tr(init_lang, "err_audio_init").replace("{msg}", &e.to_string())
                    ));
                }
            }
        });
        Self {
            stream_handle: None,
            sink: None,
            state: PlaybackState::Stopped,
            lang,
            volume: initial_volume.clamp(0.0, 1.0),
            muted: false,
            current_path: None,
            duration_secs: None,
            accumulated_secs: 0.0,
            playing_since: None,
            init_error: None,
            init_rx: Some(rx),
        }
    }

    fn ensure_stream(&mut self) {
        let Some(rx) = &self.init_rx else { return; };
        match rx.try_recv() {
            Ok(Ok(handle)) => {
                self.stream_handle = Some(handle);
                self.init_rx = None;
            }
            Ok(Err(e)) => {
                self.init_error = Some(e);
                self.init_rx = None;
            }
            Err(mpsc::TryRecvError::Empty) => {}
            Err(mpsc::TryRecvError::Disconnected) => {
                self.init_error = Some(tr(self.lang, "err_no_device").to_string());
                self.init_rx = None;
            }
        }
    }

    pub fn set_lang(&mut self, lang: Lang) {
        self.lang = lang;
    }

    pub fn init_error(&self) -> Option<&str> {
        self.init_error.as_deref()
    }

    pub fn poll_init(&mut self) {
        self.ensure_stream();
    }

    pub fn state(&self) -> PlaybackState {
        self.state
    }

    pub fn volume(&self) -> f32 {
        self.volume
    }

    pub fn is_muted(&self) -> bool {
        self.muted
    }

    pub fn duration_secs(&self) -> Option<f64> {
        self.duration_secs
    }

    pub fn play_file(&mut self, path: &Path) -> Result<(), String> {
        self.stop();
        self.ensure_stream();
        if self.stream_handle.is_none() {
            if let Some(rx) = self.init_rx.take() {
                match rx.recv_timeout(Duration::from_secs(2)) {
                    Ok(Ok(handle)) => {
                        self.stream_handle = Some(handle);
                    }
                    Ok(Err(e)) => {
                        self.init_error = Some(e);
                    }
                    Err(_) => {
                        self.init_error = Some(tr(self.lang, "err_no_device").to_string());
                    }
                }
            }
        }

        let Some(ref handle) = self.stream_handle else {
            return Err(self
                .init_error
                .clone()
                .unwrap_or_else(|| tr(self.lang, "err_no_device").to_string()));
        };

        let file = File::open(path)
            .map_err(|e| tr(self.lang, "err_open").replace("{msg}", &e.to_string()))?;
        let reader = BufReader::new(file);
        let source = Decoder::new(reader)
            .map_err(|e| tr(self.lang, "err_decode").replace("{msg}", &e.to_string()))?;
        let decoded_dur = source.total_duration().map(|d| d.as_secs_f64());

        let sink = Sink::try_new(handle)
            .map_err(|e| tr(self.lang, "err_sink").replace("{msg}", &e.to_string()))?;
        sink.set_volume(if self.muted { 0.0 } else { self.volume });
        sink.append(source);
        sink.play();

        self.sink = Some(sink);
        self.state = PlaybackState::Playing;
        self.current_path = Some(path.to_path_buf());
        self.duration_secs = decoded_dur;
        self.accumulated_secs = 0.0;
        self.playing_since = Some(Instant::now());
        Ok(())
    }

    pub fn pause(&mut self) {
        if let Some(ref sink) = self.sink {
            if self.state == PlaybackState::Playing {
                self.accumulated_secs = self.position_secs();
                self.playing_since = None;
                sink.pause();
                self.state = PlaybackState::Paused;
            }
        }
    }

    pub fn resume(&mut self) {
        if let Some(ref sink) = self.sink {
            if self.state == PlaybackState::Paused {
                sink.play();
                self.playing_since = Some(Instant::now());
                self.state = PlaybackState::Playing;
            }
        }
    }

    pub fn toggle_play_pause(&mut self) {
        match self.state {
            PlaybackState::Playing => self.pause(),
            PlaybackState::Paused => self.resume(),
            PlaybackState::Stopped => {}
        }
    }

    pub fn stop(&mut self) {
        if let Some(sink) = self.sink.take() {
            sink.stop();
        }
        self.state = PlaybackState::Stopped;
        self.duration_secs = None;
        self.accumulated_secs = 0.0;
        self.playing_since = None;
    }

    pub fn seek(&mut self, position_secs: f64) -> Result<(), String> {
        let clamped = if let Some(dur) = self.duration_secs {
            position_secs.clamp(0.0, dur.max(0.0))
        } else {
            position_secs.max(0.0)
        };
        if let Some(ref sink) = self.sink {
            let dur = Duration::from_secs_f64(clamped);
            sink.try_seek(dur)
                .map_err(|e| tr(self.lang, "err_seek").replace("{msg}", &format!("{:?}", e)))?;
            self.accumulated_secs = clamped;
            if self.state == PlaybackState::Playing {
                self.playing_since = Some(Instant::now());
            } else {
                self.playing_since = None;
            }
            Ok(())
        } else {
            Err(tr(self.lang, "toast_no_track").to_string())
        }
    }

    pub fn set_volume(&mut self, vol: f32) {
        self.volume = vol.clamp(0.0, 1.0);
        if self.volume > 0.0 {
            self.muted = false;
        }
        if let Some(ref sink) = self.sink {
            sink.set_volume(if self.muted { 0.0 } else { self.volume });
        }
    }

    pub fn toggle_mute(&mut self) {
        self.muted = !self.muted;
        if let Some(ref sink) = self.sink {
            sink.set_volume(if self.muted { 0.0 } else { self.volume });
        }
    }

    /// Accurate playback position in seconds (works reliably across pause, resume, and seek)
    pub fn position_secs(&self) -> f64 {
        if self.sink.is_none() || self.state == PlaybackState::Stopped {
            return 0.0;
        }
        let elapsed = self
            .playing_since
            .map(|t| t.elapsed().as_secs_f64())
            .unwrap_or(0.0);
        let pos = (self.accumulated_secs + elapsed).max(0.0);
        if let Some(dur) = self.duration_secs {
            if dur > 0.0 {
                return pos.min(dur);
            }
        }
        pos
    }

    /// Returns true when the current track has finished playing naturally
    pub fn is_finished(&self) -> bool {
        if self.state == PlaybackState::Playing {
            if let Some(ref sink) = self.sink {
                return sink.empty();
            }
        }
        false
    }
}
