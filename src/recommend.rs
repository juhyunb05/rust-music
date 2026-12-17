//! On-device music analysis, listening history and taste-based recommendation engine.
//!
//! Audio files are decoded with rodio/symphonia, downsampled into ~11 kHz mono
//! segments and analysed with a small in-house FFT: loudness/energy, spectral
//! brightness, flatness, tempo (onset autocorrelation), major/minor valence and
//! danceability. Cached `TrackAnalysis` records feed a weighted taste profile
//! built from listening history and likes, which scores every track for Home.

use crate::metadata::Track;
use crate::playlists::Playlist;
use rodio::{Decoder, Source};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::f32::consts::PI;
use std::fs::File;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const ANALYSIS_VERSION: u32 = 1;
pub const MOODS: [&str; 6] = [
    "energetic",
    "happy",
    "chill",
    "melancholic",
    "intense",
    "focused",
];

pub fn now_unix() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Normalized identity for a path (matches the app's case-insensitive Windows handling).
pub fn path_key(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn appdata_dir() -> PathBuf {
    if let Ok(appdata) = std::env::var("APPDATA") {
        let dir = PathBuf::from(appdata).join(crate::APPDATA_DIR);
        let _ = std::fs::create_dir_all(&dir);
        return dir;
    }
    PathBuf::from(".")
}

fn write_json_atomic(path: &Path, json: &str) {
    let tmp = path.with_extension("json.tmp");
    if std::fs::write(&tmp, json).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

pub fn mood_label_key(mood: &str) -> &'static str {
    match mood {
        "energetic" => "mood_energetic",
        "happy" => "mood_happy",
        "chill" => "mood_chill",
        "melancholic" => "mood_melancholic",
        "intense" => "mood_intense",
        "focused" => "mood_focused",
        _ => "mood_chill",
    }
}

// ---------------------------------------------------------------------------
// Audio features & analysis
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct AudioFeatures {
    pub energy: f32,
    pub brightness: f32,
    pub valence: f32,
    pub bpm: f32,
    pub danceability: f32,
    pub acousticness: f32,
}

impl Default for AudioFeatures {
    fn default() -> Self {
        Self {
            energy: 0.5,
            brightness: 0.5,
            valence: 0.5,
            bpm: 100.0,
            danceability: 0.5,
            acousticness: 0.5,
        }
    }
}

impl AudioFeatures {
    /// Tempo mapped onto 0..1 (60–180 BPM).
    pub fn bpm_norm(&self) -> f32 {
        ((self.bpm - 60.0) / 120.0).clamp(0.0, 1.0)
    }

    fn add_scaled(&mut self, other: &AudioFeatures, w: f32) {
        self.energy += other.energy * w;
        self.brightness += other.brightness * w;
        self.valence += other.valence * w;
        self.bpm += other.bpm * w;
        self.danceability += other.danceability * w;
        self.acousticness += other.acousticness * w;
    }

    fn scaled(&self, w: f32) -> AudioFeatures {
        AudioFeatures {
            energy: self.energy * w,
            brightness: self.brightness * w,
            valence: self.valence * w,
            bpm: self.bpm * w,
            danceability: self.danceability * w,
            acousticness: self.acousticness * w,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct TrackAnalysis {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub modified_secs: u64,
    #[serde(default)]
    pub file_size_bytes: u64,
    pub features: AudioFeatures,
    #[serde(default)]
    pub mood: String,
}

#[derive(Debug, Clone, Default)]
pub struct AnalysisStore {
    pub by_key: HashMap<String, TrackAnalysis>,
    pub dirty: bool,
}

impl AnalysisStore {
    pub fn path() -> PathBuf {
        appdata_dir().join("analysis_cache.json")
    }

    fn from_json(json: &str) -> Self {
        Self {
            by_key: serde_json::from_str(json).unwrap_or_default(),
            dirty: false,
        }
    }

    fn to_json(&self) -> Option<String> {
        serde_json::to_string(&self.by_key).ok()
    }

    pub fn load() -> Self {
        std::fs::read_to_string(Self::path())
            .map(|s| Self::from_json(&s))
            .unwrap_or_default()
    }

    pub fn save_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        if let Some(json) = self.to_json() {
            write_json_atomic(&Self::path(), &json);
            self.dirty = false;
        }
    }

    pub fn valid_for<'a>(&'a self, track: &Track) -> Option<&'a TrackAnalysis> {
        let a = self.by_key.get(&path_key(&track.path))?;
        if a.version == ANALYSIS_VERSION
            && a.modified_secs == track.modified_secs
            && a.file_size_bytes == track.file_size_bytes
        {
            Some(a)
        } else {
            None
        }
    }

    pub fn insert(&mut self, key: String, analysis: TrackAnalysis) {
        self.by_key.insert(key, analysis);
        self.dirty = true;
    }
}

pub struct AnalysisJob {
    pub path: PathBuf,
    pub modified_secs: u64,
    pub file_size_bytes: u64,
    pub genre: String,
    pub duration_secs: f64,
}

pub struct AnalysisOutcome {
    pub key: String,
    pub analysis: TrackAnalysis,
}

/// Dedicated analysis worker so decoding never blocks UI or playback.
pub fn spawn_analysis_worker(rx: Receiver<AnalysisJob>) -> Receiver<AnalysisOutcome> {
    let (tx, out_rx) = mpsc::channel();
    std::thread::spawn(move || {
        while let Ok(job) = rx.recv() {
            let key = path_key(&job.path);
            let features = analyze_track_file(&job.path).unwrap_or_else(|| {
                features_from_metadata(&job.genre, job.duration_secs)
            });
            let mood = classify_mood(&features, &job.genre).to_string();
            let outcome = AnalysisOutcome {
                key,
                analysis: TrackAnalysis {
                    version: ANALYSIS_VERSION,
                    modified_secs: job.modified_secs,
                    file_size_bytes: job.file_size_bytes,
                    features,
                    mood,
                },
            };
            if tx.send(outcome).is_err() {
                break;
            }
        }
    });
    out_rx
}

/// Decode up to three short segments of the track, downmix to ~11 kHz mono
/// and extract audio features. Returns `None` if the file cannot be decoded.
pub fn analyze_track_file(path: &Path) -> Option<AudioFeatures> {
    let file = File::open(path).ok()?;
    // rodio panics via unreachable!() when the demuxer's initial seek fails
    // (e.g. file replaced/locked mid-rescan); isolate per track instead of
    // killing the whole analysis worker.
    let mut dec: Decoder<BufReader<File>> = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Decoder::new(BufReader::new(file))
    }))
    .ok()?
    .ok()?;
    let sr = dec.sample_rate().max(1);
    let channels = dec.channels().max(1) as usize;
    let stride = (sr as usize / 11025).max(1);
    let fs = sr as f32 / stride as f32;
    let dur = dec.total_duration().map(|d| d.as_secs_f64()).unwrap_or(0.0);
    const SEG_SECS: f64 = 18.0;

    let mut mono: Vec<f32> = Vec::with_capacity(fs as usize * 60);
    if dur > SEG_SECS * 4.0 {
        for frac in [0.12_f64, 0.45, 0.75] {
            let start = (dur * frac).min((dur - SEG_SECS).max(0.0));
            let _ = dec.try_seek(Duration::from_secs_f64(start));
            let max_frames = (sr as f64 * SEG_SECS) as usize;
            if decode_segment(&mut dec, &mut mono, max_frames, channels, stride) == 0 {
                break;
            }
        }
    } else {
        let max_frames = if dur > 0.0 {
            ((dur + 1.0).min(72.0) * sr as f64) as usize
        } else {
            sr as usize * 54
        };
        decode_segment(&mut dec, &mut mono, max_frames, channels, stride);
    }

    if mono.len() < 2048 {
        return None;
    }
    Some(analyze_samples(&mono, fs))
}

