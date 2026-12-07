// SPDX-License-Identifier: BSD-3-Clause
use leviathan_dsp::eq::{EqBand, EqSettings};
use serde::{Deserialize, Serialize};

fn enabled() -> bool {
    true
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(crate) struct Spec {
    pub(super) trim: Trim,
    pub(super) eq: Eq,
    pub(super) compressor: Compressor,
    pub(super) saturation: Saturation,
    pub(super) clipper: Clipper,
    pub(super) stereo: Stereo,
    pub(super) limiter: Limiter,
    pub(super) output: Output,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Trim {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub gain_db: f32,
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Eq {
    #[serde(default = "enabled")]
    enabled: bool,
    high_pass: Option<Band>,
    low_shelf: Option<Band>,
    peak_1: Option<Band>,
    peak_2: Option<Band>,
    peak_3: Option<Band>,
    peak_4: Option<Band>,
    high_shelf: Option<Band>,
    low_pass: Option<Band>,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
struct Band {
    #[serde(default = "enabled")]
    enabled: bool,
    hz: f32,
    gain_db: f32,
    q: f32,
    steep: bool,
}

impl Default for Band {
    fn default() -> Self {
        Self {
            enabled: false,
            hz: 1_000.0,
            gain_db: 0.0,
            q: std::f32::consts::FRAC_1_SQRT_2,
            steep: false,
        }
    }
}

impl Eq {
    pub fn settings(&self) -> [EqSettings; 2] {
        // Put the extra bell pair in a second instance of the native EQ.
        let native = |bands: [Option<Band>; 6]| {
            let mut settings = EqSettings::default();
            settings.enabled = self.enabled;
            for (slot, band) in settings.bands.iter_mut().zip(bands) {
                *slot = band.map_or(
                    EqBand {
                        enabled: false,
                        ..*slot
                    },
                    |b: Band| EqBand {
                        enabled: b.enabled,
                        hz: b.hz,
                        gain_db: b.gain_db,
                        q: b.q,
                        steep: b.steep,
                    },
                );
            }
            settings.enabled &= settings.bands.iter().any(|b| b.enabled);
            settings
        };
        [
            native([
                self.high_pass,
                self.low_shelf,
                self.peak_1,
                self.peak_2,
                None,
                None,
            ]),
            native([
                None,
                None,
                self.peak_3,
                self.peak_4,
                self.high_shelf,
                self.low_pass,
            ]),
        ]
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Compressor {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub threshold_dbfs: f32,
    pub ratio: f32,
    pub knee_db: f32,
    pub attack_ms: f32,
    pub release_ms: f32,
    pub sidechain_hpf_hz: f32,
    pub makeup_db: f32,
    pub mix: f32,
}

impl Default for Compressor {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_dbfs: -12.0,
            ratio: 2.0,
            knee_db: 6.0,
            attack_ms: 15.0,
            release_ms: 120.0,
            sidechain_hpf_hz: 80.0,
            makeup_db: 0.0,
            mix: 1.0,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Saturation {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub drive_db: f32,
    pub bias: f32,
    pub mix: f32,
}

impl Default for Saturation {
    fn default() -> Self {
        Self {
            enabled: false,
            drive_db: 4.0,
            bias: 0.0,
            mix: 1.0,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Clipper {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub threshold_dbfs: f32,
    pub softness: f32,
}

impl Default for Clipper {
    fn default() -> Self {
        Self {
            enabled: false,
            threshold_dbfs: -1.0,
            softness: 0.5,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Stereo {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub width_pct: f32,
    pub bass_mono: bool,
    pub crossover_hz: f32,
}

impl Default for Stereo {
    fn default() -> Self {
        Self {
            enabled: false,
            width_pct: 100.0,
            bass_mono: false,
            crossover_hz: 120.0,
        }
    }
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Limiter {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub ceiling_dbtp: f32,
    pub release_ms: f32,
}

impl Default for Limiter {
    fn default() -> Self {
        Self {
            enabled: false,
            ceiling_dbtp: -1.0,
            release_ms: 100.0,
        }
    }
}

#[derive(Clone, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub(super) struct Output {
    #[serde(default = "enabled")]
    pub enabled: bool,
    pub target_lufs: Option<f32>,
}

impl Spec {
    pub fn target_lufs(&self) -> Option<f32> {
        self.output.target_lufs.filter(|_| self.output.enabled)
    }

    pub fn validate(&self) -> Result<(), String> {
        if self.output.target_lufs.is_some() && !self.limiter.enabled {
            return Err("output.target_lufs requires an enabled limiter".into());
        }
        let comp = self.compressor;
        let fields = [
            ("trim.gain_db", self.trim.gain_db, -60.0, 24.0),
            ("compressor.threshold_dbfs", comp.threshold_dbfs, -60.0, 0.0),
            ("compressor.ratio", comp.ratio, 1.0, 20.0),
            ("compressor.knee_db", comp.knee_db, 0.0, 24.0),
            ("compressor.attack_ms", comp.attack_ms, 0.1, 300.0),
            ("compressor.release_ms", comp.release_ms, 5.0, 2_000.0),
            (
                "compressor.sidechain_hpf_hz",
                comp.sidechain_hpf_hz,
                0.0,
                500.0,
            ),
            ("compressor.makeup_db", comp.makeup_db, -24.0, 24.0),
            ("compressor.mix", comp.mix, 0.0, 1.0),
            ("saturation.drive_db", self.saturation.drive_db, 0.0, 24.0),
            ("saturation.bias", self.saturation.bias, -1.0, 1.0),
            ("saturation.mix", self.saturation.mix, 0.0, 1.0),
            (
                "clipper.threshold_dbfs",
                self.clipper.threshold_dbfs,
                -24.0,
                0.0,
            ),
            ("clipper.softness", self.clipper.softness, 0.0, 1.0),
            ("stereo.width_pct", self.stereo.width_pct, 0.0, 200.0),
            ("stereo.crossover_hz", self.stereo.crossover_hz, 20.0, 500.0),
            (
                "limiter.ceiling_dbtp",
                self.limiter.ceiling_dbtp,
                -24.0,
                0.0,
            ),
            ("limiter.release_ms", self.limiter.release_ms, 5.0, 2_000.0),
        ];
        for (field, value, min, max) in fields.into_iter().chain(
            self.output
                .target_lufs
                .map(|v| ("output.target_lufs", v, -40.0, -5.0)),
        ) {
            if !(min..=max).contains(&value) {
                return Err(format!("{field} must be in {min}..={max}"));
            }
        }
        if self.eq.settings().iter().any(|eq| !eq.is_valid()) {
            return Err("EQ bands require hz 10..=22000, gain_db -24..=24, and q 0.25..=8".into());
        }
        Ok(())
    }
}
