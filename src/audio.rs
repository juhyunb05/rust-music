use crate::i18n::{tr, Lang};
use rodio::{source::SeekError as RodioSeekError, OutputStream, OutputStreamHandle, Sink, Source};
use std::error::Error as StdError;
use std::fmt;
use std::fs::File;
use std::io::{BufReader, ErrorKind, Read, Result as IoResult, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, Instant};
use symphonia::core::{
    audio::{AudioBufferRef, SampleBuffer, SignalSpec},
    codecs::{Decoder as SymphoniaCodecDecoder, DecoderOptions, CODEC_TYPE_NULL},
    errors::Error as SymphoniaError,
    formats::{FormatOptions, FormatReader, SeekMode, SeekTo, SeekedTo},
    io::{MediaSource, MediaSourceStream},
    meta::MetadataOptions,
    probe::Hint,
    units::{self, Time, TimeBase},
};
use symphonia::default::{get_codecs, get_probe};

const MAX_DECODE_RETRIES: usize = 3;

#[derive(Debug)]
struct SimpleSeekError(String);

impl fmt::Display for SimpleSeekError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl StdError for SimpleSeekError {}

fn other_seek_err(msg: impl Into<String>) -> RodioSeekError {
    RodioSeekError::Other(Box::new(SimpleSeekError(msg.into())))
}

/// MediaSource wrapper around `BufReader<File>` that caches `byte_len` so
/// Symphonia's MP3/FLAC/AAC/MP4 demuxers can binary-seek files without a TOC.
struct SeekableFileSource {
    inner: BufReader<File>,
    byte_len: Option<u64>,
}

impl SeekableFileSource {
    fn from_file(file: File) -> Self {
        let byte_len = file.metadata().ok().map(|m| m.len());
        Self {
            inner: BufReader::new(file),
            byte_len,
        }
    }
}

impl MediaSource for SeekableFileSource {
    fn is_seekable(&self) -> bool {
        true
    }

    fn byte_len(&self) -> Option<u64> {
        self.byte_len
    }
}

impl Read for SeekableFileSource {
    fn read(&mut self, buf: &mut [u8]) -> IoResult<usize> {
        self.inner.read(buf)
    }
}

impl Seek for SeekableFileSource {
    fn seek(&mut self, pos: SeekFrom) -> IoResult<u64> {
        self.inner.seek(pos)
    }
}

struct ProbedTrack {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn SymphoniaCodecDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    total_duration: Option<Time>,
}

