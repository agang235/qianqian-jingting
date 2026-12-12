//! 10-band graphic equalizer: peaking biquad filters plus a preamp stage.
//!
//! The filters run on the audio thread, right behind the decoder, so the
//! spectrum analyser shows exactly what the speakers get.
//!
//! Settings live in an [`EqShared`] handle that the UI writes to and the
//! audio thread reads from. A generation counter lets the audio thread notice
//! a change without re-reading the whole configuration on every sample.

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use rodio::source::SeekError;
use rodio::Source;

/// Number of bands (31 Hz … 16 kHz, one octave apart).
pub const EQ_BANDS: usize = 10;

/// Centre frequency of every band, in Hz.
pub const EQ_FREQS: [f32; EQ_BANDS] = [
    31.0, 62.0, 125.0, 250.0, 500.0, 1000.0, 2000.0, 4000.0, 8000.0, 16000.0,
];

/// Bandwidth of the peaking filters. Octave-spaced bands want Q ≈ 1.41: wide
/// enough that neighbouring bands blend smoothly, narrow enough that the
/// sliders still read as ten separate controls.
pub const EQ_Q: f32 = 1.4142;

/// Maximum boost/cut in dB, per band and for the preamp.
pub const EQ_MAX_DB: f32 = 12.0;

/// Equalizer settings.
///
/// `bands` holds the per-band gain in dB, `preamp` the overall gain applied
/// before the filters (the usual way to leave headroom for a boost-heavy
/// curve).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqConfig {
    pub enabled: bool,
    pub bands: [f32; EQ_BANDS],
    pub preamp: f32,
}

impl Default for EqConfig {
    fn default() -> Self {
        Self {
            enabled: false,
            bands: [0.0; EQ_BANDS],
            preamp: 0.0,
        }
    }
}

impl EqConfig {
    /// Clamp every gain into ±[`EQ_MAX_DB`].
    pub fn clamped(&self) -> EqConfig {
        let mut c = *self;
        c.preamp = c.preamp.clamp(-EQ_MAX_DB, EQ_MAX_DB);
        for b in c.bands.iter_mut() {
            *b = b.clamp(-EQ_MAX_DB, EQ_MAX_DB);
        }
        c
    }

    /// True when the curve is flat — nothing for the audio thread to do.
    pub fn is_flat(&self) -> bool {
        self.preamp.abs() < 0.01 && self.bands.iter().all(|b| b.abs() < 0.01)
    }
}

/// Thread-safe holder for the equalizer settings.
///
/// The UI writes here, the audio thread reads here. The generation counter is
/// a plain atomic so the hot path never touches the mutex unless the settings
/// actually changed.
#[derive(Debug)]
pub struct EqShared {
    config: Mutex<EqConfig>,
    generation: AtomicU64,
}

impl EqShared {
    pub fn new(config: EqConfig) -> Self {
        Self {
            config: Mutex::new(config.clamped()),
            generation: AtomicU64::new(1),
        }
    }

    /// Current settings (a copy — cheap: eleven floats).
    pub fn config(&self) -> EqConfig {
        self.config.lock().map(|c| *c).unwrap_or_default()
    }

    /// Replace the settings and bump the generation so the audio thread
    /// reloads its filter bank.
    pub fn set(&self, config: EqConfig) {
        if let Ok(mut c) = self.config.lock() {
            *c = config.clamped();
            self.generation.fetch_add(1, Ordering::Release);
        }
    }

    fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }
}

/// A single biquad section (transposed direct form II).
#[derive(Clone, Copy, Debug)]
pub struct Biquad {
    b0: f32,
    b1: f32,
    b2: f32,
    a1: f32,
    a2: f32,
}

impl Biquad {
    /// A pass-through section (all samples unchanged).
    pub const fn identity() -> Self {
        Self {
            b0: 1.0,
            b1: 0.0,
            b2: 0.0,
            a1: 0.0,
            a2: 0.0,
        }
    }

