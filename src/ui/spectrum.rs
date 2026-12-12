//! The FFT visualiser: bar styles, peak hold and floating embers.

use eframe::egui;
use egui::{Color32, Rect};

use rustfft::{num_complex::Complex, FftPlanner};

use crate::app::PlayerApp;
use crate::ui::theme::{lerp_color, rainbow, SPECTRUM_BARS};


#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum SpectrumStyle {
    Bars,
    Wave,
    Fill,
    Dots,
    /// cava `mirror = 1`: bars grow from the vertical centre in both
    /// directions.
    Mirror,
    /// Winamp-classic bars with a slowly falling peak-hold cap.
    Peaks,
    /// cavibe "blocks": LED-segment stacked blocks.
    Blocks,
    /// cavibe / Winamp oscilloscope: the raw waveform, not FFT.
    Scope,
    /// cava "fire" palette: bars in a red→orange→yellow flame gradient.
    Fire,
    /// Neon glow: cyan→magenta bars with a multi-pass outer glow.
    Neon,
    /// cavibe "radial": spectrum spokes around a centre circle.
    Radial,
    /// Embers floating up from the bar tops.
    Particles,
}


impl SpectrumStyle {
    pub fn label(self) -> &'static str {
        match self {
            SpectrumStyle::Bars => "柱状",
            SpectrumStyle::Wave => "波形",
            SpectrumStyle::Fill => "填充",
            SpectrumStyle::Dots => "点阵",
            SpectrumStyle::Mirror => "镜像",
            SpectrumStyle::Peaks => "峰值",
            SpectrumStyle::Blocks => "块状",
            SpectrumStyle::Scope => "示波器",
            SpectrumStyle::Fire => "火焰",
            SpectrumStyle::Neon => "霓虹",
            SpectrumStyle::Radial => "径向",
            SpectrumStyle::Particles => "粒子",
        }
    }

    pub fn from_label(label: &str) -> Option<Self> {
        SPECTRUM_STYLES.iter().copied().find(|s| s.label() == label)
    }
}

pub const SPECTRUM_STYLES: [SpectrumStyle; 12] = [
    SpectrumStyle::Bars,
    SpectrumStyle::Wave,
    SpectrumStyle::Fill,
    SpectrumStyle::Dots,
    SpectrumStyle::Mirror,
    SpectrumStyle::Peaks,
    SpectrumStyle::Blocks,
    SpectrumStyle::Scope,
    SpectrumStyle::Fire,
    SpectrumStyle::Neon,
    SpectrumStyle::Radial,
    SpectrumStyle::Particles,
];


#[derive(Clone, Copy)]
pub struct SpecParticle {
    x: f32,
    y: f32,
    vx: f32,
    vy: f32,
    /// Remaining life, 1.0 → 0.0 (drives both alpha and size).
    life: f32,
    hue: f32,
}


/// Windowed FFT → log-spaced bar magnitudes (0..1).
pub fn compute_spectrum(samples: &[f32], sample_rate: u32, bars: usize) -> Vec<f32> {
    let n = 1024usize;
    let mut out = vec![0.0f32; bars];
    if samples.len() < n {
        return out;
    }
    let start = samples.len() - n;
    let mut buf: Vec<Complex<f32>> = samples[start..]
        .iter()
        .enumerate()
        .map(|(i, s)| {
            let w = 0.5 - 0.5 * (std::f32::consts::TAU * i as f32 / n as f32).cos();
            Complex::new(*s * w, 0.0)
        })
        .collect();
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(n);
    fft.process(&mut buf);
    let half = n / 2;
    let f_lo = 40.0f32;
    let f_hi = 16000.0f32;
    let ratio = f_hi / f_lo;
    for b in 0..bars {
        let f0 = f_lo * ratio.powf(b as f32 / bars as f32);
        let f1 = f_lo * ratio.powf((b + 1) as f32 / bars as f32);
        let i0 = (((f0 / sample_rate as f32) * n as f32) as usize).min(half.saturating_sub(1));
        let i1 = ((((f1 / sample_rate as f32) * n as f32).ceil()) as usize)
            .max(i0 + 1)
            .min(half);
        let mut peak = 0.0f32;
        for k in i0..i1 {
            peak = peak.max(buf[k].norm());
        }
        out[b] = (peak / (n as f32 * 0.22)).clamp(0.0, 1.0);
    }
    out
}