fn probe_file_with(path: &Path, file: File) -> Result<ProbedTrack, String> {
    let source = SeekableFileSource::from_file(file);
    let mss = MediaSourceStream::new(Box::new(source), Default::default());

    let mut hint = Hint::new();
    if let Some(ext) = path.extension().and_then(|e| e.to_str()) {
        hint.with_extension(ext);
    }

    let format_opts = FormatOptions {
        enable_gapless: true,
        ..Default::default()
    };
    let probed = get_probe()
        .format(&hint, mss, &format_opts, &MetadataOptions::default())
        .map_err(|e| e.to_string())?;

    let track = probed
        .format
        .default_track()
        .filter(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        .or_else(|| {
            probed
                .format
                .tracks()
                .iter()
                .find(|t| t.codec_params.codec != CODEC_TYPE_NULL)
        })
        .ok_or_else(|| "No supported audio track".to_string())?;

    let track_id = track.id;
    let time_base = track.codec_params.time_base;
    let total_duration = time_base
        .zip(track.codec_params.n_frames)
        .map(|(base, frames)| base.calc_time(frames));

    let decoder = get_codecs()
        .make(&track.codec_params, &DecoderOptions::default())
        .map_err(|e| e.to_string())?;

    Ok(ProbedTrack {
        format: probed.format,
        decoder,
        track_id,
        time_base,
        total_duration,
    })
}

fn is_eof_error(err: &SymphoniaError) -> bool {
    matches!(err, SymphoniaError::IoError(e) if e.kind() == ErrorKind::UnexpectedEof)
}

fn time_to_duration(t: Time) -> Duration {
    let nanos = (t.frac.clamp(0.0, 0.999_999_999) * 1_000_000_000.0) as u32;
    Duration::new(t.seconds, nanos)
}

fn copy_sample_buffer(decoded: AudioBufferRef<'_>, spec: &SignalSpec) -> SampleBuffer<i16> {
    let duration = units::Duration::from(decoded.capacity() as u64);
    let mut buffer = SampleBuffer::<i16>::new(duration, *spec);
    buffer.copy_interleaved_ref(decoded);
    buffer
}

struct SymphoniaSource {
    path: PathBuf,
    format: Box<dyn FormatReader>,
    decoder: Box<dyn SymphoniaCodecDecoder>,
    track_id: u32,
    time_base: Option<TimeBase>,
    total_duration: Option<Time>,
    buffer: SampleBuffer<i16>,
    spec: SignalSpec,
    current_frame_offset: usize,
    finished: bool,
}

impl SymphoniaSource {
    fn open_file(path: &Path, file: File) -> Result<Self, String> {
        let mut probed = probe_file_with(path, file)?;
        let mut decode_errors = 0usize;
        let decoded = loop {
            let packet = match probed.format.next_packet() {
                Ok(packet) => packet,
                Err(e) if is_eof_error(&e) => {
                    let last = probed.decoder.last_decoded();
                    let spec = last.spec().to_owned();
                    let buffer = SampleBuffer::<i16>::new(0, spec);
                    return Ok(Self {
                        path: path.to_path_buf(),
                        format: probed.format,
                        decoder: probed.decoder,
                        track_id: probed.track_id,
                        time_base: probed.time_base,
                        total_duration: probed.total_duration,
                        buffer,
                        spec,
                        current_frame_offset: 0,
                        finished: true,
                    });
                }
                Err(e) => return Err(e.to_string()),
            };

            if packet.track_id() != probed.track_id {
                continue;
            }

            match probed.decoder.decode(&packet) {
                Ok(decoded) => break decoded,
                Err(SymphoniaError::ResetRequired) if decode_errors < MAX_DECODE_RETRIES => {
                    decode_errors += 1;
                    probed.decoder.reset();
                }
                Err(SymphoniaError::DecodeError(_)) if decode_errors < MAX_DECODE_RETRIES => {
                    decode_errors += 1;
                }
                Err(e) => return Err(e.to_string()),
            }
        };

        let spec = decoded.spec().to_owned();
        let buffer = copy_sample_buffer(decoded, &spec);

        Ok(Self {
            path: path.to_path_buf(),
            format: probed.format,
            decoder: probed.decoder,
            track_id: probed.track_id,
            time_base: probed.time_base,
            total_duration: probed.total_duration,
            buffer,
            spec,
            current_frame_offset: 0,
            finished: false,
        })
    }

    fn decode_next_packet_from(
        format: &mut dyn FormatReader,
        decoder: &mut dyn SymphoniaCodecDecoder,
        track_id: u32,
        first_packet: symphonia::core::formats::Packet,
    ) -> Result<Option<(SignalSpec, SampleBuffer<i16>)>, SymphoniaError> {
        let mut decode_errors = 0usize;
        let mut packet = first_packet;
        loop {
            match decoder.decode(&packet) {
                Ok(decoded) => {
                    let spec = decoded.spec().to_owned();
                    let buf = copy_sample_buffer(decoded, &spec);
                    return Ok(Some((spec, buf)));
                }
                Err(SymphoniaError::ResetRequired) if decode_errors < MAX_DECODE_RETRIES => {
                    decode_errors += 1;
                    decoder.reset();
                }
                Err(SymphoniaError::DecodeError(_)) if decode_errors < MAX_DECODE_RETRIES => {
                    decode_errors += 1;
                    loop {
                        match format.next_packet() {
                            Ok(next) if next.track_id() == track_id => {
                                packet = next;
                                break;
                            }
                            Ok(_) => continue,
                            Err(e) if is_eof_error(&e) => return Ok(None),
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    fn refine_position(
        &mut self,
        seek_res: SeekedTo,
        channel_offset: usize,
    ) -> Result<(), RodioSeekError> {
        let mut samples_to_pass = seek_res.required_ts.saturating_sub(seek_res.actual_ts);
        let target_packet = loop {
            let candidate = match self.format.next_packet() {
                Ok(p) => p,
                Err(e) if is_eof_error(&e) => {
                    self.buffer = SampleBuffer::<i16>::new(0, self.spec);
                    self.current_frame_offset = 0;
                    self.finished = true;
                    return Ok(());
                }
                Err(e) => return Err(other_seek_err(e.to_string())),
            };
            if candidate.track_id() != self.track_id {
                continue;
            }
            if candidate.dur() > samples_to_pass {
                break candidate;
            }
            samples_to_pass -= candidate.dur();
        };

        match Self::decode_next_packet_from(
            self.format.as_mut(),
            self.decoder.as_mut(),
            self.track_id,
            target_packet,
        ) {
            Ok(Some((spec, buf))) => {
                self.spec = spec;
                self.buffer = buf;
                let ch = self.channels().max(1) as usize;
                let offset = samples_to_pass as usize * ch + channel_offset;
                self.current_frame_offset = offset.min(self.buffer.len());
                self.finished = false;
                Ok(())
            }
            Ok(None) => {
                self.buffer = SampleBuffer::<i16>::new(0, self.spec);
                self.current_frame_offset = 0;
                self.finished = true;
                Ok(())
            }
            Err(e) => Err(other_seek_err(e.to_string())),
        }
    }

    /// Universal fallback when `FormatReader::seek` fails (e.g. ForwardOnly or
    /// missing seek index): reopen from byte 0 and skip packet headers to `pos`.
    fn seek_by_packet_scan(
        &mut self,
        target_time: Time,
        channel_offset: usize,
    ) -> Result<(), RodioSeekError> {
        let file = File::open(&self.path).map_err(|e| other_seek_err(e.to_string()))?;
        let mut probed = probe_file_with(&self.path, file).map_err(other_seek_err)?;
        let target_ts = probed
            .time_base
            .map(|tb| tb.calc_timestamp(target_time))
            .unwrap_or_else(|| {
                let secs = target_time.seconds as f64 + target_time.frac;
                (secs * self.spec.rate as f64).round().max(0.0) as u64
            });

        let mut elapsed_ts = 0u64;
        let target_packet = loop {
            let candidate = match probed.format.next_packet() {
                Ok(p) => p,
                Err(e) if is_eof_error(&e) => {
                    self.format = probed.format;
                    self.decoder = probed.decoder;
                    self.track_id = probed.track_id;
                    self.time_base = probed.time_base;
                    self.buffer = SampleBuffer::<i16>::new(0, self.spec);
                    self.current_frame_offset = 0;
                    self.finished = true;
                    return Ok(());
                }
                Err(e) => return Err(other_seek_err(e.to_string())),
            };
            if candidate.track_id() != probed.track_id {
                continue;
            }
            let dur = candidate.dur();
            if dur > 0 {
                if elapsed_ts.saturating_add(dur) > target_ts {
                    break candidate;
                }
                elapsed_ts = elapsed_ts.saturating_add(dur);
            } else if candidate.ts() >= target_ts {
                break candidate;
            }
        };

        let samples_to_pass = target_ts.saturating_sub(elapsed_ts);
        match Self::decode_next_packet_from(
            probed.format.as_mut(),
            probed.decoder.as_mut(),
            probed.track_id,
            target_packet,
        ) {
            Ok(Some((spec, buf))) => {
                self.format = probed.format;
                self.decoder = probed.decoder;
                self.track_id = probed.track_id;
                self.time_base = probed.time_base;
                self.spec = spec;
                self.buffer = buf;
                let ch = self.channels().max(1) as usize;
                let offset = samples_to_pass as usize * ch + channel_offset;
                self.current_frame_offset = offset.min(self.buffer.len());
                self.finished = false;
                Ok(())
            }
            Ok(None) => {
                self.format = probed.format;
                self.decoder = probed.decoder;
                self.track_id = probed.track_id;
                self.time_base = probed.time_base;
                self.buffer = SampleBuffer::<i16>::new(0, self.spec);
                self.current_frame_offset = 0;
                self.finished = true;
                Ok(())
            }
            Err(e) => Err(other_seek_err(e.to_string())),
        }
    }

    fn try_format_seek(
        &mut self,
        mode: SeekMode,
        time: Time,
        channel_offset: usize,
    ) -> Result<(), RodioSeekError> {
        let seek_res = self
            .format
            .seek(
                mode,
                SeekTo::Time {
                    time,
                    track_id: Some(self.track_id),
                },
            )
            .map_err(|e| other_seek_err(e.to_string()))?;
        self.decoder.reset();
        self.refine_position(seek_res, channel_offset)
    }
}

impl Iterator for SymphoniaSource {
    type Item = i16;

    #[inline]
    fn next(&mut self) -> Option<i16> {
        if self.finished {
            return None;
        }
        while self.current_frame_offset >= self.buffer.len() {
            let next_pkt = loop {
                match self.format.next_packet() {
                    Ok(p) if p.track_id() == self.track_id => break p,
                    Ok(_) => continue,
                    Err(_) => {
                        self.finished = true;
                        return None;
                    }
                }
            };
            match Self::decode_next_packet_from(
                self.format.as_mut(),
                self.decoder.as_mut(),
                self.track_id,
                next_pkt,
            ) {
                Ok(Some((spec, buf))) => {
                    self.spec = spec;
                    self.buffer = buf;
                    self.current_frame_offset = 0;
                }
                Ok(None) | Err(_) => {
                    self.finished = true;
                    return None;
                }
            }
        }

        let sample = self.buffer.samples()[self.current_frame_offset];
        self.current_frame_offset += 1;
        Some(sample)
    }
}

impl Source for SymphoniaSource {
    #[inline]
    fn current_frame_len(&self) -> Option<usize> {
        if self.finished {
            Some(0)
        } else {
            let rem = self
                .buffer
                .samples()
                .len()
                .saturating_sub(self.current_frame_offset);
            if rem > 0 {
                Some(rem)
            } else {
                Some(self.buffer.samples().len().max(1))
            }
        }
    }

    #[inline]
    fn channels(&self) -> u16 {
        self.spec.channels.count() as u16
    }

    #[inline]
    fn sample_rate(&self) -> u32 {
        self.spec.rate
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        self.total_duration.map(time_to_duration)
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), RodioSeekError> {
        let clamped_pos = match self.total_duration() {
            Some(dur) if dur > Duration::from_millis(10) && pos >= dur.saturating_sub(Duration::from_millis(5)) => {
                dur.saturating_sub(Duration::from_millis(5))
            }
            _ => pos,
        };
        let time: Time = clamped_pos.as_secs_f64().into();
        let ch = self.channels().max(1) as usize;
        let channel_offset = self.current_frame_offset % ch;

        if self.try_format_seek(SeekMode::Accurate, time, channel_offset).is_ok() {
            return Ok(());
        }
        if self.try_format_seek(SeekMode::Coarse, time, channel_offset).is_ok() {
            return Ok(());
        }
        self.seek_by_packet_scan(time, channel_offset)
    }
}

// ---------------------------------------------------------------------------
// DSP: 10-band graphic equalizer (RBJ biquads) + peak volume normalization
// ---------------------------------------------------------------------------

/// ISO graphic-equalizer band center frequencies (Hz).
pub const EQ_FREQS: [f32; 10] = [32.0, 64.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0];

/// Filter type per band: 0 = lowshelf, 1 = peaking, 2 = highshelf.
const EQ_KINDS: [u8; 10] = [0, 1, 1, 1, 1, 1, 1, 1, 1, 2];

/// Preset EQ curves (10 bands, dB) offered in the equalizer window.
pub const EQ_PRESETS: [(&str, [f32; 10]); 12] = [
    ("Flat", [0.0; 10]),
    ("Bass Boost", [8.0, 6.0, 4.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0]),
    ("Sub Bass", [9.0, 7.0, 4.0, 1.0, 0.0, 0.0, 0.0, 0.0, 2.0, 3.0]),
    ("Vocal", [-2.0, -1.0, 0.0, 2.0, 4.0, 4.0, 2.0, 0.0, 0.0, 0.0]),
    ("Rock", [5.0, 3.0, 0.0, 0.0, -2.0, 0.0, 2.0, 4.0, 5.0, 5.0]),
    ("Pop", [2.0, 3.0, 5.0, 3.0, 0.0, -1.0, 1.0, 3.0, 4.0, 3.0]),
    ("Jazz", [3.0, 2.0, 0.0, 1.0, -1.0, 0.0, 1.0, 2.0, 3.0, 4.0]),
    ("Classical", [4.0, 3.0, 2.0, 0.0, -1.0, -1.0, 0.0, 2.0, 3.0, 4.0]),
    ("Electronic", [6.0, 4.0, 1.0, 0.0, -2.0, 0.0, 0.0, 2.0, 5.0, 6.0]),
    ("Dance", [7.0, 5.0, 2.0, 0.0, -1.0, 1.0, 2.0, 4.0, 6.0, 7.0]),
    ("Live", [-1.0, 0.0, 2.0, 3.0, 1.0, 0.0, 2.0, 3.0, 4.0, 4.0]),
    ("Spoken", [-3.0, -2.0, 0.0, 2.0, 5.0, 5.0, 3.0, 1.0, 0.0, 0.0]),
];

#[derive(Clone, Copy)]
struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

impl Biquad {
    #[inline]
    fn process(&mut self, x: f32) -> f32 {
        let y = self.b0 * x + self.b1 * self.x1 + self.b2 * self.x2
            - self.a1 * self.y1
            - self.a2 * self.y2;
        self.x2 = self.x1;
        self.x1 = x;
        self.y2 = self.y1;
        self.y1 = y;
        y
    }
}

/// RBJ cookbook coefficients, normalized by a0. `q` controls band width
/// (shelves: slope; peaking: bandwidth). Returns identity when gain is 0.
fn biquad_coeffs(kind: u8, f0: f32, gain_db: f32, q: f32, rate: u32) -> (f32, f32, f32, f32, f32) {
    if gain_db.abs() < 0.01 {
        return (1.0, 0.0, 0.0, 0.0, 0.0);
    }
    let a = 10f32.powf(gain_db / 40.0);
    let sw = (2.0 * std::f32::consts::PI * f0 / rate as f32).sin();
    let cw = (2.0 * std::f32::consts::PI * f0 / rate as f32).cos();
    let q = q.clamp(0.1, 8.0);
    let alpha = sw / (2.0 * q);
    let sqrt_a = a.sqrt();
    let (b0, b1, b2, a0, a1, a2) = match kind {
        0 => {
            // lowshelf
            let alpha = alpha * sqrt_a;
            (
                a * ((a + 1.0) - (a - 1.0) * cw + 2.0 * alpha),
                2.0 * a * ((a - 1.0) - (a + 1.0) * cw),
                a * ((a + 1.0) - (a - 1.0) * cw - 2.0 * alpha),
                (a + 1.0) + (a - 1.0) * cw + 2.0 * alpha,
                -2.0 * ((a - 1.0) + (a + 1.0) * cw),
                (a + 1.0) + (a - 1.0) * cw - 2.0 * alpha,
            )
        }
        2 => {
            // highshelf
            let alpha = alpha * sqrt_a;
            (
                a * ((a + 1.0) + (a - 1.0) * cw + 2.0 * alpha),
                -2.0 * a * ((a - 1.0) + (a + 1.0) * cw),
                a * ((a + 1.0) + (a - 1.0) * cw - 2.0 * alpha),
                (a + 1.0) - (a - 1.0) * cw + 2.0 * alpha,
                2.0 * ((a - 1.0) - (a + 1.0) * cw),
                (a + 1.0) - (a - 1.0) * cw - 2.0 * alpha,
            )
        }
        _ => {
            // peaking
            (
                1.0 + alpha * a,
                -2.0 * cw,
                1.0 - alpha * a,
                1.0 + alpha / a,
                -2.0 * cw,
                1.0 - alpha / a,
            )
        }
    };
    (b0 / a0, b1 / a0, b2 / a0, a1 / a0, a2 / a0)
}

/// Per-channel biquad chain, one filter per EQ band.
struct EqChain {
    filters: Vec<[Biquad; 10]>,
}

fn build_eq(gains: [f32; 10], qs: [f32; 10], rate: u32, channels: usize) -> EqChain {
    let channel = || {
        let mut out = [Biquad { b0: 1.0, b1: 0.0, b2: 0.0, a1: 0.0, a2: 0.0, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }; 10];
        for (i, band) in out.iter_mut().enumerate() {
            *band = Biquad::from_coeffs(biquad_coeffs(EQ_KINDS[i], EQ_FREQS[i], gains[i], qs[i], rate));
        }
        out
    };
    EqChain { filters: (0..channels).map(|_| channel()).collect() }
}

impl Biquad {
    fn from_coeffs(c: (f32, f32, f32, f32, f32)) -> Self {
        let (b0, b1, b2, a1, a2) = c;
        Self { b0, b1, b2, a1, a2, x1: 0.0, x2: 0.0, y1: 0.0, y2: 0.0 }
    }
}

/// Magnitude response of one biquad (normalized coefficients) at frequency `f`, in dB.
fn biquad_mag_db(b0: f32, b1: f32, b2: f32, a1: f32, a2: f32, f: f32, rate: u32) -> f32 {
    let w = 2.0 * std::f32::consts::PI * f / rate as f32;
    let (cw, sw) = (w.cos(), w.sin());
    // z^-1 = e^-jw, z^-2 = e^-2jw
    let (c2, s2) = (2.0 * cw * cw - 1.0, 2.0 * sw * cw);
    let nr = b0 + b1 * cw + b2 * c2;
    let ni = -(b1 * sw + b2 * s2);
    let dr = 1.0 + a1 * cw + a2 * c2;
    let di = -(a1 * sw + a2 * s2);
    let mag2 = (nr * nr + ni * ni) / (dr * dr + di * di).max(1e-12);
    10.0 * mag2.max(1e-12).log10()
}

/// Frequency response (dB) of the full EQ chain — preamp plus every band —
/// evaluated at `freqs`. Used by the equalizer window to draw the curve.
pub fn eq_response_db(
    gains: [f32; 10],
    qs: [f32; 10],
    preamp_db: f32,
    freqs: &[f32],
    rate: u32,
) -> Vec<f32> {
    let coeffs: Vec<(f32, f32, f32, f32, f32)> = (0..10)
        .map(|i| biquad_coeffs(EQ_KINDS[i], EQ_FREQS[i], gains[i], qs[i], rate))
        .collect();
    freqs
        .iter()
        .map(|&f| {
            let mut db = preamp_db;
            for &(b0, b1, b2, a1, a2) in &coeffs {
                db += biquad_mag_db(b0, b1, b2, a1, a2, f, rate);
            }
            db
        })
        .collect()
}

/// Wraps an i16 sample source, applying the EQ chain and a normalization gain.
struct DspSource<S> {
    inner: S,
    channels: usize,
    sample_pos: usize,
    eq: Option<EqChain>,
    gain: f32,
    active: bool,
}

impl<S: Iterator<Item = i16>> Iterator for DspSource<S> {
    type Item = i16;

    #[inline]
    fn next(&mut self) -> Option<i16> {
        let s = self.inner.next()?;
        if !self.active {
            return Some(s);
        }
        let ch = self.sample_pos % self.channels.max(1);
        self.sample_pos = self.sample_pos.wrapping_add(1);
        let mut y = s as f32 / 32768.0;
        if let Some(eq) = &mut self.eq {
            // Serial chain: the sample passes through all 10 bands of its channel.
            for f in eq.filters[ch].iter_mut() {
                y = f.process(y);
            }
        }
        y *= self.gain;
        Some((y.clamp(-1.0, 1.0) * 32767.0) as i16)
    }
}

impl<S: Source<Item = i16> + Send> Source for DspSource<S> {
    #[inline]
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }

    #[inline]
    fn channels(&self) -> u16 {
        self.inner.channels()
    }

    #[inline]
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }

    #[inline]
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }

    fn try_seek(&mut self, pos: Duration) -> Result<(), RodioSeekError> {
        self.inner.try_seek(pos)
    }
}

/// Peak-normalization gain for a track: scales the loudest sample to ~full scale
/// (capped at +20 dB). Decodes the whole file once; returns 1.0 on any failure.
fn compute_peak_gain(path: &Path) -> f32 {
    let Ok(file) = File::open(path) else { return 1.0 };
    let Ok(mut src) = SymphoniaSource::open_file(path, file) else {
        return 1.0;
    };
    let mut peak = 0.0f32;
    while let Some(s) = src.next() {
        let a = (s as f32).abs();
        if a > peak {
            peak = a;
        }
    }
    if peak < 1.0 {
        1.0
    } else {
        (32000.0 / peak).min(10.0)
    }
}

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
    eq_enabled: bool,
    eq_gains: [f32; 10],
    eq_qs: [f32; 10],
    eq_preamp: f32,
    normalize: bool,
    replaygain_db: Option<f32>,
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
            eq_enabled: false,
            eq_gains: [0.0; 10],
            eq_qs: [1.0; 10],
            eq_preamp: 0.0,
            normalize: false,
            replaygain_db: None,
        }
    }

    /// Set the current track's ReplayGain tag (dB). Takes effect on next play;
    /// skips the whole-file peak scan when normalization is on.
    pub fn set_replaygain_db(&mut self, db: Option<f32>) {
        self.replaygain_db = db;
    }

    /// Apply EQ / normalization settings. Restarts the current track (if any)
    /// at the same position so changes take effect immediately.
    pub fn set_dsp(
        &mut self,
        eq_enabled: bool,
        eq_gains: [f32; 10],
        eq_qs: [f32; 10],
        eq_preamp: f32,
        normalize: bool,
    ) {
        self.eq_enabled = eq_enabled;
        self.eq_gains = eq_gains;
        self.eq_qs = eq_qs;
        self.eq_preamp = eq_preamp;
        self.normalize = normalize;
        if self.state != PlaybackState::Stopped {
            if let Some(path) = self.current_path.clone() {
                let pos = self.position_secs();
                let was_paused = self.state == PlaybackState::Paused;
                let _ = self.play_file(&path);
                let _ = self.seek(pos);
                if was_paused {
                    self.pause();
                }
            }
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
        let source = SymphoniaSource::open_file(path, file)
            .map_err(|e| tr(self.lang, "err_decode").replace("{msg}", &e))?;
        let decoded_dur = source.total_duration().map(|d| d.as_secs_f64());

        // Wrap with DSP: per-channel EQ chain + peak-normalization gain.
        let rate = source.sample_rate();
        let ch = source.channels().max(1) as usize;
        // Prefer the ReplayGain tag (instant); fall back to a full-file peak scan.
        let gain = if self.normalize {
            match self.replaygain_db {
                Some(db) => (10f32.powf(db / 20.0)).clamp(0.1, 10.0),
                None => compute_peak_gain(path),
            }
        } else {
            1.0
        };
        // The EQ preamp trims overall output; fold it into the DSP gain.
        let gain = if self.eq_enabled {
            gain * 10f32.powf(self.eq_preamp.clamp(-12.0, 12.0) / 20.0)
        } else {
            gain
        };
        let eq = if self.eq_enabled {
            Some(build_eq(self.eq_gains, self.eq_qs, rate, ch))
        } else {
            None
        };
        let active = eq.is_some() || gain != 1.0;
        let source = DspSource {
            inner: source,
            channels: ch,
            sample_pos: 0,
            eq,
            gain,
            active,
        };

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

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    fn write_test_wav(path: &Path, sample_rate: u32, secs: f32) {
        let num_samples = (sample_rate as f32 * secs) as u32;
        let data_bytes = num_samples * 2;
        let mut f = File::create(path).unwrap();
        f.write_all(b"RIFF").unwrap();
        f.write_all(&(36 + data_bytes).to_le_bytes()).unwrap();
        f.write_all(b"WAVEfmt ").unwrap();
        f.write_all(&16u32.to_le_bytes()).unwrap();
        f.write_all(&1u16.to_le_bytes()).unwrap(); // PCM
        f.write_all(&1u16.to_le_bytes()).unwrap(); // mono
        f.write_all(&sample_rate.to_le_bytes()).unwrap();
        f.write_all(&(sample_rate * 2).to_le_bytes()).unwrap();
        f.write_all(&2u16.to_le_bytes()).unwrap();
        f.write_all(&16u16.to_le_bytes()).unwrap();
        f.write_all(b"data").unwrap();
        f.write_all(&data_bytes.to_le_bytes()).unwrap();
        for i in 0..num_samples {
            // Encode sample index smoothly in amplitude ramp so seek position is testable
            let s = ((i as f32 / num_samples as f32) * 30000.0) as i16;
            f.write_all(&s.to_le_bytes()).unwrap();
        }
    }

    #[test]
    fn dsp_flat_eq_is_identity_and_gain_applies() {
        let eq = build_eq([0.0; 10], [1.0; 10], 44100, 1);
        let src = DspSource {
            inner: std::iter::repeat(1000i16).take(100),
            channels: 1,
            sample_pos: 0,
            eq: Some(eq),
            gain: 2.0,
            active: true,
        };
        let out: Vec<i16> = src.collect();
        // 1000/32768 * 2 * 32767 ~= 2000
        assert!(out.iter().all(|&s| (1998..=2001).contains(&s)), "got {:?}", &out[..3]);
    }

    #[test]
    fn eq_response_is_flat_when_neutral_and_boosts_at_band_center() {
        let flat = eq_response_db([0.0; 10], [1.0; 10], 0.0, &[60.0, 1000.0, 12000.0], 44100);
        assert!(flat.iter().all(|&d| d.abs() < 0.05), "flat resp = {flat:?}");

        let mut gains = [0.0; 10];
        gains[5] = 6.0; // 1 kHz peaking band
        let resp = eq_response_db(gains, [1.0; 10], 0.0, &[1000.0], 44100);
        assert!((resp[0] - 6.0).abs() < 0.2, "1kHz boost resp = {resp:?}");

        let pre = eq_response_db([0.0; 10], [1.0; 10], -3.0, &[1000.0], 44100);
        assert!((pre[0] + 3.0).abs() < 0.05, "preamp resp = {pre:?}");
    }

    #[test]
    fn peak_gain_scales_loudest_sample_to_full_scale() {
        let p = std::env::temp_dir().join("rustmusic_test_norm.wav");
        write_test_wav(&p, 44100, 0.5); // ramp peaks at 30000
        let g = compute_peak_gain(&p);
        assert!((g - 32000.0 / 30000.0).abs() < 0.01, "gain={g}");
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn seekable_file_source_reports_byte_len() {
        let p = std::env::temp_dir().join("rustmusic_test_bytelen.wav");
        write_test_wav(&p, 44100, 0.5);
        let f = File::open(&p).unwrap();
        let src = SeekableFileSource::from_file(f);
        assert!(src.is_seekable());
        assert_eq!(src.byte_len(), Some(44 + 22050 * 2));
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn symphonia_source_seeks_forward_backward_and_end_without_error() {
        let p = std::env::temp_dir().join("rustmusic_test_seek.wav");
        write_test_wav(&p, 44100, 2.0);
        let mut src = SymphoniaSource::open_file(&p, File::open(&p).unwrap()).unwrap();
        assert_eq!(src.channels(), 1);
        assert_eq!(src.sample_rate(), 44100);
        let dur = src.total_duration().unwrap();
        assert!((dur.as_secs_f64() - 2.0).abs() < 0.02, "dur={dur:?}");

        // Forward seek to 1.2s
        src.try_seek(Duration::from_millis(1200)).unwrap();
        let s1 = src.next().unwrap();
        assert!(s1 > 15000, "expected ramp sample past 50%, got {s1}");

        // Backward seek to 0.2s
        src.try_seek(Duration::from_millis(200)).unwrap();
        let s2 = src.next().unwrap();
        assert!(s2 < 5000, "expected ramp sample near 10%, got {s2}");

        // Seek right at/past end should succeed gracefully without error
        src.try_seek(Duration::from_millis(1999)).unwrap();
        src.try_seek(Duration::from_secs(5)).unwrap();

        // Direct fallback packet-scan seek forward & backward
        src.seek_by_packet_scan(1.5f64.into(), 0).unwrap();
        let s3 = src.next().unwrap();
        assert!(s3 > 20000, "expected ramp sample past 75%, got {s3}");

        src.seek_by_packet_scan(0.1f64.into(), 0).unwrap();
        let s4 = src.next().unwrap();
        assert!(s4 < 3000, "expected ramp sample near 5%, got {s4}");

        let _ = std::fs::remove_file(&p);
    }
}