fn decode_segment(
    dec: &mut Decoder<BufReader<File>>,
    mono: &mut Vec<f32>,
    max_src_frames: usize,
    channels: usize,
    stride: usize,
) -> usize {
    let mut acc = 0.0f32;
    let mut ch = 0usize;
    let mut frames = 0usize;
    for sample in dec.by_ref() {
        acc += sample as f32 / 32768.0;
        ch += 1;
        if ch == channels {
            if frames % stride == 0 {
                mono.push(acc / channels as f32);
            }
            acc = 0.0;
            ch = 0;
            frames += 1;
            if frames >= max_src_frames {
                break;
            }
        }
    }
    frames
}

const FRAME: usize = 1024;
const HOP: usize = 512;

/// Extract musical features from mono PCM samples at `sample_rate` Hz.
pub fn analyze_samples(samples: &[f32], sample_rate: f32) -> AudioFeatures {
    if samples.len() < FRAME * 2 || sample_rate <= 0.0 {
        return AudioFeatures::default();
    }
    let mut window = vec![0.0f32; FRAME];
    for (i, w) in window.iter_mut().enumerate() {
        let x = i as f32 / (FRAME - 1) as f32;
        *w = 0.5 - 0.5 * (2.0 * PI * x).cos();
    }
    let bins = FRAME / 2 + 1;
    let mut re = vec![0.0f32; FRAME];
    let mut im = vec![0.0f32; FRAME];
    let mut mags = vec![0.0f32; bins];
    let mut prev_mag = vec![0.0f32; bins];
    let mut onset: Vec<f32> = Vec::new();
    let mut chroma = [0.0f32; 12];

    let chroma_bins: Vec<(usize, usize)> = (1..bins)
        .filter_map(|k| {
            let freq = k as f32 * sample_rate / FRAME as f32;
            if (55.0..=4000.0).contains(&freq) {
                let midi = 69.0 + 12.0 * (freq / 440.0).log2();
                let pc = (midi.round() as i32).rem_euclid(12) as usize;
                Some((k, pc))
            } else {
                None
            }
        })
        .collect();

    let mut rms_sum = 0.0f64;
    let mut zcr_sum = 0.0f64;
    let mut centroid_sum = 0.0f64;
    let mut rolloff_sum = 0.0f64;
    let mut flat_sum = 0.0f64;
    let mut flux_sum = 0.0f64;
    let mut frames = 0usize;

    let mut start = 0usize;
    while start + FRAME <= samples.len() {
        let frame = &samples[start..start + FRAME];
        let mut sq = 0.0f64;
        let mut zc = 0usize;
        for i in 0..FRAME {
            let s = frame[i];
            sq += s as f64 * s as f64;
            if i > 0 && ((s >= 0.0) != (frame[i - 1] >= 0.0)) {
                zc += 1;
            }
            re[i] = s * window[i];
            im[i] = 0.0;
        }
        rms_sum += (sq / FRAME as f64).sqrt();
        zcr_sum += zc as f64 / FRAME as f64;

        fft(&mut re, &mut im);

        let mut mag_sum = 0.0f64;
        let mut weighted = 0.0f64;
        let mut power_sum = 0.0f64;
        let mut log_sum = 0.0f64;
        let mut flux = 0.0f64;
        let mut log_power = [0.0f64; FRAME / 2 + 1];
        for k in 1..bins {
            let m = re[k].hypot(im[k]);
            mags[k] = m;
            let p = m as f64 * m as f64;
            let f_norm = k as f64 / (FRAME as f64 / 2.0);
            mag_sum += m as f64;
            weighted += f_norm * m as f64;
            power_sum += p;
            let lp = (p + 1e-12).ln();
            log_power[k] = lp;
            log_sum += lp;
            let d = m - prev_mag[k];
            if d > 0.0 {
                flux += d as f64;
            }
            prev_mag[k] = m;
        }
        for &(k, pc) in &chroma_bins {
            chroma[pc] += mags[k] * mags[k];
        }

        let centroid = if mag_sum > 1e-9 {
            weighted / mag_sum
        } else {
            0.0
        };
        centroid_sum += centroid;

        let mut acc = 0.0f64;
        let mut roll = 0.0f64;
        for k in 1..bins {
            let m = mags[k] as f64;
            acc += m * m;
            if acc >= 0.85 * power_sum {
                roll = k as f64 / (bins - 1) as f64;
                break;
            }
        }
        rolloff_sum += roll;

        let flat = if power_sum > 1e-12 {
            let n = (bins - 1) as f64;
            ((log_sum / n).exp() / (power_sum / n)).clamp(0.0, 1.0)
        } else {
            0.0
        };
        flat_sum += flat;

        let flux_n = if mag_sum > 1e-9 {
            flux / mag_sum
        } else {
            0.0
        };
        onset.push(flux_n as f32);
        flux_sum += flux_n;

        frames += 1;
        start += HOP;
    }

    if frames == 0 {
        return AudioFeatures::default();
    }
    let n = frames as f64;
    let rms_avg = (rms_sum / n) as f32;
    let db = 20.0 * (rms_avg + 1e-6).log10();
    let rms_norm = ((db + 36.0) / 28.0).clamp(0.0, 1.0);

    let centroid_avg = (centroid_sum / n) as f32;
    let rolloff_avg = (rolloff_sum / n) as f32;
    let brightness = (centroid_avg / 0.32 * 0.75 + rolloff_avg * 0.25).clamp(0.0, 1.0);

    let flat_avg = (flat_sum / n) as f32;
    let flat_norm = (flat_avg / 0.5).clamp(0.0, 1.0);
    let flux_avg = (flux_sum / n) as f32;
    let flux_norm = (flux_avg / 0.12).clamp(0.0, 1.0);
    let zcr_avg = (zcr_sum / n) as f32;
    let zcr_norm = (zcr_avg / 0.18).clamp(0.0, 1.0);

    let mean_onset = onset.iter().sum::<f32>() / onset.len().max(1) as f32;
    let centered: Vec<f32> = onset.iter().map(|x| x - mean_onset).collect();
    let fps = sample_rate / HOP as f32;
    let (bpm, beat_strength) = estimate_tempo(&centered, fps);
    let tempo_fit = (1.0 - ((bpm - 115.0).abs() / 90.0).clamp(0.0, 1.0)).clamp(0.0, 1.0);

    let energy = (0.78 * rms_norm + 0.12 * flux_norm + 0.10 * beat_strength).clamp(0.0, 1.0);
    let mode = chroma_valence(&chroma);
    let valence = (0.5 + 0.30 * mode
        + 0.14 * (brightness - 0.5)
        + 0.10 * (tempo_fit - 0.5)
        + 0.05 * (zcr_norm - 0.4))
        .clamp(0.0, 1.0);
    let danceability = (0.55 * beat_strength + 0.25 * energy + 0.20 * tempo_fit).clamp(0.0, 1.0);
    let acousticness =
        (0.40 * (1.0 - energy) + 0.25 * (1.0 - flux_norm) + 0.20 * (1.0 - flat_norm) + 0.15 * (1.0 - brightness))
            .clamp(0.0, 1.0);

    AudioFeatures {
        energy,
        brightness,
        valence,
        bpm,
        danceability,
        acousticness,
    }
}