impl PlayerApp {
    /// Draw the FFT spectrum bars with smoothing.
    pub(crate) fn paint_spectrum(&mut self, ui: &mut egui::Ui, rect: Rect) {
        let (samples, sr) = match self.engine.as_ref() {
            Some(e) => (e.spectrum_samples(1024), e.sample_rate()),
            None => (Vec::new(), 44100),
        };
        let target = compute_spectrum(&samples, sr, SPECTRUM_BARS);
        // Auto-gain: scale to the loudest band this frame so the spectrum fills
        // the box instead of hugging the left (voice/music energy is low-mid).
        let peak = target.iter().cloned().fold(0.0f32, f32::max);
        let gain = if peak > 0.02 { 1.0 / peak } else { 0.0 };
        for i in 0..SPECTRUM_BARS {
            let prev = self.spec_smooth[i];
            let t = (target[i] * gain).clamp(0.0, 1.0);
            // Fast attack, slow release, for a lively but non-jittery look.
            let a = if t > prev { 0.55 } else { 0.12 };
            self.spec_smooth[i] = prev + (t - prev) * a;
        }
        let p = ui.painter();
        let bar_w = rect.width() / SPECTRUM_BARS as f32;
        let bw = (bar_w - 1.0).max(1.0);
        let mag_at = |i: usize| self.spec_smooth[i].powf(0.65).clamp(0.0, 1.0);
        let y_at = |i: usize| rect.bottom() - rect.height() * 0.92 * mag_at(i);

        match self.spec_style {
            SpectrumStyle::Bars => {
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let x = rect.left() + i as f32 * bar_w;
                    let bar = Rect::from_min_max(
                        egui::pos2(x, y_at(i)),
                        egui::pos2(x + bw, rect.bottom()),
                    );
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = lerp_color(
                        Color32::from_rgb(70, 230, 120),
                        Color32::from_rgb(180, 255, 90),
                        t,
                    );
                    p.rect_filled(bar, 1.0, col);
                }
            }
            SpectrumStyle::Wave => {
                let mut pts = Vec::with_capacity(SPECTRUM_BARS);
                for i in 0..SPECTRUM_BARS {
                    pts.push(egui::pos2(rect.left() + (i as f32 + 0.5) * bar_w, y_at(i)));
                }
                // Soft outer glow + crisp core, reads like a lightning trace.
                p.add(egui::Shape::line(
                    pts.clone(),
                    egui::Stroke::new(4.0_f32, Color32::from_rgba_unmultiplied(80, 240, 120, 55)),
                ));
                p.add(egui::Shape::line(
                    pts,
                    egui::Stroke::new(1.6_f32, Color32::from_rgb(165, 255, 175)),
                ));
            }
            SpectrumStyle::Fill => {
                for i in 0..SPECTRUM_BARS {
                    let x = rect.left() + i as f32 * bar_w;
                    let bar = Rect::from_min_max(
                        egui::pos2(x, y_at(i)),
                        egui::pos2(x + bw, rect.bottom()),
                    );
                    p.rect_filled(bar, 0.0, Color32::from_rgba_unmultiplied(70, 220, 120, 120));
                }
                let mut pts = Vec::with_capacity(SPECTRUM_BARS);
                for i in 0..SPECTRUM_BARS {
                    pts.push(egui::pos2(rect.left() + (i as f32 + 0.5) * bar_w, y_at(i)));
                }
                p.add(egui::Shape::line(
                    pts,
                    egui::Stroke::new(1.2_f32, Color32::from_rgb(175, 255, 185)),
                ));
            }
            SpectrumStyle::Dots => {
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    let rr = 1.2 + 2.4 * m;
                    p.circle_filled(
                        egui::pos2(rect.left() + (i as f32 + 0.5) * bar_w, y_at(i)),
                        rr,
                        Color32::from_rgb(120, 245, 140),
                    );
                }
            }
            // cava `mirror = 1`: each bar grows from the vertical centre in
            // both directions, symmetric like a heartbeat.
            SpectrumStyle::Mirror => {
                let cy = rect.center().y;
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let hh = rect.height() * 0.46 * m;
                    let x = rect.left() + i as f32 * bar_w;
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = lerp_color(
                        Color32::from_rgb(70, 230, 120),
                        Color32::from_rgb(180, 255, 90),
                        t,
                    );
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, cy - hh),
                            egui::pos2(x + bw, cy + hh),
                        ),
                        1.0,
                        col,
                    );
                }
            }
            // Winamp-classic bars: solid bars + a bright cap that holds the
            // recent peak and falls slowly.
            SpectrumStyle::Peaks => {
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    let x = rect.left() + i as f32 * bar_w;
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = lerp_color(
                        Color32::from_rgb(70, 230, 120),
                        Color32::from_rgb(180, 255, 90),
                        t,
                    );
                    if m > 0.01 {
                        let bar = Rect::from_min_max(
                            egui::pos2(x, y_at(i)),
                            egui::pos2(x + bw, rect.bottom()),
                        );
                        p.rect_filled(bar, 1.0, col);
                    }
                    // Peak hold: rise instantly, fall slowly.
                    let peak = self.spec_peaks[i];
                    let new_peak = if m > peak { m } else { peak - 0.006 };
                    self.spec_peaks[i] = new_peak.clamp(0.0, 1.0);
                    let py = rect.bottom() - rect.height() * 0.92 * self.spec_peaks[i];
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, py - 2.0),
                            egui::pos2(x + bw, py),
                        ),
                        1.0,
                        Color32::from_rgb(230, 245, 200),
                    );
                }
            }
            // cavibe "blocks": each bar is a stack of LED segments that light
            // from the bottom, like classic hi-fi equipment.
            SpectrumStyle::Blocks => {
                const SEG: f32 = 6.0;
                let gap = 1.5;
                let rows = ((rect.height() * 0.92) / (SEG + gap)).floor().max(1.0);
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    let lit = (m * rows).round();
                    let x = rect.left() + i as f32 * bar_w;
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    for r in 0..(rows as i32) {
                        let lit_now = (r as f32) < lit;
                        let ry = rect.bottom() - (r as f32 + 1.0) * (SEG + gap) + gap;
                        let col = if lit_now {
                            let rt = (r as f32 / rows) + t * 0.3;
                            lerp_color(
                                Color32::from_rgb(80, 235, 130),
                                Color32::from_rgb(255, 170, 60),
                                rt.clamp(0.0, 1.0),
                            )
                        } else {
                            Color32::from_rgb(28, 40, 34)
                        };
                        p.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(x, ry),
                                egui::pos2(x + bw, ry + SEG),
                            ),
                            1.0,
                            col,
                        );
                    }
                }
            }
            // Oscilloscope (cavibe / Winamp style): the raw time-domain
            // waveform instead of the FFT spectrum. Auto-gained like cava's
            // `autosens`, otherwise quiet narration renders as a flat line.
            SpectrumStyle::Scope => {
                let n = samples.len();
                if n > 2 {
                    let peak = samples.iter().fold(0.0f32, |m, s| m.max(s.abs()));
                    let gain = if peak > 0.01 { 1.0 / peak } else { 0.0 };
                    let pts: Vec<egui::Pos2> = (0..rect.width() as usize)
                        .step_by(2)
                        .map(|px| {
                            let idx = (px * n) / rect.width() as usize;
                            let s = (samples[idx.min(n - 1)] * gain).clamp(-1.0, 1.0);
                            egui::pos2(
                                rect.left() + px as f32,
                                rect.center().y - s * rect.height() * 0.45,
                            )
                        })
                        .collect();
                    p.add(egui::Shape::line(
                        pts.clone(),
                        egui::Stroke::new(3.5_f32, Color32::from_rgba_unmultiplied(80, 240, 120, 60)),
                    ));
                    p.add(egui::Shape::line(
                        pts,
                        egui::Stroke::new(1.4_f32, Color32::from_rgb(150, 250, 160)),
                    ));
                }
            }
            // cava "fire": bars in a flame gradient (red → orange → yellow by
            // height) with a warm under-glow at the base.
            SpectrumStyle::Fire => {
                let fire = |h: f32| {
                    // h: 0 = base (deep red), 1 = tip (bright yellow-white).
                    let h = h.clamp(0.0, 1.0);
                    if h < 0.5 {
                        lerp_color(
                            Color32::from_rgb(150, 20, 10),
                            Color32::from_rgb(255, 120, 0),
                            h * 2.0,
                        )
                    } else {
                        lerp_color(
                            Color32::from_rgb(255, 120, 0),
                            Color32::from_rgb(255, 235, 140),
                            (h - 0.5) * 2.0,
                        )
                    }
                };
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let x = rect.left() + i as f32 * bar_w;
                    let top = y_at(i);
                    // Warm under-glow at the base (flickers via the LCG).
                    self.spec_seed = self
                        .spec_seed
                        .wrapping_mul(1664525)
                        .wrapping_add(1013904223);
                    let flick = 40.0 + (self.spec_seed >> 24) as f32 * 40.0 / 255.0;
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x - 1.5, rect.bottom() - 10.0),
                            egui::pos2(x + bw + 1.5, rect.bottom()),
                        ),
                        3.0,
                        Color32::from_rgba_unmultiplied(255, 110, 20, flick as u8),
                    );
                    // Body: gradient from base to tip.
                    let steps = 10;
                    let bh = rect.bottom() - top;
                    for k in 0..steps {
                        let t0 = k as f32 / steps as f32;
                        let t1 = (k + 1) as f32 / steps as f32;
                        let y0 = rect.bottom() - bh * t1;
                        let y1 = rect.bottom() - bh * t0;
                        p.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(x, y0 - 0.5),
                                egui::pos2(x + bw, y1 + 0.5),
                            ),
                            0.0,
                            fire(t0),
                        );
                    }
                }
            }
            // Neon: cyan→magenta bars drawn as multi-pass glow + bright core.
            SpectrumStyle::Neon => {
                let neon = |t: f32| {
                    lerp_color(
                        Color32::from_rgb(0, 220, 255),
                        Color32::from_rgb(255, 60, 220),
                        t.clamp(0.0, 1.0),
                    )
                };
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.01 {
                        continue;
                    }
                    let t = i as f32 / SPECTRUM_BARS as f32;
                    let col = neon(t);
                    let x = rect.left() + i as f32 * bar_w;
                    let top = y_at(i);
                    // Glow passes: progressively wider, fainter rects.
                    for (extra, alpha) in [(5.0, 26u8), (3.0, 48), (1.5, 80)] {
                        p.rect_filled(
                            Rect::from_min_max(
                                egui::pos2(x - extra, top - extra),
                                egui::pos2(x + bw + extra, rect.bottom()),
                            ),
                            3.0,
                            Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), alpha),
                        );
                    }
                    // Crisp core.
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, top),
                            egui::pos2(x + bw, rect.bottom()),
                        ),
                        1.0,
                        col,
                    );
                    // Hot white cap.
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, top),
                            egui::pos2(x + bw, top + 2.0),
                        ),
                        1.0,
                        Color32::from_rgb(235, 250, 255),
                    );
                }
            }
            // cavibe "radial": spectrum spokes around a centre circle.
            SpectrumStyle::Radial => {
                let c = rect.center();
                let base = rect.height().min(rect.width()) * 0.12;
                let max_len = rect.height().min(rect.width()) * 0.38;
                let n = SPECTRUM_BARS;
                for i in 0..n {
                    let m = mag_at(i);
                    let ang = (i as f32 / n as f32) * std::f32::consts::TAU
                        - std::f32::consts::FRAC_PI_2;
                    let dir = egui::vec2(ang.cos(), ang.sin());
                    let col = rainbow(i as f32 / n as f32);
                    let w = 2.0 + m * 1.5;
                    p.add(egui::Shape::line_segment(
                        [
                            c + dir * base,
                            c + dir * (base + max_len * (0.06 + 0.94 * m)),
                        ],
                        egui::Stroke::new(w, col),
                    ));
                }
                p.circle_filled(c, base * 0.9, Color32::from_rgb(14, 18, 28));
                p.circle_stroke(c, base * 0.9, egui::Stroke::new(1.0_f32, Color32::from_rgb(90, 220, 160)));
            }
            // Embers: dim base bars + glowing sparks that rise from hot bar
            // tops and fade out.
            SpectrumStyle::Particles => {
                // Dim base bars so the box is never empty.
                for i in 0..SPECTRUM_BARS {
                    let m = mag_at(i);
                    if m < 0.02 {
                        continue;
                    }
                    let x = rect.left() + i as f32 * bar_w;
                    p.rect_filled(
                        Rect::from_min_max(
                            egui::pos2(x, y_at(i)),
                            egui::pos2(x + bw, rect.bottom()),
                        ),
                        1.0,
                        Color32::from_rgba_unmultiplied(70, 200, 120, 70),
                    );
                }
                // Spawn embers on hot bars (cap total count).
                if self.spec_particles.len() < 150 {
                    for i in 0..SPECTRUM_BARS {
                        let m = mag_at(i);
                        self.spec_seed = self
                            .spec_seed
                            .wrapping_mul(1664525)
                            .wrapping_add(1013904223);
                        let r0 = (self.spec_seed >> 8) as f32 / 16_777_216.0;
                        let r1 = (self.spec_seed >> 16) as f32 / 16_777_216.0;
                        if m > 0.45 && r0 < 0.35 {
                            self.spec_particles.push(SpecParticle {
                                x: rect.left() + (i as f32 + 0.5) * bar_w,
                                y: y_at(i),
                                vx: (r1 - 0.5) * 0.7,
                                vy: -(0.5 + m * 1.4),
                                life: 1.0,
                                hue: i as f32 / SPECTRUM_BARS as f32,
                            });
                            if self.spec_particles.len() >= 150 {
                                break;
                            }
                        }
                    }
                }
                // Update + draw.
                let mut alive = Vec::with_capacity(self.spec_particles.len());
                for pt in self.spec_particles.drain(..) {
                    let life = pt.life - 0.018;
                    if life <= 0.0 {
                        continue;
                    }
                    let pt = SpecParticle {
                        y: pt.y + pt.vy,
                        x: (pt.x + pt.vx).clamp(rect.left(), rect.right()),
                        vy: pt.vy - 0.008, // slight buoyancy loss
                        life,
                        ..pt
                    };
                    let col = lerp_color(
                        Color32::from_rgb(255, 200, 90),
                        Color32::from_rgb(120, 245, 140),
                        pt.hue,
                    );
                    p.circle_filled(
                        egui::pos2(pt.x, pt.y),
                        1.0 + 1.6 * life,
                        Color32::from_rgba_unmultiplied(col.r(), col.g(), col.b(), (life * 220.0) as u8),
                    );
                    alive.push(pt);
                }
                self.spec_particles = alive;
            }
        }
    }

}