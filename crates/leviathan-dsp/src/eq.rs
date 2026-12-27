// SPDX-License-Identifier: BSD-3-Clause
//! Stereo parametric equalizer and its analytical frequency response.
use crate::audio_analysis::{Biquad, PROBE_BANDS, PROBE_BAND_HZ};
use crate::seance::{exp2_f32, log2_f32, sin_cos_turns, sqrt_f32};
use leviathan_core::control::{ControlFrame, ControlTarget};
use leviathan_core::morph_compiled::MorphInput;
use leviathan_core::NUM_LANES;

pub const EQ_BANDS: usize = 6;
pub const EQ_NAMES: [&str; EQ_BANDS] =
    ["HPF", "Low shelf", "Peak 1", "Peak 2", "High shelf", "LPF"];
pub const EQ_PARAMETER_BASE: u16 = 0x850;

/// A normalized second-order section: numerator `b`, denominator `[1, a[0], a[1]]`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqCoefficients {
    pub b: [f32; 3],
    pub a: [f32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqBand {
    pub enabled: bool,
    pub hz: f32,
    pub gain_db: f32,
    pub q: f32,
    pub steep: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct EqSettings {
    pub enabled: bool,
    pub bands: [EqBand; EQ_BANDS],
}

impl Default for EqSettings {
    fn default() -> Self {
        Self {
            enabled: false,
            bands: [30.0, 120.0, 500.0, 2200.0, 6500.0, 18000.0].map(|hz| EqBand {
                enabled: hz != 30.0 && hz != 18000.0,
                hz,
                gain_db: 0.0,
                q: core::f32::consts::FRAC_1_SQRT_2,
                steep: false,
            }),
        }
    }
}

impl EqSettings {
    /// The same ordered sections used by the native processor and offline exports.
    pub fn coefficients(self, rate: f32) -> [Option<EqCoefficients>; 8] {
        design(self, rate).map(|filter| filter.map(|filter| EqCoefficients { b: filter.b, a: filter.a }))
    }

    pub fn is_valid(self) -> bool {
        self.bands.iter().all(|band| {
            (10.0..=22000.0).contains(&band.hz)
                && (-24.0..=24.0).contains(&band.gain_db)
                && (0.25..=8.0).contains(&band.q)
        })
    }

    pub fn parameter(self, id: u16) -> Option<f32> {
        let index = id.checked_sub(EQ_PARAMETER_BASE)? as usize;
        let band = self.bands.get(index / 2)?;
        Some(if index % 2 == 0 {
            band.hz
        } else {
            band.gain_db
        })
    }

    pub fn response(self, rate: f32) -> [f32; PROBE_BANDS] {
        let filters = design(self, rate);
        PROBE_BAND_HZ.map(|hz| {
            let freq = hz.min(rate * 0.4999) / rate;
            let (s, c) = sin_cos_turns(freq);
            let (s2, c2) = sin_cos_turns(2.0 * freq);
            let power = |coeffs: [f32; 3]| {
                let real = f64::from(coeffs[0])
                    + f64::from(coeffs[1]) * f64::from(c)
                    + f64::from(coeffs[2]) * f64::from(c2);
                let imag =
                    f64::from(coeffs[1]) * f64::from(s) + f64::from(coeffs[2]) * f64::from(s2);
                (real * real + imag * imag) as f32
            };
            filters
                .iter()
                .flatten()
                .map(|filter| {
                    let ratio = power(filter.b) / power([1.0, filter.a[0], filter.a[1]]).max(1e-20);
                    3.010_3 * log2_f32(ratio.max(1e-18))
                })
                .sum()
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct MixerEq {
    pub lanes: [EqSettings; NUM_LANES],
    pub master: EqSettings,
}

#[derive(Default)]
pub struct EqProcessor {
    settings: Option<EqSettings>,
    rate: f32,
    filters: [Option<Biquad>; 8],
}

impl EqProcessor {
    pub fn process(&mut self, frame: [f32; 2], settings: EqSettings, rate: f32) -> [f32; 2] {
        self.configure(settings, rate);
        self.apply(frame)
    }

    pub(crate) fn configure(&mut self, settings: EqSettings, rate: f32) {
        if !settings.enabled {
            if self.settings.is_some() { *self = Self::default(); }
            return;
        }
        if self.settings != Some(settings) || self.rate != rate {
            let next = design(settings, rate);
            for (current, mut next) in self.filters.iter_mut().zip(next) {
                if let (Some(old), Some(new)) = (current.as_ref(), next.as_mut()) {
                    new.keep_state(old);
                }
                *current = next;
            }
            self.settings = Some(settings);
            self.rate = rate;
        }
    }

    pub(crate) fn clear(&mut self) {
        for filter in self.filters.iter_mut().flatten() { filter.clear(); }
    }

    pub(crate) fn apply(&mut self, frame: [f32; 2]) -> [f32; 2] {
        if self.settings.is_none() { return frame; }
        self.filters
            .iter_mut()
            .flatten()
            .fold(frame, |frame, filter| filter.process(frame))
    }
}

pub(crate) fn effective(
    mut settings: EqSettings,
    lane: Option<usize>,
    controls: Option<&ControlFrame>,
    morph: MorphInput<'_>,
) -> EqSettings {
    if !settings.enabled {
        return settings;
    }
    let domain = |parameter| match lane {
        Some(lane) => ControlTarget::Mixer {
            lane: lane as u8,
            parameter,
        },
        None => ControlTarget::Master { parameter },
    };
    let (bank, m) = morph
        .filter(|(bank, _)| bank.affects(domain(0)))
        .map_or((None, 0.0), |(bank, m)| (Some(bank), m));
    if controls.is_none() && bank.is_none() {
        return settings;
    }
    let controls = controls.unwrap_or(&crate::control::NO_CONTROLS);
    for (index, band) in settings
        .bands
        .iter_mut()
        .enumerate()
        .filter(|(_, band)| band.enabled)
    {
        let id = EQ_PARAMETER_BASE + (index * 2) as u16;
        band.hz = crate::control::resolve_scalar(band.hz, domain(id), controls, bank, m);
        band.gain_db =
            crate::control::resolve_scalar(band.gain_db, domain(id + 1), controls, bank, m);
    }
    settings
}

fn design(settings: EqSettings, rate: f32) -> [Option<Biquad>; 8] {
    let mut filters = [None; 8];
    if settings.enabled {
        for (i, band) in settings
            .bands
            .into_iter()
            .enumerate()
            .filter(|(_, band)| band.enabled)
        {
            let cut = i == 0 || i == 5;
            if !cut && band.gain_db == 0.0 {
                continue;
            }
            if cut && band.steep {
                let mut first = band;
                first.q *= 0.765_366_85;
                filters[i] = Some(design_band(i, first, rate));
                let mut second = band;
                second.gain_db = 0.0;
                second.q *= 1.847_759;
                filters[6 + usize::from(i == 5)] = Some(design_band(i, second, rate));
            } else {
                filters[i] = Some(design_band(i, band, rate));
            }
        }
    }
    filters
}

// Robert Bristow-Johnson's Audio EQ Cookbook biquad equations.
fn design_band(kind: usize, band: EqBand, rate: f32) -> Biquad {
    let (s, c) = sin_cos_turns(band.hz.min(rate * 0.49) / rate);
    let alpha = s / (2.0 * band.q);
    let a = exp2_f32(band.gain_db / 12.041_2);
    let (b, denom) = match kind {
        0 | 5 => {
            let peak = a
                * a
                * if kind == 0 {
                    (1.0 + c) * 0.5
                } else {
                    (1.0 - c) * 0.5
                };
            let middle = if kind == 0 { -2.0 } else { 2.0 };
            (
                [peak, middle * peak, peak],
                [1.0 + alpha, -2.0 * c, 1.0 - alpha],
            )
        }
        1 | 4 => {
            let sign = if kind == 1 { -1.0 } else { 1.0 };
            let ap = a + 1.0;
            let am = a - 1.0;
            let beta = 2.0 * sqrt_f32(a) * alpha;
            (
                [
                    a * (ap + sign * am * c + beta),
                    -sign * 2.0 * a * (am + sign * ap * c),
                    a * (ap + sign * am * c - beta),
                ],
                [
                    ap - sign * am * c + beta,
                    sign * 2.0 * (am - sign * ap * c),
                    ap - sign * am * c - beta,
                ],
            )
        }
        _ => (
            [1.0 + alpha * a, -2.0 * c, 1.0 - alpha * a],
            [1.0 + alpha / a, -2.0 * c, 1.0 - alpha / a],
        ),
    };
    Biquad::new(
        b.map(|v| v / denom[0]),
        [denom[1] / denom[0], denom[2] / denom[0]],
    )
}