/// In-place iterative radix-2 FFT.
fn fft(re: &mut [f32], im: &mut [f32]) {
    let n = re.len();
    debug_assert!(n.is_power_of_two() && n == im.len());
    let mut j = 0usize;
    for i in 1..n {
        let mut bit = n >> 1;
        while j & bit != 0 {
            j ^= bit;
            bit >>= 1;
        }
        j ^= bit;
        if i < j {
            re.swap(i, j);
            im.swap(i, j);
        }
    }
    let mut len = 2usize;
    while len <= n {
        let ang = -2.0 * PI / len as f32;
        let (wlen_re, wlen_im) = (ang.cos(), ang.sin());
        let mut i = 0usize;
        while i < n {
            let mut w_re = 1.0f32;
            let mut w_im = 0.0f32;
            for k in 0..len / 2 {
                let u_re = re[i + k];
                let u_im = im[i + k];
                let x = i + k + len / 2;
                let v_re = re[x] * w_re - im[x] * w_im;
                let v_im = re[x] * w_im + im[x] * w_re;
                re[i + k] = u_re + v_re;
                im[i + k] = u_im + v_im;
                re[x] = u_re - v_re;
                im[x] = u_im - v_im;
                let nw_re = w_re * wlen_re - w_im * wlen_im;
                let nw_im = w_re * wlen_im + w_im * wlen_re;
                w_re = nw_re;
                w_im = nw_im;
            }
            i += len;
        }
        len <<= 1;
    }
}

/// Tempo from onset-envelope autocorrelation (60–190 BPM) with a log-normal prior.
fn estimate_tempo(env: &[f32], fps: f32) -> (f32, f32) {
    if env.len() < 32 {
        return (100.0, 0.0);
    }
    let zero_lag = env.iter().map(|x| x * x).sum::<f32>() / env.len() as f32;
    if zero_lag <= 1e-12 {
        return (100.0, 0.0);
    }
    let mut best_score = 0.0f32;
    let mut best_lag = (fps * 60.0 / 115.0).max(1.0);
    for bpm in 60..=190 {
        let lag = (fps * 60.0 / bpm as f32).round() as usize;
        if lag == 0 || lag * 2 >= env.len() {
            continue;
        }
        let n = env.len() - lag;
        let corr = (0..n).map(|i| env[i] * env[i + lag]).sum::<f32>() / n as f32;
        let norm = (corr / zero_lag).max(0.0);
        let prior = (-0.5 * ((bpm as f32 / 115.0).ln() / 0.35).powi(2)).exp();
        let score = norm * prior;
        if score > best_score {
            best_score = score;
            best_lag = lag as f32;
        }
    }
    let bpm = fps * 60.0 / best_lag;
    (bpm.clamp(50.0, 220.0), best_score.clamp(0.0, 1.0))
}

/// Major vs minor key tendency from a 12-bin chroma vector (-1..1).
fn chroma_valence(chroma: &[f32; 12]) -> f32 {
    const MAJOR: [f32; 12] = [6.35, 2.23, 3.48, 2.33, 4.38, 4.09, 2.52, 5.19, 2.39, 3.66, 2.29, 2.88];
    const MINOR: [f32; 12] = [6.33, 2.68, 3.52, 5.38, 2.60, 3.53, 2.54, 4.75, 3.98, 2.69, 3.34, 3.17];
    let sum: f32 = chroma.iter().sum();
    if sum <= 1e-9 {
        return 0.0;
    }
    let mean = sum / 12.0;
    let c: [f32; 12] = std::array::from_fn(|i| chroma[i] / sum - mean / sum);
    let norm_c = c.iter().map(|x| x * x).sum::<f32>().sqrt();
    if norm_c <= 1e-6 {
        return 0.0;
    }
    let corr = |profile: &[f32; 12]| -> f32 {
        let pm = profile.iter().sum::<f32>() / 12.0;
        let mut dot = 0.0f32;
        let mut pn = 0.0f32;
        for i in 0..12 {
            let p = profile[i] - pm;
            dot += p * c[i];
            pn += p * p;
        }
        if pn <= 1e-9 {
            0.0
        } else {
            dot / (pn.sqrt() * norm_c)
        }
    };
    let mut best_major = -1.0f32;
    let mut best_minor = -1.0f32;
    for root in 0..12 {
        let mut maj = [0.0f32; 12];
        let mut min = [0.0f32; 12];
        for i in 0..12 {
            maj[(i + root) % 12] = MAJOR[i];
            min[(i + root) % 12] = MINOR[i];
        }
        best_major = best_major.max(corr(&maj));
        best_minor = best_minor.max(corr(&min));
    }
    (best_major - best_minor).clamp(-1.0, 1.0)
}