    /// Peaking (bell) section: boosts or cuts around `f0` by `gain_db`.
    ///
    /// Cookbook coefficients from Robert Bristow-Johnson, normalised by `a0`.
    pub fn peaking(f0: f32, q: f32, gain_db: f32, sample_rate: f32) -> Self {
        let a = 10f32.powf(gain_db / 40.0);
        let w0 = 2.0 * std::f32::consts::PI * f0 / sample_rate;
        let cos_w0 = w0.cos();
        let alpha = w0.sin() / (2.0 * q);
        let a0 = 1.0 + alpha / a;
        let b0 = 1.0 + alpha * a;
        let b1 = -2.0 * cos_w0;
        let b2 = 1.0 - alpha * a;
        let a1 = -2.0 * cos_w0;
        let a2 = 1.0 - alpha / a;
        Self {
            b0: b0 / a0,
            b1: b1 / a0,
            b2: b2 / a0,
            a1: a1 / a0,
            a2: a2 / a0,
        }
    }

    /// Filter one sample, updating the delay line in place.
    pub fn process(&self, x: f32, st: &mut BiquadState) -> f32 {
        let y = self.b0 * x + self.b1 * st.x1 + self.b2 * st.x2 - self.a1 * st.y1 - self.a2 * st.y2;
        st.x2 = st.x1;
        st.x1 = x;
        st.y2 = st.y1;
        st.y1 = y;
        y
    }
}

/// Per-channel delay line of a biquad section.
#[derive(Clone, Copy, Debug, Default)]
pub struct BiquadState {
    x1: f32,
    x2: f32,
    y1: f32,
    y2: f32,
}

/// The filter bank of one track, plus its per-channel delay lines.
pub struct EqProcessor {
    shared: Arc<EqShared>,
    applied: u64,
    filters: [Biquad; EQ_BANDS],
    /// `[band][channel]` delay lines.
    state: Vec<Vec<BiquadState>>,
    preamp_gain: f32,
    enabled: bool,
    channels: usize,
    sample_rate: u32,
}

impl EqProcessor {
    pub fn new(shared: Arc<EqShared>, sample_rate: u32, channels: u16) -> Self {
        let channels = channels.max(1) as usize;
        let mut p = Self {
            shared,
            applied: 0,
            filters: [Biquad::identity(); EQ_BANDS],
            state: vec![vec![BiquadState::default(); channels]; EQ_BANDS],
            preamp_gain: 1.0,
            enabled: false,
            channels,
            sample_rate,
        };
        p.reload();
        p
    }

    /// Re-read the shared configuration when the UI changed it.
    fn reload(&mut self) {
        let gen = self.shared.generation();
        if gen == self.applied {
            return;
        }
        self.applied = gen;
        let cfg = self.shared.config();
        self.enabled = cfg.enabled && !(cfg.is_flat());
        self.preamp_gain = 10f32.powf(cfg.preamp / 20.0);
        let sr = self.sample_rate.max(8000) as f32;
        for i in 0..EQ_BANDS {
            let g = cfg.bands[i];
            self.filters[i] = if g.abs() < 0.05 {
                Biquad::identity()
            } else {
                Biquad::peaking(EQ_FREQS[i], EQ_Q, g, sr)
            };
        }
        // New coefficients invalidate the old history — start from silence.
        for band in self.state.iter_mut() {
            for s in band.iter_mut() {
                *s = BiquadState::default();
            }
        }
    }

    /// Filter one sample of channel `ch`.
    pub fn process(&mut self, x: f32, ch: usize) -> f32 {
        self.reload();
        if !self.enabled {
            return x;
        }
        let ch = ch.min(self.channels.saturating_sub(1));
        let mut y = x * self.preamp_gain;
        for (i, f) in self.filters.iter().enumerate() {
            y = f.process(y, &mut self.state[i][ch]);
        }
        y
    }
}

/// Wraps a decoder so every sample passes through the equalizer.
pub struct EqSource<S> {
    inner: S,
    proc: EqProcessor,
    channels: usize,
    next_channel: usize,
}

impl<S> EqSource<S>
where
    S: Source<Item = f32>,
{
    pub fn new(inner: S, shared: Arc<EqShared>) -> Self {
        let channels = inner.channels().max(1) as usize;
        let sample_rate = inner.sample_rate();
        Self {
            inner,
            proc: EqProcessor::new(shared, sample_rate, channels as u16),
            channels,
            next_channel: 0,
        }
    }
}