/// Metadata-only feature estimate used before audio analysis (or if decoding fails).
pub fn features_from_metadata(genre: &str, duration_secs: f64) -> AudioFeatures {
    let g = genre.to_lowercase();
    let mut f = AudioFeatures::default();
    if g.contains("metal") || g.contains("hardcore") || g.contains("punk") {
        f = AudioFeatures { energy: 0.88, brightness: 0.58, valence: 0.32, bpm: 150.0, danceability: 0.45, acousticness: 0.12 };
    } else if g.contains("classical") || g.contains("ambient") || g.contains("piano") || g.contains("new age") {
        f = AudioFeatures { energy: 0.25, brightness: 0.42, valence: 0.52, bpm: 82.0, danceability: 0.22, acousticness: 0.9 };
    } else if g.contains("ballad") || g.contains("sad") || g.contains("trot") {
        f = AudioFeatures { energy: 0.3, brightness: 0.42, valence: 0.25, bpm: 76.0, danceability: 0.28, acousticness: 0.72 };
    } else if g.contains("hip-hop") || g.contains("hip hop") || g.contains("rap") {
        f = AudioFeatures { energy: 0.7, brightness: 0.42, valence: 0.5, bpm: 95.0, danceability: 0.78, acousticness: 0.2 };
    } else if g.contains("electronic")
        || g.contains("edm")
        || g.contains("house")
        || g.contains("techno")
        || g.contains("dance")
        || g.contains("trance")
    {
        f = AudioFeatures { energy: 0.85, brightness: 0.7, valence: 0.65, bpm: 128.0, danceability: 0.85, acousticness: 0.12 };
    } else if g.contains("jazz") || g.contains("blues") || g.contains("soul") || g.contains("r&b") || g.contains("rnb") {
        f = AudioFeatures { energy: 0.45, brightness: 0.46, valence: 0.55, bpm: 95.0, danceability: 0.55, acousticness: 0.72 };
    } else if g.contains("folk") || g.contains("acoustic") || g.contains("indie") {
        f = AudioFeatures { energy: 0.42, brightness: 0.5, valence: 0.5, bpm: 100.0, danceability: 0.4, acousticness: 0.72 };
    } else if g.contains("k-pop") || g.contains("pop") {
        f = AudioFeatures { energy: 0.72, brightness: 0.65, valence: 0.7, bpm: 115.0, danceability: 0.75, acousticness: 0.25 };
    } else if g.contains("rock") {
        f = AudioFeatures { energy: 0.8, brightness: 0.56, valence: 0.5, bpm: 130.0, danceability: 0.55, acousticness: 0.16 };
    }
    if duration_secs > 420.0 {
        f.energy = (f.energy - 0.08).max(0.0);
        f.acousticness = (f.acousticness + 0.08).min(1.0);
    }
    f
}

/// Classify the mood key from audio features plus lightweight genre hints.
pub fn classify_mood(f: &AudioFeatures, genre: &str) -> &'static str {
    let e = f.energy;
    let v = f.valence;
    let b = f.brightness;
    let d = f.danceability;
    let a = f.acousticness;
    let t = f.bpm_norm();
    let mut scores: [(&'static str, f32); 6] = [
        ("energetic", 0.25 + 0.9 * (e - 0.5) + 0.6 * (t - 0.5) + 0.5 * (d - 0.5)),
        ("happy", 0.20 + 0.9 * (v - 0.5) + 0.5 * (e - 0.5) + 0.4 * (b - 0.5)),
        ("chill", 0.20 + 0.7 * (0.5 - e) + 0.5 * (v - 0.4) + 0.5 * (a - 0.5) + 0.4 * (0.5 - t)),
        ("melancholic", 0.25 + 0.9 * (0.5 - v) + 0.5 * (a - 0.5) + 0.5 * (0.5 - e)),
        ("intense", 0.15 + 1.1 * (e - 0.5) + 0.7 * (0.5 - v) + 0.4 * (0.5 - a) + 0.4 * (d - 0.5)),
        ("focused", 0.20 + 0.7 * (a - 0.5) + 0.6 * (0.5 - e) + 0.3 * (0.5 - b) + 0.3 * (0.5 - t)),
    ];
    let g = genre.to_lowercase();
    let bump = |scores: &mut [(&'static str, f32); 6], mood: &str, delta: f32| {
        if let Some(entry) = scores.iter_mut().find(|(m, _)| *m == mood) {
            entry.1 += delta;
        }
    };
    if g.contains("metal") || g.contains("hardcore") || g.contains("punk") {
        bump(&mut scores, "intense", 0.35);
    }
    if g.contains("rock") {
        bump(&mut scores, "energetic", 0.15);
        bump(&mut scores, "intense", 0.1);
    }
    if g.contains("ballad") || g.contains("sad") || g.contains("trot") || g.contains("emo") {
        bump(&mut scores, "melancholic", 0.35);
    }
    if g.contains("rap") || g.contains("hip-hop") || g.contains("hip hop") {
        bump(&mut scores, "energetic", 0.15);
        bump(&mut scores, "intense", 0.1);
    }
    if g.contains("edm") || g.contains("dance") || g.contains("house") || g.contains("techno") || g.contains("trance") {
        bump(&mut scores, "energetic", 0.25);
    }
    if g.contains("classical") || g.contains("ambient") || g.contains("piano") || g.contains("new age") || g.contains("lofi") || g.contains("lo-fi") {
        bump(&mut scores, "focused", 0.3);
    }
    if g.contains("jazz") || g.contains("r&b") || g.contains("rnb") || g.contains("soul") || g.contains("blues") {
        bump(&mut scores, "chill", 0.15);
    }
    if g.contains("pop") {
        bump(&mut scores, "happy", 0.15);
    }
    if g.contains("acoustic") || g.contains("folk") || g.contains("indie") {
        bump(&mut scores, "chill", 0.1);
    }
    scores
        .iter()
        .max_by(|x, y| x.1.partial_cmp(&y.1).unwrap_or(std::cmp::Ordering::Equal))
        .map(|(m, _)| *m)
        .unwrap_or("chill")
}

// ---------------------------------------------------------------------------
// Listening history
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct TrackListenStat {
    #[serde(default)]
    pub plays: u32,
    #[serde(default)]
    pub listened_secs: f64,
    #[serde(default)]
    pub skipped: u32,
    #[serde(default)]
    pub last_played_unix: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ListeningHistory {
    #[serde(default)]
    pub tracks: HashMap<String, TrackListenStat>,
    #[serde(default)]
    pub total_plays: u32,
    #[serde(default)]
    pub total_listened_secs: f64,
    #[serde(skip)]
    pub dirty: bool,
}

impl ListeningHistory {
    pub fn path() -> PathBuf {
        appdata_dir().join("listening_history.json")
    }

    pub fn load() -> Self {
        let mut h = std::fs::read_to_string(Self::path())
            .ok()
            .and_then(|s| serde_json::from_str::<ListeningHistory>(&s).ok())
            .unwrap_or_default();
        h.dirty = false;
        h
    }

    pub fn save_if_dirty(&mut self) {
        if !self.dirty {
            return;
        }
        if let Ok(json) = serde_json::to_string(self) {
            write_json_atomic(&Self::path(), &json);
            self.dirty = false;
        }
    }
}

/// Tracks the current playback listening session (time accumulation + play credit).
#[derive(Debug, Clone, Default)]
pub struct ListenSession {
    pub key: Option<String>,
    pub secs: f64,
    pub counted: bool,
}

// ---------------------------------------------------------------------------
// Taste profile, scoring & recommendations
// ---------------------------------------------------------------------------

fn split_artists(artist: &str) -> Vec<&str> {
    artist
        .split([',', '&'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn genre_tokens(genre: &str) -> Vec<&str> {
    genre
        .split([';', ',', '/', '|'])
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect()
}

fn normalize_map(mut m: HashMap<String, f32>) -> HashMap<String, f32> {
    let max = m.values().cloned().fold(0.0f32, f32::max);
    if max > 0.0 {
        for v in m.values_mut() {
            *v /= max;
        }
    }
    m
}

fn hash_unit(key: &str) -> f32 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for b in key.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    (h >> 40) as f32 / (1u64 << 24) as f32
}

fn effective_features(track: &Track, store: &AnalysisStore) -> (AudioFeatures, String) {
    if let Some(a) = store.valid_for(track) {
        (a.features, a.mood.clone())
    } else {
        let f = features_from_metadata(&track.genre, track.duration_secs);
        let mood = classify_mood(&f, &track.genre).to_string();
        (f, mood)
    }
}

pub fn track_mood(track: &Track, store: &AnalysisStore) -> String {
    effective_features(track, store).1
}

struct TasteProfile {
    artists: HashMap<String, f32>,
    genres: HashMap<String, f32>,
    moods: HashMap<String, f32>,
    centroid: AudioFeatures,
    has_signal: bool,
}

fn build_taste_profile(
    tracks: &[Track],
    store: &AnalysisStore,
    history: &ListeningHistory,
    liked: &HashSet<String>,
    now_unix: u64,
) -> TasteProfile {
    let mut artists_raw: HashMap<String, f32> = HashMap::new();
    let mut genres_raw: HashMap<String, f32> = HashMap::new();
    let mut moods_raw: HashMap<String, f32> = HashMap::new();
    let mut feat_sum = AudioFeatures {
        energy: 0.0,
        brightness: 0.0,
        valence: 0.0,
        bpm: 0.0,
        danceability: 0.0,
        acousticness: 0.0,
    };
    let mut total_w = 0.0f32;
    let mut has_signal = false;

    for t in tracks {
        let key = path_key(&t.path);
        let mut w = 0.0f32;
        if liked.contains(&key) {
            w += 2.0;
            has_signal = true;
        }
        if let Some(stat) = history.tracks.get(&key) {
            let dur = t.duration_secs.max(30.0);
            let frac = (stat.listened_secs / dur).clamp(0.0, 3.0) as f32;
            let days = now_unix.saturating_sub(stat.last_played_unix) as f32 / 86400.0;
            let recency = if stat.last_played_unix == 0 {
                1.0
            } else {
                0.5f32.powf(days / 45.0)
            };
            let total_ev = stat.plays + stat.skipped;
            let skip_factor = 1.0 - 0.5 * (stat.skipped as f32 / total_ev.max(1) as f32);
            let play_w = (stat.plays as f32 * 0.8 + frac * 1.2) * recency * skip_factor;
            if play_w > 0.0 {
                w += play_w;
                has_signal = true;
            }
        }
        if w <= 0.0 {
            continue;
        }
        for a in split_artists(&t.artist) {
            *artists_raw.entry(a.to_lowercase()).or_default() += w;
        }
        for g in genre_tokens(&t.genre) {
            *genres_raw.entry(g.to_lowercase()).or_default() += w;
        }
        let (feat, mood) = effective_features(t, store);
        *moods_raw.entry(mood).or_default() += w;
        feat_sum.add_scaled(&feat, w);
        total_w += w;
    }

    let centroid = if total_w > 0.0 {
        feat_sum.scaled(1.0 / total_w)
    } else {
        AudioFeatures::default()
    };
    TasteProfile {
        artists: normalize_map(artists_raw),
        genres: normalize_map(genres_raw),
        moods: normalize_map(moods_raw),
        centroid,
        has_signal,
    }
}

fn similarity(a: &AudioFeatures, b: &AudioFeatures) -> f32 {
    let d2 = (a.energy - b.energy).powi(2) * 1.3
        + (a.brightness - b.brightness).powi(2) * 0.7
        + (a.valence - b.valence).powi(2) * 0.9
        + (a.bpm_norm() - b.bpm_norm()).powi(2) * 0.6
        + (a.danceability - b.danceability).powi(2) * 0.5
        + (a.acousticness - b.acousticness).powi(2) * 0.6;
    (-d2 * 1.8).exp()
}

#[derive(Clone, Debug)]
pub enum RecReason {
    Liked,
    Artist(String),
    Genre(String),
    Mood(String),
    Similar,
    New,
}

#[derive(Clone)]
pub struct Recommendation {
    pub track_idx: usize,
    pub reason: RecReason,
    pub mood: String,
}

struct Scored {
    track_idx: usize,
    mood: String,
    score: f32,
    reason: RecReason,
}

fn score_candidate(
    track_idx: usize,
    track: &Track,
    features: &AudioFeatures,
    mood: &str,
    profile: &TasteProfile,
    stat: Option<&TrackListenStat>,
    liked: bool,
    now_unix: u64,
) -> Scored {
    let key = path_key(&track.path);
    let jitter = hash_unit(&key);

    let mut artist_w = 0.0f32;
    let mut artist_disp = String::new();
    for a in split_artists(&track.artist) {
        if artist_disp.is_empty() {
            artist_disp = a.to_string();
        }
        let v = profile.artists.get(&a.to_lowercase()).copied().unwrap_or(0.0);
        if v > artist_w {
            artist_w = v;
            artist_disp = a.to_string();
        }
    }
    let genres = genre_tokens(&track.genre);
    let mut genre_w = 0.0f32;
    let mut genre_disp = genres.first().map(|s| s.to_string()).unwrap_or_default();
    for g in &genres {
        let v = profile.genres.get(&g.to_lowercase()).copied().unwrap_or(0.0);
        if v > genre_w {
            genre_w = v;
            genre_disp = g.to_string();
        }
    }
    let mood_w = profile.moods.get(mood).copied().unwrap_or(0.0);
    let sim = similarity(features, &profile.centroid);

    let unplayed = stat.map_or(true, |s| s.plays == 0 && s.listened_secs < 5.0);
    let recent_pen = stat.map_or(0.0, |s| {
        if s.last_played_unix == 0 {
            return 0.0;
        }
        let days = now_unix.saturating_sub(s.last_played_unix) as f32 / 86400.0;
        (-days / 1.8).exp()
    });
    let skip_pen = stat.map_or(0.0, |s| {
        let total = s.plays + s.skipped;
        if total == 0 {
            0.0
        } else {
            s.skipped as f32 / total as f32 * 0.12
        }
    });
    let liked_bonus = if liked { 0.05 } else { 0.0 };

    let (score, reason) = if profile.has_signal {
        let c_sim = 0.26 * sim;
        let c_artist = 0.28 * artist_w;
        let c_mood = 0.20 * mood_w;
        let c_genre = 0.16 * genre_w;
        let fresh = if unplayed { 0.06 } else { 0.02 };
        let score = c_sim + c_artist + c_mood + c_genre + fresh + liked_bonus
            - 0.38 * recent_pen
            - skip_pen
            + 0.015 * jitter;
        let mut best = (c_sim, RecReason::Similar);
        if c_artist > best.0 {
            best = (c_artist, RecReason::Artist(artist_disp));
        }
        if c_genre > best.0 && !genre_disp.is_empty() {
            best = (c_genre, RecReason::Genre(genre_disp));
        }
        if c_mood > best.0 {
            best = (c_mood, RecReason::Mood(mood.to_string()));
        }
        let reason = if liked && best.0 < 0.10 {
            RecReason::Liked
        } else {
            best.1
        };
        (score, reason)
    } else {
        let score = 0.5 + liked_bonus
            + if unplayed { 0.04 } else { 0.0 }
            - 0.38 * recent_pen
            - skip_pen
            + 0.08 * jitter;
        let reason = if liked { RecReason::Liked } else { RecReason::New };
        (score, reason)
    };

    Scored {
        track_idx,
        mood: mood.to_string(),
        score,
        reason,
    }
}

fn select_diverse(mut scored: Vec<Scored>, tracks: &[Track], limit: usize) -> Vec<Recommendation> {
    let mut picked = Vec::with_capacity(limit.min(scored.len()));
    let mut keys: Vec<(String, String)> = scored
        .iter()
        .map(|s| {
            let t = &tracks[s.track_idx];
            (
                t.artist.trim().to_lowercase(),
                t.album.trim().to_lowercase(),
            )
        })
        .collect();
    let mut artist_used: HashMap<String, u32> = HashMap::new();
    let mut album_used: HashMap<String, u32> = HashMap::new();
    while picked.len() < limit && !scored.is_empty() {
        let mut best_i = 0usize;
        let mut best_eff = f32::NEG_INFINITY;
        for (i, s) in scored.iter().enumerate() {
            let (a, alb) = &keys[i];
            let pen = 0.14 * artist_used.get(a).copied().unwrap_or(0) as f32
                + 0.05 * album_used.get(alb).copied().unwrap_or(0) as f32;
            let eff = s.score - pen;
            if eff > best_eff {
                best_eff = eff;
                best_i = i;
            }
        }
        let s = scored.swap_remove(best_i);
        let key = keys.swap_remove(best_i);
        *artist_used.entry(key.0).or_default() += 1;
        *album_used.entry(key.1).or_default() += 1;
        picked.push(Recommendation {
            track_idx: s.track_idx,
            reason: s.reason,
            mood: s.mood,
        });
    }
    picked
}

#[derive(Clone)]
pub struct StatEntry {
    pub label: String,
    pub fraction: f32,
    pub seconds: f64,
    pub count: usize,
}

#[derive(Clone)]
pub struct PlaylistCard {
    pub idx: usize,
    pub name: String,
    pub count: usize,
    pub art: Option<PathBuf>,
}

#[derive(Clone, Default)]
pub struct HomeData {
    pub recs: Vec<Recommendation>,
    pub recent: Vec<usize>,
    pub top_artists: Vec<StatEntry>,
    pub top_genres: Vec<StatEntry>,
    pub moods: Vec<StatEntry>,
    pub mood_top: Vec<(String, usize, usize)>,
    pub playlists: Vec<PlaylistCard>,
    pub listened_secs: f64,
    pub plays: u32,
    pub artist_count: usize,
    pub analyzed: usize,
    pub total: usize,
    pub has_signal: bool,
    pub centroid: AudioFeatures,
}

pub fn build_home_data(
    tracks: &[Track],
    playlists: &[Playlist],
    store: &AnalysisStore,
    history: &ListeningHistory,
    liked_paths: &[PathBuf],
    limit: usize,
    now_unix: u64,
) -> HomeData {
    let index_by_key: HashMap<String, usize> = tracks
        .iter()
        .enumerate()
        .map(|(i, t)| (path_key(&t.path), i))
        .collect();
    let liked_set: HashSet<String> = liked_paths.iter().map(|p| path_key(p)).collect();
    let profile = build_taste_profile(tracks, store, history, &liked_set, now_unix);

    let mut scored: Vec<Scored> = Vec::with_capacity(tracks.len());
    let mut analyzed = 0usize;
    for (i, t) in tracks.iter().enumerate() {
        if store.valid_for(t).is_some() {
            analyzed += 1;
        }
        let key = path_key(&t.path);
        let (feat, mood) = effective_features(t, store);
        let stat = history.tracks.get(&key);
        let liked = liked_set.contains(&key);
        scored.push(score_candidate(i, t, &feat, &mood, &profile, stat, liked, now_unix));
    }

    // Representative top track for each mood mix
    let mut mood_top: Vec<(String, usize, usize)> = Vec::new();
    for m in MOODS {
        let mut best: Option<(usize, f32)> = None;
        let mut count = 0usize;
        for s in &scored {
            if s.mood == m {
                count += 1;
                if best.map_or(true, |(_, b)| s.score > b) {
                    best = Some((s.track_idx, s.score));
                }
            }
        }
        if let Some((idx, _)) = best {
            mood_top.push((m.to_string(), idx, count));
        }
    }
    mood_top.sort_by(|a, b| b.2.cmp(&a.2));

    let recs = select_diverse(scored, tracks, limit);

    // Recently played
    let mut recent_pairs: Vec<(u64, usize)> = Vec::new();
    for (key, stat) in &history.tracks {
        if stat.last_played_unix == 0 {
            continue;
        }
        if let Some(&idx) = index_by_key.get(key) {
            recent_pairs.push((stat.last_played_unix, idx));
        }
    }
    recent_pairs.sort_by(|a, b| b.0.cmp(&a.0));
    recent_pairs.truncate(12);
    let recent: Vec<usize> = recent_pairs.into_iter().map(|(_, i)| i).collect();

    // Listening stats
    let mut artist_secs: HashMap<String, f64> = HashMap::new();
    let mut artist_names: HashMap<String, String> = HashMap::new();
    let mut genre_secs: HashMap<String, f64> = HashMap::new();
    let mut genre_names: HashMap<String, String> = HashMap::new();
    let mut mood_weight: HashMap<String, f64> = HashMap::new();
    let mut mood_count: HashMap<String, usize> = HashMap::new();
    let mut unique_artists: HashSet<String> = HashSet::new();

    for (key, stat) in &history.tracks {
        let Some(&idx) = index_by_key.get(key) else {
            continue;
        };
        let t = &tracks[idx];
        let w = if stat.listened_secs > 0.5 {
            stat.listened_secs
        } else {
            stat.plays as f64 * 15.0
        };
        if w <= 0.0 {
            continue;
        }
        for a in split_artists(&t.artist) {
            let k = a.to_lowercase();
            unique_artists.insert(k.clone());
            artist_names.entry(k.clone()).or_insert_with(|| a.to_string());
            *artist_secs.entry(k).or_default() += w;
        }
        for g in genre_tokens(&t.genre) {
            let k = g.to_lowercase();
            genre_names.entry(k.clone()).or_insert_with(|| g.to_string());
            *genre_secs.entry(k).or_default() += w;
        }
        let (_, mood) = effective_features(t, store);
        *mood_weight.entry(mood.clone()).or_default() += w;
        *mood_count.entry(mood).or_default() += 1;
    }

    let top_artists = {
        let mut v: Vec<(String, f64)> = artist_secs.into_iter().collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let max = v.first().map(|x| x.1).unwrap_or(1.0).max(1e-6);
        v.truncate(5);
        v.into_iter()
            .map(|(k, secs)| StatEntry {
                label: artist_names.remove(&k).unwrap_or_else(|| k.clone()),
                fraction: (secs / max) as f32,
                seconds: secs,
                count: 0,
            })
            .collect()
    };
    let top_genres = {
        let mut v: Vec<(String, f64)> = genre_secs.into_iter().collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        let max = v.first().map(|x| x.1).unwrap_or(1.0).max(1e-6);
        v.truncate(5);
        v.into_iter()
            .map(|(k, secs)| StatEntry {
                label: genre_names.remove(&k).unwrap_or_else(|| k.clone()),
                fraction: (secs / max) as f32,
                seconds: secs,
                count: 0,
            })
            .collect()
    };
    let moods = {
        let total: f64 = mood_weight.values().sum::<f64>().max(1e-6);
        let mut v: Vec<(String, f64, usize)> = mood_weight
            .into_iter()
            .map(|(k, w)| {
                let c = mood_count.get(&k).copied().unwrap_or(0);
                (k, w, c)
            })
            .collect();
        v.sort_by(|a, b| b.1.partial_cmp(&a.1).unwrap_or(std::cmp::Ordering::Equal));
        v.into_iter()
            .map(|(k, w, c)| StatEntry {
                label: k,
                fraction: (w / total) as f32,
                seconds: w,
                count: c,
            })
            .collect()
    };

    let playlist_cards: Vec<PlaylistCard> = playlists
        .iter()
        .enumerate()
        .map(|(idx, pl)| {
            let art = pl.tracks.first().and_then(|p| {
                let k = path_key(p);
                index_by_key.get(&k).map(|&i| tracks[i].path.clone())
            });
            PlaylistCard {
                idx,
                name: pl.name.clone(),
                count: pl.tracks.len(),
                art,
            }
        })
        .collect();

    HomeData {
        recs,
        recent,
        top_artists,
        top_genres,
        moods,
        mood_top,
        playlists: playlist_cards,
        listened_secs: history.total_listened_secs,
        plays: history.total_plays,
        artist_count: unique_artists.len(),
        analyzed,
        total: tracks.len(),
        has_signal: profile.has_signal,
        centroid: profile.centroid,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sine_signal(freq: f32, sr: f32, secs: f32, amp: f32) -> Vec<f32> {
        let n = (sr * secs) as usize;
        (0..n)
            .map(|i| amp * (2.0 * PI * freq * i as f32 / sr).sin())
            .collect()
    }

    #[test]
    fn fft_detects_sine_peak() {
        let sr = 11025.0f32;
        let freq = 1000.0f32;
        let mut re: Vec<f32> = (0..1024)
            .map(|i| (2.0 * PI * freq * i as f32 / sr).sin())
            .collect();
        let mut im = vec![0.0f32; 1024];
        fft(&mut re, &mut im);
        let mut best = 0usize;
        let mut best_mag = 0.0f32;
        for k in 1..512 {
            let m = re[k].hypot(im[k]);
            if m > best_mag {
                best_mag = m;
                best = k;
            }
        }
        let peak_hz = best as f32 * sr / 1024.0;
        assert!((peak_hz - freq).abs() < 25.0, "peak {peak_hz} Hz");
    }

    #[test]
    fn tempo_detection_finds_click_track() {
        let sr = 11025.0f32;
        let secs = 16.0f32;
        let n = (sr * secs) as usize;
        let beat_len = (sr * 0.5) as usize; // 120 BPM
        let mut samples: Vec<f32> = (0..n)
            .map(|i| 0.12 * (2.0 * PI * 110.0 * i as f32 / sr).sin())
            .collect();
        let mut start = 0usize;
        while start < n {
            for k in 0..2000.min(n - start) {
                let decay = (-(k as f32) / 300.0).exp();
                samples[start + k] += decay * (2.0 * PI * 900.0 * k as f32 / sr).sin();
            }
            start += beat_len;
        }
        let f = analyze_samples(&samples, sr);
        assert!((f.bpm - 120.0).abs() < 18.0, "bpm {}", f.bpm);
        assert!(f.energy > 0.45, "energy {}", f.energy);
        assert!(f.danceability > 0.3, "dance {}", f.danceability);
    }

    #[test]
    fn quiet_slow_signal_is_low_energy_and_acoustic() {
        let sr = 11025.0f32;
        let sig = sine_signal(180.0, sr, 8.0, 0.03);
        let f = analyze_samples(&sig, sr);
        assert!(f.energy < 0.4, "energy {}", f.energy);
        assert!(f.acousticness > 0.5, "acoustic {}", f.acousticness);
    }

    #[test]
    fn mood_classification_matches_presets() {
        let energetic = AudioFeatures {
            energy: 0.88,
            brightness: 0.7,
            valence: 0.65,
            bpm: 145.0,
            danceability: 0.85,
            acousticness: 0.15,
        };
        assert_eq!(classify_mood(&energetic, ""), "energetic");

        let intense = AudioFeatures {
            energy: 0.9,
            brightness: 0.55,
            valence: 0.25,
            bpm: 160.0,
            danceability: 0.6,
            acousticness: 0.1,
        };
        assert_eq!(classify_mood(&intense, ""), "intense");

        let sad = AudioFeatures {
            energy: 0.25,
            brightness: 0.35,
            valence: 0.18,
            bpm: 70.0,
            danceability: 0.2,
            acousticness: 0.85,
        };
        let m = classify_mood(&sad, "");
        assert!(m == "melancholic" || m == "focused", "mood {m}");

        let ambient = AudioFeatures {
            energy: 0.25,
            brightness: 0.35,
            valence: 0.5,
            bpm: 80.0,
            danceability: 0.2,
            acousticness: 0.85,
        };
        assert_eq!(classify_mood(&ambient, "classical"), "focused");
    }

    fn test_track(title: &str, artist: &str, album: &str, genre: &str) -> Track {
        Track {
            path: PathBuf::from(format!("C:\\Music\\{artist}\\{title}.mp3")),
            format: "MP3".to_string(),
            file_size_bytes: 1000,
            modified_secs: 1,
            title: title.to_string(),
            artist: artist.to_string(),
            album: album.to_string(),
            album_artist: String::new(),
            genre: genre.to_string(),
            year: None,
            track_number: None,
            disc_number: None,
            composer: String::new(),
            comment: String::new(),
            embedded_lyrics: None,
            has_sidecar_subtitle: false,
            replaygain_gain_db: None,
            duration_secs: 180.0,
            bitrate_kbps: None,
            sample_rate_hz: None,
            bit_depth: None,
            channels: None,
            all_tags: Vec::new(),
            searchable_lyrics: String::new(),
            search_blob: String::new(),
        }
    }

    fn insert_analysis(store: &mut AnalysisStore, track: &Track, features: AudioFeatures, mood: &str) {
        store.insert(
            path_key(&track.path),
            TrackAnalysis {
                version: ANALYSIS_VERSION,
                modified_secs: track.modified_secs,
                file_size_bytes: track.file_size_bytes,
                features,
                mood: mood.to_string(),
            },
        );
    }

    #[test]
    fn recommendations_follow_taste_profile() {
        let rock = AudioFeatures {
            energy: 0.88,
            brightness: 0.58,
            valence: 0.4,
            bpm: 140.0,
            danceability: 0.6,
            acousticness: 0.15,
        };
        let calm = AudioFeatures {
            energy: 0.25,
            brightness: 0.4,
            valence: 0.5,
            bpm: 80.0,
            danceability: 0.2,
            acousticness: 0.85,
        };
        let tracks = vec![
            test_track("A", "Alpha", "First", "Rock"),
            test_track("B", "Alpha", "Second", "Rock"),
            test_track("C", "Beta", "Calm", "Classical"),
        ];
        let mut store = AnalysisStore::default();
        insert_analysis(&mut store, &tracks[0], rock, "energetic");
        insert_analysis(&mut store, &tracks[1], rock, "energetic");
        insert_analysis(&mut store, &tracks[2], calm, "focused");

        let mut history = ListeningHistory::default();
        history.total_listened_secs = 400.0;
        history.total_plays = 5;
        history.tracks.insert(
            path_key(&tracks[0].path),
            TrackListenStat {
                plays: 5,
                listened_secs: 400.0,
                skipped: 0,
                last_played_unix: now_unix().saturating_sub(3600),
            },
        );
        let liked = vec![tracks[0].path.clone()];
        let data = build_home_data(&tracks, &[], &store, &history, &liked, 3, now_unix());

        assert!(data.has_signal);
        assert_eq!(data.recs.len(), 3);
        assert_eq!(data.recs[0].track_idx, 1, "expected same-artist rock track first");
        assert_eq!(
            data.recs.last().unwrap().track_idx,
            2,
            "unrelated calm track should rank below taste matches"
        );
        assert!(matches!(data.recs[0].reason, RecReason::Artist(_)));
        assert_eq!(data.analyzed, 3);
        assert!(data.moods.iter().any(|m| m.label == "energetic"));
        assert!(data.mood_top.iter().any(|(m, _, c)| m == "energetic" && *c == 2));
    }

    #[test]
    fn analysis_store_json_roundtrip() {
        let track = test_track("A", "Alpha", "First", "Rock");
        let feats = AudioFeatures {
            energy: 0.8,
            brightness: 0.6,
            valence: 0.5,
            bpm: 128.0,
            danceability: 0.7,
            acousticness: 0.2,
        };
        let mut store = AnalysisStore::default();
        insert_analysis(&mut store, &track, feats, "energetic");
        let json = store.to_json().expect("serialize");
        let loaded = AnalysisStore::from_json(&json);
        assert_eq!(loaded.by_key.len(), 1);
        let a = loaded.valid_for(&track).expect("valid cached analysis");
        assert_eq!(a.mood, "energetic");
    }

    #[test]
    fn empty_history_falls_back_gracefully() {
        let tracks = vec![test_track("A", "Alpha", "First", "Pop")];
        let store = AnalysisStore::default();
        let history = ListeningHistory::default();
        let data = build_home_data(&tracks, &[], &store, &history, &[], 5, now_unix());
        assert!(!data.has_signal);
        assert_eq!(data.recs.len(), 1);
        assert!(matches!(data.recs[0].reason, RecReason::New));
    }
}