impl<S> Iterator for EqSource<S>
where
    S: Source<Item = f32>,
{
    type Item = f32;

    fn next(&mut self) -> Option<f32> {
        let s = self.inner.next()?;
        let ch = self.next_channel;
        self.next_channel = (ch + 1) % self.channels;
        Some(self.proc.process(s, ch))
    }
}

impl<S> Source for EqSource<S>
where
    S: Source<Item = f32>,
{
    fn current_frame_len(&self) -> Option<usize> {
        self.inner.current_frame_len()
    }
    fn channels(&self) -> u16 {
        self.inner.channels()
    }
    fn sample_rate(&self) -> u32 {
        self.inner.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.inner.total_duration()
    }
    // Forward the seek so rodio's `Sink::try_seek` reaches the decoder
    // instead of failing with "not supported".
    fn try_seek(&mut self, to: Duration) -> Result<(), SeekError> {
        self.inner.try_seek(to)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Peak magnitude of a sinusoid at `freq` through the filter bank.
    fn gain_at(cfg: &EqConfig, freq: f32, sr: f32) -> f32 {
        let shared = Arc::new(EqShared::new(*cfg));
        let mut proc = EqProcessor::new(shared, sr as u32, 1);
        let n = 4096;
        let mut peak = 0.0f32;
        for i in 0..n {
            let t = i as f32 / sr;
            let x = (2.0 * std::f32::consts::PI * freq * t).sin();
            let y = proc.process(x, 0);
            if i > 512 {
                peak = peak.max(y.abs());
            }
        }
        peak
    }

    #[test]
    fn flat_curve_leaves_signal_untouched() {
        let cfg = EqConfig::default();
        let g = gain_at(&cfg, 1000.0, 44100.0);
        assert!((g - 1.0).abs() < 0.05, "flat EQ changed the signal: {g}");
    }

    #[test]
    fn boost_raises_the_band_and_leaves_others_alone() {
        let mut cfg = EqConfig::default();
        cfg.enabled = true;
        cfg.bands[5] = 6.0; // the 1 kHz band
        let boosted = gain_at(&cfg, 1000.0, 44100.0);
        assert!(boosted > 1.5, "1 kHz was not boosted: {boosted}");
        let other = gain_at(&cfg, 63.0, 44100.0);
        assert!(
            (other - 1.0).abs() < 0.35,
            "63 Hz should be nearly untouched: {other}"
        );
    }

    #[test]
    fn cut_lowers_the_band() {
        let mut cfg = EqConfig::default();
        cfg.enabled = true;
        cfg.bands[5] = -12.0;
        let g = gain_at(&cfg, 1000.0, 44100.0);
        assert!(g < 0.4, "1 kHz was not cut: {g}");
    }

    #[test]
    fn preamp_scales_the_output() {
        let mut cfg = EqConfig::default();
        cfg.enabled = true;
        cfg.preamp = 6.0;
        let g = gain_at(&cfg, 1000.0, 44100.0);
        // +6 dB ≈ 1.995 linear.
        assert!((g - 1.995).abs() < 0.15, "preamp gain off: {g}");
    }

    #[test]
    fn disabled_eq_is_bit_transparent() {
        let mut cfg = EqConfig::default();
        cfg.enabled = false;
        cfg.bands[5] = 12.0;
        let g = gain_at(&cfg, 1000.0, 44100.0);
        assert!((g - 1.0).abs() < 0.05, "disabled EQ changed the signal: {g}");
    }

    #[test]
    fn config_is_clamped_to_the_gain_limit() {
        let mut cfg = EqConfig::default();
        cfg.bands[0] = 40.0;
        cfg.preamp = -30.0;
        let c = cfg.clamped();
        assert_eq!(c.bands[0], EQ_MAX_DB);
        assert_eq!(c.preamp, -EQ_MAX_DB);
    }

    #[test]
    fn shared_config_round_trips() {
        let shared = EqShared::new(EqConfig::default());
        let mut cfg = shared.config();
        cfg.enabled = true;
        cfg.bands[3] = 4.5;
        shared.set(cfg);
        let got = shared.config();
        assert!(got.enabled);
        assert_eq!(got.bands[3], 4.5);
    }
}
