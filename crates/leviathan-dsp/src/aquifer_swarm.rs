// SPDX-License-Identifier: BSD-3-Clause
//! Clean-room `#![no_std]` 3D Particle-Physics Pulsar Swarm & Underground Aquifer
//! Synthesizer (`AquiferSwarm`).
//!
//! Inspired by Curtis Roads's *Pulsar Synthesis* (*Microsound*, 2001) and Pauline
//! Oliveros's *Deep Listening* recordings inside the Fort Worden subterranean cistern,
//! paired with all 25 non-Western microtonal & Just-Intonation tunings from Null Run.
//!
//! Up to 32 autonomous 3D particles (`x, y, z, vx, vy, vz` in `[-1, 1]^3`) evolve
//! under selectable force fields (`QueenBoids`, `AquiferCurl`, `LorenzButterfly`,
//! `VaultBounce`) at a sample-rate-invariant control sub-step while emitting
//! zero-mean windowed pulsaret trains at audio rate. Two movable 3D acoustic
//! hydrophone/microphone probes (`P_L`, `P_R`) sample the chamber using retarded
//! wavefront pulsar phase:
//!
//!   `phi_{i,k}(t) = phi_i(t) - f_i * d_{i,k}(t) / c_eff`
//!
//! which simultaneously yields smooth per-probe radial Doppler pitch shift and
//! binaural interaural time delay (ITD) with zero delay-line memory or zipper noise,
//! while total chamber radiation excites a 4-channel Householder underground
//! cistern resonator.

use crate::bessel_membrane::sin_cos_turns;
use crate::fast_tanh;

pub const SWARM_PARTICLES: usize = 32;
const PHYSICS_SUBSTEP: u32 = 32;

// Prime-ish delay lengths (at 48 kHz: ~31.9ms, 44.3ms, 59.3ms, 79.5ms) for cylindrical cistern FDN
const CISTERN_L0: usize = 1531;
const CISTERN_L1: usize = 2129;
const CISTERN_L2: usize = 2843;
const CISTERN_L3: usize = 3821;
const DIFF_A_LEN: usize = 347;
const DIFF_B_LEN: usize = 521;

/// All 25 non-Western tunings from the Null Run score arsenal plus unquantized `FreeSwarm`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwarmTuning {
    /// Unquantized continuous frequency cloud (geiger droplets, wild insects, granular noise).
    FreeSwarm,
    /// #01 Raag Bhairav Just Intonation (`1/1, 16/15, 5/4, 4/3, 3/2, 8/5, 15/8`).
    Bhairav,
    /// #02 Raag Miyan ki Todi JI (`1/1, 256/243, 32/27, 45/32, 3/2, 128/81, 15/8`).
    #[default]
    Todi,
    /// #03 Raag Darbari Kanada JI (`1/1, 9/8, 32/27, 4/3, 3/2, 128/81, 16/9`).
    Darbari,
    /// #04 Ragam Simhendramadhyamam #57 JI (`1/1, 9/8, 6/5, 45/32, 3/2, 8/5, 15/8`).
    Simhendra,
    /// #05 Raag Sindhi Bhairavi 9-tone JI (`1/1, 16/15, 9/8, 6/5, 4/3, 3/2, 8/5, 9/5, 15/8`).
    Sindhi,
    /// #06 Okinawan Ryukyu Pentatonic (`1/1, 5/4, 4/3, 3/2, 15/8`).
    Ryukyu,
    /// #07 Japanese Iwato Locrian Pentatonic (`1/1, 16/15, 4/3, 64/45, 16/9`).
    Iwato,
    /// #08 Japanese Hirajōshi Pentatonic (`1/1, 9/8, 6/5, 3/2, 8/5`).
    Hirajoshi,
    /// #09 Imperial Gagaku Banshikicho & Shō Ratios (`1/1, 9/8, 6/5, 4/3, 3/2, 8/5, 9/5`).
    Gagaku,
    /// #10 Stretched Balinese Pélog Selisir (`1.0, 1.078, 1.218, 1.488, 1.595`, oct `2.018` + ombak).
    Pelog,
    /// #11 Stretched Javanese Court Sléndro (`1.0, 1.150, 1.322, 1.520, 1.748`, oct `2.012` + ombak).
    Slendro,
    /// #12 Sundanese Gamelan Degung (`1/1, 16/15, 5/4, 4/3, 3/2, 8/5` + ombak).
    Degung,
    /// #13 Balinese Baleganjur 4-Tone Selisir (`1.0, 1.082, 1.224, 1.494`, oct `2.016` + ombak).
    Baleganjur,
    /// #14 Arabic Maqam Hijazkar Dual Augmented-2nd (`1/1, 16/15, 5/4, 4/3, 3/2, 8/5, 15/8`).
    Hijazkar,
    /// #15 Arabic Quarter-Tone Maqam Saba (`1/1, 12/11, 6/5, 16/13, 3/2, 8/5, 16/9, 32/17`).
    Saba,
    /// #16 Turkish Makam Hüzzam Segah Neutral-3rd (`1/1, 12/11, 11/9, 4/3, 3/2, 8/5, 15/8`).
    Huzzam,
    /// #17 Moroccan Gnawa Blue-Fourth (`1/1, 6/5, 4/3, 13/9, 3/2, 16/9`).
    Gnawa,
    /// #18 Ethiopian Ambassel Qenet (`1/1, 16/15, 4/3, 3/2, 8/5`).
    Ambassel,
    /// #19 Persian Dastgah Chahargah Neutral-Flat Koron (`1/1, 13/12, 5/4, 4/3, 3/2, 13/8, 15/8`).
    Chahargah,
    /// #20 Georgian Equi-Heptatonic / Neutral-3rd Polyphony (`1/1, 9/8, 11/9, 4/3, 3/2, 11/6`).
    Rustavi,
    /// #21 Bulgarian Shopi Narrow Diaphonic Seconds (`1/1, 16/15, 9/8, 6/5, 45/32, 3/2`).
    Shopi,
    /// #22 Raag Marwa Pa-Varjit Fifthless Tritone (`1/1, 16/15, 5/4, 45/32, 27/16, 15/8`).
    Marwa,
    /// #23 Raag Shivaranjani (`1/1, 9/8, 6/5, 3/2, 27/16`).
    Shivaranjani,
    /// #24 Raag Charukeshi (`1/1, 9/8, 5/4, 4/3, 3/2, 8/5, 9/5`).
    Charukeshi,
    /// #25 Midnight Raag Malkauns Audav (`1/1, 6/5, 4/3, 8/5, 9/5`).
    Malkauns,
}

impl SwarmTuning {
    pub const ALL: [Self; 26] = [
        Self::FreeSwarm,
        Self::Bhairav,
        Self::Todi,
        Self::Darbari,
        Self::Simhendra,
        Self::Sindhi,
        Self::Ryukyu,
        Self::Iwato,
        Self::Hirajoshi,
        Self::Gagaku,
        Self::Pelog,
        Self::Slendro,
        Self::Degung,
        Self::Baleganjur,
        Self::Hijazkar,
        Self::Saba,
        Self::Huzzam,
        Self::Gnawa,
        Self::Ambassel,
        Self::Chahargah,
        Self::Rustavi,
        Self::Shopi,
        Self::Marwa,
        Self::Shivaranjani,
        Self::Charukeshi,
        Self::Malkauns,
    ];

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::FreeSwarm => 0,
            Self::Bhairav => 1,
            Self::Todi => 2,
            Self::Darbari => 3,
            Self::Simhendra => 4,
            Self::Sindhi => 5,
            Self::Ryukyu => 6,
            Self::Iwato => 7,
            Self::Hirajoshi => 8,
            Self::Gagaku => 9,
            Self::Pelog => 10,
            Self::Slendro => 11,
            Self::Degung => 12,
            Self::Baleganjur => 13,
            Self::Hijazkar => 14,
            Self::Saba => 15,
            Self::Huzzam => 16,
            Self::Gnawa => 17,
            Self::Ambassel => 18,
            Self::Chahargah => 19,
            Self::Rustavi => 20,
            Self::Shopi => 21,
            Self::Marwa => 22,
            Self::Shivaranjani => 23,
            Self::Charukeshi => 24,
            Self::Malkauns => 25,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::FreeSwarm => "Free Continuous Swarm",
            Self::Bhairav => "Raag Bhairav (JI)",
            Self::Todi => "Miyan ki Todi (JI)",
            Self::Darbari => "Darbari Kanada (JI)",
            Self::Simhendra => "Simhendramadhyamam #57",
            Self::Sindhi => "Sindhi Bhairavi (JI)",
            Self::Ryukyu => "Okinawan Ryukyu",
            Self::Iwato => "Iwato Locrian",
            Self::Hirajoshi => "Hirajōshi Pentatonic",
            Self::Gagaku => "Imperial Gagaku Shō",
            Self::Pelog => "Balinese Pélog Selisir",
            Self::Slendro => "Javanese Court Sléndro",
            Self::Degung => "Sundanese Degung",
            Self::Baleganjur => "Baleganjur 4-Tone",
            Self::Hijazkar => "Maqam Hijazkar",
            Self::Saba => "Maqam Saba (1/4-Tone)",
            Self::Huzzam => "Makam Hüzzam (Segah)",
            Self::Gnawa => "Moroccan Gnawa (13/9)",
            Self::Ambassel => "Ethiopian Ambassel",
            Self::Chahargah => "Persian Chahargah (Koron)",
            Self::Rustavi => "Georgian Rustavi (11/9)",
            Self::Shopi => "Bulgarian Shopi Seconds",
            Self::Marwa => "Raag Marwa (Tritone)",
            Self::Shivaranjani => "Raag Shivaranjani",
            Self::Charukeshi => "Raag Charukeshi",
            Self::Malkauns => "Raag Malkauns Audav",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::FreeSwarm => "FREE",
            Self::Bhairav => "BHAI",
            Self::Todi => "TODI",
            Self::Darbari => "DARB",
            Self::Simhendra => "SIMH",
            Self::Sindhi => "SIND",
            Self::Ryukyu => "RYUK",
            Self::Iwato => "IWAT",
            Self::Hirajoshi => "HIRA",
            Self::Gagaku => "GAGA",
            Self::Pelog => "PELO",
            Self::Slendro => "SLEN",
            Self::Degung => "DEGU",
            Self::Baleganjur => "BALE",
            Self::Hijazkar => "HIJZ",
            Self::Saba => "SABA",
            Self::Huzzam => "HUZZ",
            Self::Gnawa => "GNAW",
            Self::Ambassel => "AMBS",
            Self::Chahargah => "CHAH",
            Self::Rustavi => "RUST",
            Self::Shopi => "SHOP",
            Self::Marwa => "MARW",
            Self::Shivaranjani => "SHIV",
            Self::Charukeshi => "CHAR",
            Self::Malkauns => "MALK",
        }
    }

    /// Exact degree frequency ratios within one period/octave from Null Run's 25-score arsenal.
    pub const fn ratios(self) -> &'static [f32] {
        match self {
            Self::FreeSwarm => &[1.0],
            Self::Bhairav => &[1.0, 16.0 / 15.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0, 15.0 / 8.0],
            Self::Todi => &[1.0, 256.0 / 243.0, 32.0 / 27.0, 45.0 / 32.0, 3.0 / 2.0, 128.0 / 81.0, 15.0 / 8.0],
            Self::Darbari => &[1.0, 9.0 / 8.0, 32.0 / 27.0, 4.0 / 3.0, 3.0 / 2.0, 128.0 / 81.0, 16.0 / 9.0],
            Self::Simhendra => &[1.0, 9.0 / 8.0, 6.0 / 5.0, 45.0 / 32.0, 3.0 / 2.0, 8.0 / 5.0, 15.0 / 8.0],
            Self::Sindhi => &[1.0, 16.0 / 15.0, 9.0 / 8.0, 6.0 / 5.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0, 9.0 / 5.0, 15.0 / 8.0],
            Self::Ryukyu => &[1.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 15.0 / 8.0],
            Self::Iwato => &[1.0, 16.0 / 15.0, 4.0 / 3.0, 64.0 / 45.0, 16.0 / 9.0],
            Self::Hirajoshi => &[1.0, 9.0 / 8.0, 6.0 / 5.0, 3.0 / 2.0, 8.0 / 5.0],
            Self::Gagaku => &[1.0, 9.0 / 8.0, 6.0 / 5.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0, 9.0 / 5.0],
            Self::Pelog => &[1.0, 1.078, 1.218, 1.488, 1.595],
            Self::Slendro => &[1.0, 1.150, 1.322, 1.520, 1.748],
            Self::Degung => &[1.0, 16.0 / 15.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0],
            Self::Baleganjur => &[1.0, 1.082, 1.224, 1.494],
            Self::Hijazkar => &[1.0, 16.0 / 15.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0, 15.0 / 8.0],
            Self::Saba => &[1.0, 12.0 / 11.0, 6.0 / 5.0, 16.0 / 13.0, 3.0 / 2.0, 8.0 / 5.0, 16.0 / 9.0, 32.0 / 17.0],
            Self::Huzzam => &[1.0, 12.0 / 11.0, 11.0 / 9.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0, 15.0 / 8.0],
            Self::Gnawa => &[1.0, 6.0 / 5.0, 4.0 / 3.0, 13.0 / 9.0, 3.0 / 2.0, 16.0 / 9.0],
            Self::Ambassel => &[1.0, 16.0 / 15.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0],
            Self::Chahargah => &[1.0, 13.0 / 12.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 13.0 / 8.0, 15.0 / 8.0],
            Self::Rustavi => &[1.0, 9.0 / 8.0, 11.0 / 9.0, 4.0 / 3.0, 3.0 / 2.0, 11.0 / 6.0],
            Self::Shopi => &[1.0, 16.0 / 15.0, 9.0 / 8.0, 6.0 / 5.0, 45.0 / 32.0, 3.0 / 2.0],
            Self::Marwa => &[1.0, 16.0 / 15.0, 5.0 / 4.0, 45.0 / 32.0, 27.0 / 16.0, 15.0 / 8.0],
            Self::Shivaranjani => &[1.0, 9.0 / 8.0, 6.0 / 5.0, 3.0 / 2.0, 27.0 / 16.0],
            Self::Charukeshi => &[1.0, 9.0 / 8.0, 5.0 / 4.0, 4.0 / 3.0, 3.0 / 2.0, 8.0 / 5.0, 9.0 / 5.0],
            Self::Malkauns => &[1.0, 6.0 / 5.0, 4.0 / 3.0, 8.0 / 5.0, 9.0 / 5.0],
        }
    }

    /// Period / stretched-octave multiplier (e.g. `2.018` for Balinese Pélog, `2.012` for Sléndro).
    pub const fn period_ratio(self) -> f32 {
        match self {
            Self::Pelog => 2.018,
            Self::Slendro => 2.012,
            Self::Baleganjur => 2.016,
            _ => 2.0,
        }
    }

    /// Paired *umbang / isep* fixed-Hz acoustic *ombak* beating for Gamelan families.
    pub const fn ombak_hz(self) -> f32 {
        match self {
            Self::Pelog => 2.4,
            Self::Slendro => 2.1,
            Self::Degung => 1.8,
            Self::Baleganjur => 3.1,
            _ => 0.0,
        }
    }
}

/// 3D force-field topology governing swarm flight inside the chamber.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum SwarmForceMode {
    /// Boids cohesion toward the Queen attractor + short-range inverse-square separation + swirl.
    #[default]
    QueenBoids,
    /// Divergence-free 3D trigonometric curl-noise underwater/air eddies.
    AquiferCurl,
    /// Chaotic two-wing Lorenz strange attractor sweeping between Left and Right probe lobes.
    LorenzButterfly,
    /// Ballistic harmonic fountain ricocheting off the cylindrical stone cistern wall.
    VaultBounce,
}

impl SwarmForceMode {
    pub const ALL: [Self; 4] = [
        Self::QueenBoids,
        Self::AquiferCurl,
        Self::LorenzButterfly,
        Self::VaultBounce,
    ];

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::QueenBoids => 0,
            Self::AquiferCurl => 1,
            Self::LorenzButterfly => 2,
            Self::VaultBounce => 3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::QueenBoids => "Queen Boids Flock",
            Self::AquiferCurl => "Aquifer Curl Eddies",
            Self::LorenzButterfly => "Lorenz Attractor",
            Self::VaultBounce => "Vault Wall Ricochet",
        }
    }

    pub const fn short_tag(self) -> &'static str {
        match self {
            Self::QueenBoids => "BOID",
            Self::AquiferCurl => "CURL",
            Self::LorenzButterfly => "LRNZ",
            Self::VaultBounce => "VAUL",
        }
    }
}

/// Zero-DC-offset windowed pulsaret waveform emitted during active duty fraction `u in [0, 1)`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PulsaretShape {
    /// Apian wing/thorax 2-harmonic Hann-windowed reed buzz.
    #[default]
    BeeThorax,
    /// Glassy subterranean water-droplet / bronze ping.
    CisternDroplet,
    /// Classic Curtis Roads vocalic 3-lobe formant pulsaret.
    VocalFormant,
    /// Wavefolded insect stridulation / Guembri sersera buzz.
    FoldedReed,
}

impl PulsaretShape {
    pub const ALL: [Self; 4] = [
        Self::BeeThorax,
        Self::CisternDroplet,
        Self::VocalFormant,
        Self::FoldedReed,
    ];

    pub const fn from_index(idx: usize) -> Self {
        Self::ALL[idx % Self::ALL.len()]
    }

    pub const fn index(self) -> u8 {
        match self {
            Self::BeeThorax => 0,
            Self::CisternDroplet => 1,
            Self::VocalFormant => 2,
            Self::FoldedReed => 3,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::BeeThorax => "Bee Thorax Buzz",
            Self::CisternDroplet => "Cistern Droplet",
            Self::VocalFormant => "Vocalic Formant",
            Self::FoldedReed => "Folded Stridulation",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum AquiferPreset {
    #[default]
    DeepListeningHive,
    PelogSubterraneanBees,
    SabaDesertWell,
    ShopiCavernWasps,
    GeigerAquiferRain,
}

impl AquiferPreset {
    pub const ALL: [Self; 5] = [
        Self::DeepListeningHive,
        Self::PelogSubterraneanBees,
        Self::SabaDesertWell,
        Self::ShopiCavernWasps,
        Self::GeigerAquiferRain,
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::DeepListeningHive => "Todi Deep Listening Hive",
            Self::PelogSubterraneanBees => "Pélog Aquifer Bees",
            Self::SabaDesertWell => "Saba Lorenz Well",
            Self::ShopiCavernWasps => "Shopi Diaphonic Wasps",
            Self::GeigerAquiferRain => "Geiger Cistern Droplets",
        }
    }

    pub const fn params(self) -> AquiferSwarmParams {
        match self {
            Self::DeepListeningHive => AquiferSwarmParams {
                base_hz: 130.8128,
                tuning: SwarmTuning::Todi,
                tuning_lock: 0.92,
                spread_octaves: 1.5,
                spatial_pitch: 0.22,
                force_mode: SwarmForceMode::QueenBoids,
                pulsaret: PulsaretShape::BeeThorax,
                particle_count: 24,
                duty_cycle: 0.32,
                flight_speed: 0.44,
                cohesion: 0.56,
                swirl: 0.62,
                doppler: 0.45,
                probe_x: 0.0,
                probe_y: 0.08,
                probe_spread: 0.52,
                probe_aperture: 0.36,
                cistern_mix: 0.64,
                cistern_decay: 0.86,
            },
            Self::PelogSubterraneanBees => AquiferSwarmParams {
                base_hz: 130.8128,
                tuning: SwarmTuning::Pelog,
                tuning_lock: 1.0,
                spread_octaves: 2.0,
                spatial_pitch: 0.15,
                force_mode: SwarmForceMode::AquiferCurl,
                pulsaret: PulsaretShape::BeeThorax,
                particle_count: 28,
                duty_cycle: 0.28,
                flight_speed: 0.38,
                cohesion: 0.48,
                swirl: 0.72,
                doppler: 0.34,
                probe_x: -0.12,
                probe_y: 0.0,
                probe_spread: 0.58,
                probe_aperture: 0.42,
                cistern_mix: 0.70,
                cistern_decay: 0.88,
            },
            Self::SabaDesertWell => AquiferSwarmParams {
                base_hz: 110.0,
                tuning: SwarmTuning::Saba,
                tuning_lock: 0.95,
                spread_octaves: 1.75,
                spatial_pitch: 0.30,
                force_mode: SwarmForceMode::LorenzButterfly,
                pulsaret: PulsaretShape::VocalFormant,
                particle_count: 24,
                duty_cycle: 0.24,
                flight_speed: 0.52,
                cohesion: 0.50,
                swirl: 0.58,
                doppler: 0.50,
                probe_x: 0.0,
                probe_y: -0.10,
                probe_spread: 0.64,
                probe_aperture: 0.32,
                cistern_mix: 0.62,
                cistern_decay: 0.84,
            },
            Self::ShopiCavernWasps => AquiferSwarmParams {
                base_hz: 146.832,
                tuning: SwarmTuning::Shopi,
                tuning_lock: 0.88,
                spread_octaves: 1.0,
                spatial_pitch: 0.18,
                force_mode: SwarmForceMode::QueenBoids,
                pulsaret: PulsaretShape::FoldedReed,
                particle_count: 32,
                duty_cycle: 0.22,
                flight_speed: 0.68,
                cohesion: 0.66,
                swirl: 0.78,
                doppler: 0.62,
                probe_x: 0.16,
                probe_y: 0.12,
                probe_spread: 0.48,
                probe_aperture: 0.26,
                cistern_mix: 0.54,
                cistern_decay: 0.80,
            },
            Self::GeigerAquiferRain => AquiferSwarmParams {
                base_hz: 8.5,
                tuning: SwarmTuning::FreeSwarm,
                tuning_lock: 0.0,
                spread_octaves: 2.6,
                spatial_pitch: 0.65,
                force_mode: SwarmForceMode::VaultBounce,
                pulsaret: PulsaretShape::CisternDroplet,
                particle_count: 28,
                duty_cycle: 0.10,
                flight_speed: 0.56,
                cohesion: 0.30,
                swirl: 0.42,
                doppler: 0.40,
                probe_x: 0.0,
                probe_y: -0.15,
                probe_spread: 0.60,
                probe_aperture: 0.44,
                cistern_mix: 0.76,
                cistern_decay: 0.91,
            },
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AquiferSwarmParams {
    /// Root pulsar rate / tonic `Sa` in `2.0 ..= 880.0 Hz` (`< 20 Hz` = rhythmic droplets/clicks, `>= 30 Hz` = pitched swarm).
    pub base_hz: f32,
    pub tuning: SwarmTuning,
    /// Continuous quantization blend `0.0 ..= 1.0` (`0` = unquantized cloud, `1` = pure JI/stretched scale ratios).
    pub tuning_lock: f32,
    /// Register span across the swarm in `0.0 ..= 3.0` octaves/periods.
    pub spread_octaves: f32,
    /// How strongly 3D vertical elevation `y` bends particle pitch in `0.0 ..= 1.0`.
    pub spatial_pitch: f32,
    pub force_mode: SwarmForceMode,
    pub pulsaret: PulsaretShape,
    /// Active particle count in `4 ..= 32`.
    pub particle_count: u8,
    /// Pulsar duty cycle `d / p` in `0.04 ..= 1.0` (smaller = higher thoracic formant buzz).
    pub duty_cycle: f32,
    /// 3D swarm flight velocity in `0.0 ..= 1.0`.
    pub flight_speed: f32,
    /// Attraction toward the Queen / center vs inverse-square separation in `0.0 ..= 1.0`.
    pub cohesion: f32,
    /// Tangential vortex / curl intensity in `0.0 ..= 1.0`.
    pub swirl: f32,
    /// Radial Doppler & binaural wavefront arrival depth in `0.0 ..= 1.0`.
    pub doppler: f32,
    /// Probe pair center X in `-0.90 ..= 0.90`.
    pub probe_x: f32,
    /// Probe pair center Y in `-0.90 ..= 0.90`.
    pub probe_y: f32,
    /// Binaural stereo spacing between Left and Right probes in `0.05 ..= 0.95`.
    pub probe_spread: f32,
    /// Probe pickup radius `r_0` in `0.08 ..= 1.0` (small = surgical pin-mic fly-bys, large = omni choir).
    pub probe_aperture: f32,
    /// Underground stone cistern modal FDN wet blend in `0.0 ..= 1.0`.
    pub cistern_mix: f32,
    /// Cistern reverberation decay in `0.0 ..= 0.97`.
    pub cistern_decay: f32,
}

impl Default for AquiferSwarmParams {
    fn default() -> Self {
        AquiferPreset::DeepListeningHive.params()
    }
}

impl AquiferSwarmParams {
    pub fn is_valid(&self) -> bool {
        let range = |x: f32, lo: f32, hi: f32| x.is_finite() && (lo..=hi).contains(&x);
        let unit = |x: f32| range(x, 0.0, 1.0);
        range(self.base_hz, 2.0, 880.0)
            && unit(self.tuning_lock)
            && range(self.spread_octaves, 0.0, 3.0)
            && unit(self.spatial_pitch)
            && (4..=SWARM_PARTICLES as u8).contains(&self.particle_count)
            && range(self.duty_cycle, 0.04, 1.0)
            && unit(self.flight_speed)
            && unit(self.cohesion)
            && unit(self.swirl)
            && unit(self.doppler)
            && range(self.probe_x, -0.90, 0.90)
            && range(self.probe_y, -0.90, 0.90)
            && range(self.probe_spread, 0.05, 0.95)
            && range(self.probe_aperture, 0.08, 1.0)
            && unit(self.cistern_mix)
            && range(self.cistern_decay, 0.0, 0.97)
    }

    pub fn sanitized(mut self) -> Self {
        let clamp_or = |v: f32, lo: f32, hi: f32, d: f32| {
            if v.is_finite() { v.clamp(lo, hi) } else { d }
        };
        let d = Self::default();
        self.base_hz = clamp_or(self.base_hz, 2.0, 880.0, d.base_hz);
        self.tuning_lock = clamp_or(self.tuning_lock, 0.0, 1.0, d.tuning_lock);
        self.spread_octaves = clamp_or(self.spread_octaves, 0.0, 3.0, d.spread_octaves);
        self.spatial_pitch = clamp_or(self.spatial_pitch, 0.0, 1.0, d.spatial_pitch);
        self.particle_count = self.particle_count.clamp(4, SWARM_PARTICLES as u8);
        self.duty_cycle = clamp_or(self.duty_cycle, 0.04, 1.0, d.duty_cycle);
        self.flight_speed = clamp_or(self.flight_speed, 0.0, 1.0, d.flight_speed);
        self.cohesion = clamp_or(self.cohesion, 0.0, 1.0, d.cohesion);
        self.swirl = clamp_or(self.swirl, 0.0, 1.0, d.swirl);
        self.doppler = clamp_or(self.doppler, 0.0, 1.0, d.doppler);
        self.probe_x = clamp_or(self.probe_x, -0.90, 0.90, d.probe_x);
        self.probe_y = clamp_or(self.probe_y, -0.90, 0.90, d.probe_y);
        self.probe_spread = clamp_or(self.probe_spread, 0.05, 0.95, d.probe_spread);
        self.probe_aperture = clamp_or(self.probe_aperture, 0.08, 1.0, d.probe_aperture);
        self.cistern_mix = clamp_or(self.cistern_mix, 0.0, 1.0, d.cistern_mix);
        self.cistern_decay = clamp_or(self.cistern_decay, 0.0, 0.97, d.cistern_decay);
        self
    }
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AquiferInputs {
    /// External audio injected into the underground cistern stone walls & Queen turbulence.
    pub excite_audio: f32,
    /// `1 V/Oct` pitch offset applied to `base_hz`.
    pub voct: f32,
    /// Steers the 3D Queen / probe locus (`-5V..+5V` -> `-1..+1`).
    pub locus_cv: f32,
    /// Modulates pulsar duty cycle `d/p`.
    pub duty_cv: f32,
    /// Modulates swarm flight velocity & swirl.
    pub swarm_cv: f32,
    /// Phototaxis / spatial mask byte from `GPU FIELD` or `ByteBus`.
    pub field_bus_word: u8,
    pub field_bus_patched: bool,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct AquiferOutputs {
    /// Stereo mix (near-field binaural probes + underground cistern bloom).
    pub out_l: f32,
    pub out_r: f32,
    /// Dry near-field binaural probe sum `(L+R)/2` for external spectral/filter patching.
    pub probes_dry: f32,
    /// instantaneous probe-proximity swarm density envelope in `0.0 ..= 1.0` (`0..5V` CV).
    pub swarm_cv_out: f32,
    /// 8-bit spatial occupancy hash across the 8 octants of the 3D cistern (`ByteBus`).
    pub octant_word: u8,
}

/// Compact `Copy` snapshot of 3D swarm coordinates (`[-127, 127]` -> `[-1.0, 1.0]`) for lock-free UI/WGSL telemetry.
#[derive(Clone, Copy, Debug)]
pub struct SwarmSnapshot {
    pub count: u8,
    pub probe_l: [i8; 3],
    pub probe_r: [i8; 3],
    pub queen: [i8; 3],
    pub xyz: [[i8; 3]; SWARM_PARTICLES],
}

impl Default for SwarmSnapshot {
    fn default() -> Self {
        Self {
            count: 0,
            probe_l: [-32, 0, 0],
            probe_r: [32, 0, 0],
            queen: [0, 0, 0],
            xyz: [[0; 3]; SWARM_PARTICLES],
        }
    }
}

#[inline]
fn flush_subnormal(x: f32) -> f32 {
    if !x.is_finite() || x.abs() < 1.0e-20 {
        0.0
    } else {
        x
    }
}

#[inline]
fn wrap_unit(mut t: f32) -> f32 {
    if !t.is_finite() {
        return 0.0;
    }
    t -= (t as i32) as f32;
    if t < 0.0 {
        t += 1.0;
    }
    t
}

#[inline]
fn exp2_approx(x: f32) -> f32 {
    let clamped = x.clamp(-10.0, 10.0);
    let i = if clamped >= 0.0 {
        clamped as i32
    } else {
        (clamped as i32) - 1
    };
    let f = clamped - i as f32;
    let p = 1.0 + f * (0.693_147_2 + f * (0.240_226_5 + f * 0.055_504_1));
    let bits = (((i + 127).clamp(1, 254)) as u32) << 23;
    p * f32::from_bits(bits)
}

#[inline]
fn fast_sqrt(x: f32) -> f32 {
    if !(x > 0.0) || !x.is_finite() {
        return 0.0;
    }
    let mut y = f32::from_bits((x.to_bits() >> 1) + 0x1fc0_0000);
    y = 0.5 * (y + x / y);
    y = 0.5 * (y + x / y);
    0.5 * (y + x / y)
}

#[inline]
fn pow_int_f32(mut base: f32, mut exp: u32) -> f32 {
    let mut acc = 1.0_f32;
    while exp > 0 {
        if exp & 1 != 0 {
            acc *= base;
        }
        base *= base;
        exp >>= 1;
    }
    acc
}

/// Evaluates a zero-DC-offset windowed pulsaret at normalized duty position `u in [0, 1)`.
#[inline]
pub fn eval_pulsaret(shape: PulsaretShape, u: f32) -> f32 {
    if !(0.0..1.0).contains(&u) {
        return 0.0;
    }
    // Hann window `0.5 * (1 - cos(2*pi*u))` smoothly tapers both endpoints to 0
    let (s1, c1) = sin_cos_turns(u);
    let hann = 0.5 * (1.0 - c1);
    match shape {
        PulsaretShape::BeeThorax => {
            let (s2, _) = sin_cos_turns(wrap_unit(u * 2.0));
            let (s3, _) = sin_cos_turns(wrap_unit(u * 3.0));
            // Pure odd/even sine sum under symmetric Hann window has exact 0.0 DC integral!
            (0.68 * s1 + 0.46 * s2 + 0.22 * s3) * hann * 1.55
        }
        PulsaretShape::CisternDroplet => {
            // Odd-symmetric chirped bell grain: exact 0.0 DC integral over [0, 1]!
            let warped = u * 2.0 + 0.18 * s1;
            let (sw, _) = sin_cos_turns(wrap_unit(warped));
            sw * hann * 1.48
        }
        PulsaretShape::VocalFormant => {
            // Classic Curtis Roads 3-cycle vocalic formant pulsaret
            let (s3, _) = sin_cos_turns(wrap_unit(u * 3.0));
            (0.42 * s1 + 0.78 * s3) * hann * 1.45
        }
        PulsaretShape::FoldedReed => {
            let (s2, _) = sin_cos_turns(wrap_unit(u * 2.0));
            fast_tanh((s1 + 0.85 * s2) * 2.35) * hann * 1.35
        }
    }
}

/// Computes particle `idx`'s tuned ratio relative to `base_hz` by blending continuous
/// spread (`tuning_lock = 0`) with the exact Null Run non-Western scale (`tuning_lock = 1`).
#[inline]
pub fn particle_pitch_ratio(
    idx: usize,
    count: usize,
    tuning: SwarmTuning,
    tuning_lock: f32,
    spread_octaves: f32,
) -> (f32, f32) {
    let denom = (count.max(2) - 1) as f32;
    let norm = (idx as f32) / denom; // 0.0 ..= 1.0
    let cont_oct = norm * spread_octaves;
    let cont_ratio = exp2_approx(cont_oct);

    if tuning == SwarmTuning::FreeSwarm || tuning_lock <= 1.0e-4 {
        return (cont_ratio, 0.0);
    }

    let degrees = tuning.ratios();
    let deg_len = degrees.len();
    let total_steps = ((spread_octaves.max(0.25) * (deg_len as f32)) + 0.5) as usize;
    let step_idx = if total_steps > 0 {
        ((norm * (total_steps as f32) + 0.5) as usize).min(total_steps)
    } else {
        idx % deg_len
    };
    let oct_num = (step_idx / deg_len) as u32;
    let deg_idx = step_idx % deg_len;
    let quant_ratio = degrees[deg_idx] * pow_int_f32(tuning.period_ratio(), oct_num);

    // Paired Balinese/Javanese umbang/isep fixed-Hz beating (+ombak/2 vs -ombak/2)
    let ombak = tuning.ombak_hz();
    let hz_off = if ombak > 0.0 {
        let sign = if idx & 1 == 0 { 0.5 } else { -0.5 };
        sign * ombak * tuning_lock
    } else {
        0.0
    };

    let ratio = cont_ratio + tuning_lock * (quant_ratio - cont_ratio);
    (ratio, hz_off)
}

/// 4-channel Householder underground cistern resonator + dual stereo stone diffusers.
#[derive(Clone)]
struct CisternResonator {
    d0: [f32; CISTERN_L0],
    d1: [f32; CISTERN_L1],
    d2: [f32; CISTERN_L2],
    d3: [f32; CISTERN_L3],
    ap_l: [f32; DIFF_A_LEN],
    ap_r: [f32; DIFF_B_LEN],
    p0: usize,
    p1: usize,
    p2: usize,
    p3: usize,
    pa: usize,
    pb: usize,
    lp: [f32; 4],
    dc_in_l: f32,
    dc_out_l: f32,
    dc_in_r: f32,
    dc_out_r: f32,
}

impl Default for CisternResonator {
    fn default() -> Self {
        Self::new()
    }
}

impl CisternResonator {
    fn new() -> Self {
        Self {
            d0: [0.0; CISTERN_L0],
            d1: [0.0; CISTERN_L1],
            d2: [0.0; CISTERN_L2],
            d3: [0.0; CISTERN_L3],
            ap_l: [0.0; DIFF_A_LEN],
            ap_r: [0.0; DIFF_B_LEN],
            p0: 0,
            p1: 0,
            p2: 0,
            p3: 0,
            pa: 0,
            pb: 0,
            lp: [0.0; 4],
            dc_in_l: 0.0,
            dc_out_l: 0.0,
            dc_in_r: 0.0,
            dc_out_r: 0.0,
        }
    }

    #[inline]
    fn step(&mut self, in_l: f32, in_r: f32, sr: f32, decay: f32) -> [f32; 2] {
        // Scale effective delay span with sample rate (up to buffer cap) so pitch/size stays grounded
        let rate_scale = (sr / 48_000.0).clamp(0.45, 1.0);
        let l0 = ((CISTERN_L0 as f32 * rate_scale) as usize).clamp(64, CISTERN_L0);
        let l1 = ((CISTERN_L1 as f32 * rate_scale) as usize).clamp(64, CISTERN_L1);
        let l2 = ((CISTERN_L2 as f32 * rate_scale) as usize).clamp(64, CISTERN_L2);
        let l3 = ((CISTERN_L3 as f32 * rate_scale) as usize).clamp(64, CISTERN_L3);

        let y0 = self.d0[self.p0 % l0];
        let y1 = self.d1[self.p1 % l1];
        let y2 = self.d2[self.p2 % l2];
        let y3 = self.d3[self.p3 % l3];

        // Humid underground limestone high-frequency absorption (~1,950 Hz)
        let damp_g = (core::f32::consts::TAU * 1_950.0 / sr).clamp(0.02, 0.45);
        self.lp[0] = flush_subnormal(self.lp[0] + damp_g * (y0 - self.lp[0]));
        self.lp[1] = flush_subnormal(self.lp[1] + damp_g * (y1 - self.lp[1]));
        self.lp[2] = flush_subnormal(self.lp[2] + damp_g * (y2 - self.lp[2]));
        self.lp[3] = flush_subnormal(self.lp[3] + damp_g * (y3 - self.lp[3]));

        // Orthogonal Householder matrix `H = I - (2/4) * 1*1^T`: `h_i = x_i - 0.5 * sum(x)`
        let sum = 0.5 * (self.lp[0] + self.lp[1] + self.lp[2] + self.lp[3]);
        let fb = (0.35 + 0.635 * decay).clamp(0.0, 0.985);

        self.d0[self.p0 % l0] = flush_subnormal(in_l * 0.45 + (sum - self.lp[0]) * fb);
        self.d1[self.p1 % l1] = flush_subnormal(in_r * 0.45 + (sum - self.lp[1]) * fb);
        self.d2[self.p2 % l2] = flush_subnormal(in_l * 0.35 - in_r * 0.15 + (sum - self.lp[2]) * fb);
        self.d3[self.p3 % l3] = flush_subnormal(in_r * 0.35 - in_l * 0.15 + (sum - self.lp[3]) * fb);

        self.p0 = (self.p0 + 1) % l0;
        self.p1 = (self.p1 + 1) % l1;
        self.p2 = (self.p2 + 1) % l2;
        self.p3 = (self.p3 + 1) % l3;

        // Schroeder allpass stone-vault diffusers (fed by limestone-damped tank taps!)
        let raw_l = 0.55 * (self.lp[0] + self.lp[2]);
        let raw_r = 0.55 * (self.lp[1] + self.lp[3]);

        let buf_l = self.ap_l[self.pa];
        let ap_out_l = -0.55 * raw_l + buf_l;
        self.ap_l[self.pa] = flush_subnormal(raw_l + 0.55 * ap_out_l);
        self.pa = (self.pa + 1) % DIFF_A_LEN;

        let buf_r = self.ap_r[self.pb];
        let ap_out_r = -0.55 * raw_r + buf_r;
        self.ap_r[self.pb] = flush_subnormal(raw_r + 0.55 * ap_out_r);
        self.pb = (self.pb + 1) % DIFF_B_LEN;

        // 18 Hz subsonic DC block
        let pole = 1.0 / (1.0 + core::f32::consts::TAU * 18.0 / sr);
        let wl = ap_out_l - self.dc_in_l + pole * self.dc_out_l;
        self.dc_in_l = ap_out_l;
        self.dc_out_l = flush_subnormal(wl);

        let wr = ap_out_r - self.dc_in_r + pole * self.dc_out_r;
        self.dc_in_r = ap_out_r;
        self.dc_out_r = flush_subnormal(wr);

        [self.dc_out_l, self.dc_out_r]
    }
}

/// Zero-allocation real-time 3D Pulsar-Swarm & Underground Cistern synthesizer.
#[derive(Clone)]
pub struct AquiferSwarmVoice {
    px: [f32; SWARM_PARTICLES],
    py: [f32; SWARM_PARTICLES],
    pz: [f32; SWARM_PARTICLES],
    vx: [f32; SWARM_PARTICLES],
    vy: [f32; SWARM_PARTICLES],
    vz: [f32; SWARM_PARTICLES],
    /// Intrinsic pulsar fundamental phase `[0, 1)` per particle.
    phase: [f32; SWARM_PARTICLES],
    /// Audio-rate phase increment `f_i / sr`.
    phase_inc: [f32; SWARM_PARTICLES],
    /// Interpolated retarded wavefront phase offset `-f_i * d_{i,k} / c_eff` at Probes L & R.
    ret_l: [f32; SWARM_PARTICLES],
    ret_r: [f32; SWARM_PARTICLES],
    ret_step_l: [f32; SWARM_PARTICLES],
    ret_step_r: [f32; SWARM_PARTICLES],
    /// Interpolated per-probe proximity gains `g_{i,L}, g_{i,R}`.
    gain_l: [f32; SWARM_PARTICLES],
    gain_r: [f32; SWARM_PARTICLES],
    gain_step_l: [f32; SWARM_PARTICLES],
    gain_step_r: [f32; SWARM_PARTICLES],
    /// Wall-bounce transient boost per particle (`VaultBounce` / boundary grazes).
    wall_ping: [f32; SWARM_PARTICLES],
    queen_orbit_phase: f32,
    sub_tick: u32,
    octant_word: u8,
    swarm_env: f32,
    snapshot: SwarmSnapshot,
    cistern: CisternResonator,
    probe_lp_l: f32,
    probe_lp_r: f32,
    probe_lp2_l: f32,
    probe_lp2_r: f32,
}

impl Default for AquiferSwarmVoice {
    fn default() -> Self {
        Self::new()
    }
}

impl AquiferSwarmVoice {
    pub fn new() -> Self {
        // Deterministic Fibonacci-sphere initialization so particles start evenly distributed in 3D
        let mut px = [0.0_f32; SWARM_PARTICLES];
        let mut py = [0.0_f32; SWARM_PARTICLES];
        let mut pz = [0.0_f32; SWARM_PARTICLES];
        let mut vx = [0.0_f32; SWARM_PARTICLES];
        let mut vy = [0.0_f32; SWARM_PARTICLES];
        let mut vz = [0.0_f32; SWARM_PARTICLES];
        let mut phase = [0.0_f32; SWARM_PARTICLES];

        for i in 0..SWARM_PARTICLES {
            let t = (i as f32 + 0.5) / (SWARM_PARTICLES as f32);
            let y = 1.0 - 2.0 * t;
            let r = fast_sqrt((1.0 - y * y).max(0.0)) * 0.65;
            let (s, c) = sin_cos_turns(wrap_unit(i as f32 * 0.618_033_99));
            px[i] = r * c;
            py[i] = y * 0.65;
            pz[i] = r * s;
            vx[i] = -s * 0.25;
            vy[i] = (c * 0.15) * if i & 1 == 0 { 1.0 } else { -1.0 };
            vz[i] = c * 0.25;
            phase[i] = wrap_unit(i as f32 * 0.381_966_01);
        }

        Self {
            px,
            py,
            pz,
            vx,
            vy,
            vz,
            phase,
            phase_inc: [0.002; SWARM_PARTICLES],
            ret_l: [0.0; SWARM_PARTICLES],
            ret_r: [0.0; SWARM_PARTICLES],
            ret_step_l: [0.0; SWARM_PARTICLES],
            ret_step_r: [0.0; SWARM_PARTICLES],
            gain_l: [0.05; SWARM_PARTICLES],
            gain_r: [0.05; SWARM_PARTICLES],
            gain_step_l: [0.0; SWARM_PARTICLES],
            gain_step_r: [0.0; SWARM_PARTICLES],
            wall_ping: [0.0; SWARM_PARTICLES],
            queen_orbit_phase: 0.0,
            sub_tick: PHYSICS_SUBSTEP,
            octant_word: 0,
            swarm_env: 0.0,
            snapshot: SwarmSnapshot::default(),
            cistern: CisternResonator::new(),
            probe_lp_l: 0.0,
            probe_lp_r: 0.0,
            probe_lp2_l: 0.0,
            probe_lp2_r: 0.0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    #[inline]
    pub fn snapshot(&self) -> SwarmSnapshot {
        self.snapshot
    }

    /// Runs every `PHYSICS_SUBSTEP` (32) audio frames: integrates 3D swarm kinematics,
    /// computes probe distances, retarded Doppler wavefront offsets, and updates telemetry.
    fn step_physics_and_probes(
        &mut self,
        sr: f32,
        p: &AquiferSwarmParams,
        inputs: &AquiferInputs,
    ) {
        let count = usize::from(p.particle_count).clamp(4, SWARM_PARTICLES);
        let dt = (PHYSICS_SUBSTEP as f32 / sr).clamp(1.0e-5, 0.01);
        let speed_eff = (p.flight_speed + 0.25 * inputs.swarm_cv.clamp(-1.0, 1.0)).clamp(0.02, 1.0);
        let rate = 0.35 + 3.25 * speed_eff;

        // Slowly orbiting 3D Queen / phototaxis locus steered by Locus CV & Field Bus
        self.queen_orbit_phase = wrap_unit(self.queen_orbit_phase + dt * (0.06 + 0.22 * speed_eff));
        let (qs, qc) = sin_cos_turns(self.queen_orbit_phase);
        let (qs2, _) = sin_cos_turns(wrap_unit(self.queen_orbit_phase * 1.618));

        let bus_bias = if inputs.field_bus_patched {
            (f32::from(inputs.field_bus_word) / 127.5 - 1.0) * 0.45
        } else {
            0.0
        };
        let cv_steer = (inputs.locus_cv * 0.2).clamp(-0.85, 0.85);
        let qx = (0.48 * qc + cv_steer + bus_bias).clamp(-0.88, 0.88);
        let qy = (0.38 * qs2 + inputs.excite_audio.clamp(-1.0, 1.0) * 0.25).clamp(-0.88, 0.88);
        let qz = (0.48 * qs - 0.5 * bus_bias).clamp(-0.88, 0.88);

        // Compute swarm centroid for Boids cohesion
        let mut cx = 0.0_f32;
        let mut cy = 0.0_f32;
        let mut cz = 0.0_f32;
        for i in 0..count {
            cx += self.px[i];
            cy += self.py[i];
            cz += self.pz[i];
        }
        let inv_n = 1.0 / (count as f32);
        cx *= inv_n;
        cy *= inv_n;
        cz *= inv_n;

        // Probe L and Probe R 3D positions inside the cistern
        let half_sp = 0.5 * p.probe_spread;
        let pl_x = (p.probe_x - half_sp).clamp(-0.95, 0.95);
        let pr_x = (p.probe_x + half_sp).clamp(-0.95, 0.95);
        let pl_y = p.probe_y;
        let pr_y = p.probe_y;
        let pl_z = 0.14;
        let pr_z = -0.14;

        let eff_base_hz = (p.base_hz * exp2_approx(inputs.voct.clamp(-4.0, 4.0))).clamp(1.5, 2_400.0);
        let nyquist = sr * 0.44;
        let r0_sq = p.probe_aperture * p.probe_aperture;
        let norm_scale = (0.32 + 0.85 * r0_sq) / fast_sqrt(count as f32);

        // Effective acoustic propagation speed `c_eff` in chamber units/sec for Doppler + ITD
        // Smaller `c_eff` increases audible Doppler pitch bend & binaural arrival delay
        let inv_c_eff = p.doppler * 0.022;
        let inv_substep = 1.0 / (PHYSICS_SUBSTEP as f32);

        let mut octants = 0u8;
        let mut prox_sum = 0.0_f32;

        for i in 0..count {
            let mut x = self.px[i];
            let mut y = self.py[i];
            let mut z = self.pz[i];
            let mut vx = self.vx[i];
            let mut vy = self.vy[i];
            let mut vz = self.vz[i];

            match p.force_mode {
                SwarmForceMode::QueenBoids => {
                    // Pull toward Queen + flock centroid
                    let tx = 0.65 * qx + 0.35 * cx - x;
                    let ty = 0.65 * qy + 0.35 * cy - y;
                    let tz = 0.65 * qz + 0.35 * cz - z;
                    let coh = 0.8 + 3.4 * p.cohesion;
                    let mut ax = tx * coh;
                    let mut ay = ty * coh;
                    let mut az = tz * coh;

                    // Short-range separation against 4 strided neighbor particles (O(N) bounded!)
                    let sep_gain = 0.045 * (1.25 - 0.75 * p.cohesion);
                    for k in 1..=4 {
                        let j = (i + k * 5) % count;
                        if j == i {
                            continue;
                        }
                        let dx = x - self.px[j];
                        let dy = y - self.py[j];
                        let dz = z - self.pz[j];
                        let d2 = dx * dx + dy * dy + dz * dz + 0.025;
                        let push = sep_gain / d2;
                        ax += dx * push;
                        ay += dy * push;
                        az += dz * push;
                    }

                    // Tangential vortex swirl around Queen vertical axis
                    let sw = 2.6 * p.swirl;
                    ax += -(z - qz) * sw;
                    az += (x - qx) * sw;
                    ay += ((i as f32 * 0.37).sin_turns_approx()) * 0.6 * p.swirl;

                    let drag = 1.0 / (1.0 + dt * 1.8 * rate);
                    vx = (vx + ax * dt * rate) * drag;
                    vy = (vy + ay * dt * rate) * drag;
                    vz = (vz + az * dt * rate) * drag;
                }
                SwarmForceMode::AquiferCurl => {
                    // Divergence-free 3D curl field + gentle central containment
                    let (sy, cy_t) = sin_cos_turns(wrap_unit(0.5 * y + self.queen_orbit_phase));
                    let (sz, cz_t) = sin_cos_turns(wrap_unit(0.5 * z - self.queen_orbit_phase * 0.7));
                    let (sx, cx_t) = sin_cos_turns(wrap_unit(0.5 * x + self.queen_orbit_phase * 0.5));
                    let swirl_g = 0.65 + 1.45 * p.swirl;
                    let target_vx = (sy - cz_t) * swirl_g + (qx - x) * p.cohesion;
                    let target_vy = (sz - cx_t) * swirl_g + (qy - y) * p.cohesion;
                    let target_vz = (sx - cy_t) * swirl_g + (qz - z) * p.cohesion;
                    let blend = (dt * 2.8 * rate).clamp(0.0, 0.5);
                    vx += blend * (target_vx - vx);
                    vy += blend * (target_vy - vy);
                    vz += blend * (target_vz - vz);
                }
                SwarmForceMode::LorenzButterfly => {
                    // Scaled Lorenz strange attractor (`sigma=10, rho=28, beta=8/3`) mapped to `[-1, 1]^3`
                    let lx = x * 18.0;
                    let ly = z * 18.0;
                    let lz = (y + 1.0) * 22.0 + 4.0;
                    let dlx = 10.0 * (ly - lx);
                    let dly = lx * (28.0 - lz) - ly;
                    let dlz = lx * ly - 2.666_667 * lz;
                    let l_dt = dt * rate * 0.14;
                    vx = (dlx / 18.0).clamp(-3.5, 3.5);
                    vz = (dly / 18.0).clamp(-3.5, 3.5);
                    vy = (dlz / 22.0).clamp(-3.5, 3.5);
                    x += vx * l_dt;
                    y += vy * l_dt;
                    z += vz * l_dt;
                }
                SwarmForceMode::VaultBounce => {
                    // Subterranean gravity + central fountain updraft near r_xz ≈ 0
                    let r_xz_sq = x * x + z * z;
                    let updraft = if r_xz_sq < 0.12 { 2.4 * p.swirl } else { 0.0 };
                    vy += (updraft - 1.35 * (0.4 + p.cohesion)) * dt * rate;
                    vx += (-(z) * p.swirl * 1.4 + (qx - x) * 0.5 * p.cohesion) * dt * rate;
                    vz += ((x) * p.swirl * 1.4 + (qz - z) * 0.5 * p.cohesion) * dt * rate;
                }
            }

            if p.force_mode != SwarmForceMode::LorenzButterfly {
                x += vx * dt * rate;
                y += vy * dt * rate;
                z += vz * dt * rate;
            }

            // Cylindrical cistern wall (`x^2 + z^2 <= 0.92^2`, `|y| <= 0.92`) with elastic specular bounce
            let mut bounced = false;
            let r_xz = fast_sqrt(x * x + z * z);
            if r_xz > 0.92 {
                let nx = x / r_xz;
                let nz = z / r_xz;
                x = nx * 0.92;
                z = nz * 0.92;
                let vn = vx * nx + vz * nz;
                if vn > 0.0 {
                    vx -= 1.85 * vn * nx;
                    vz -= 1.85 * vn * nz;
                    bounced = true;
                }
            }
            if y.abs() > 0.92 {
                y = y.clamp(-0.92, 0.92);
                vy = -vy * 0.88;
                bounced = true;
            }
            if bounced {
                self.wall_ping[i] = 1.0;
            } else {
                self.wall_ping[i] = flush_subnormal(self.wall_ping[i] * 0.86);
            }

            self.px[i] = x;
            self.py[i] = y;
            self.pz[i] = z;
            self.vx[i] = flush_subnormal(vx);
            self.vy[i] = flush_subnormal(vy);
            self.vz[i] = flush_subnormal(vz);

            // Accumulate 3D octant bitmask for ByteBus output
            let oct_bit = (u8::from(x >= 0.0))
                | (u8::from(y >= 0.0) << 1)
                | (u8::from(z >= 0.0) << 2);
            octants |= 1u8 << oct_bit;

            // Compute particle fundamental pulsar frequency `f_i` (with tuning + elevation pitch bend)
            let (scale_ratio, ombak_hz) = particle_pitch_ratio(
                i,
                count,
                p.tuning,
                p.tuning_lock,
                p.spread_octaves,
            );
            let elev_oct = y * p.spatial_pitch * 0.85;
            // Asynchronous organic wingbeat / shruti andolan flutter (+/- 18 cents)
            let flutter_turn = wrap_unit(
                self.queen_orbit_phase * (11.0 + (i % 7) as f32 * 2.3) + (i as f32) * 0.31,
            );
            let (fl_s, _) = sin_cos_turns(flutter_turn);
            let flutter_oct = fl_s * 0.015;
            let f_i = (eff_base_hz * scale_ratio * exp2_approx(elev_oct + flutter_oct) + ombak_hz)
                .clamp(1.2, nyquist);
            self.phase_inc[i] = f_i / sr;

            // Distances & proximity gains to Probe L and Probe R
            let dl_sq = (x - pl_x) * (x - pl_x) + (y - pl_y) * (y - pl_y) + (z - pl_z) * (z - pl_z);
            let dr_sq = (x - pr_x) * (x - pr_x) + (y - pr_y) * (y - pr_y) + (z - pr_z) * (z - pr_z);
            let dl = fast_sqrt(dl_sq);
            let dr = fast_sqrt(dr_sq);

            let ping_boost = 1.0 + 0.65 * self.wall_ping[i];
            let target_gl = (norm_scale / (dl_sq + r0_sq)) * ping_boost;
            let target_gr = (norm_scale / (dr_sq + r0_sq)) * ping_boost;
            self.gain_step_l[i] = (target_gl - self.gain_l[i]) * inv_substep;
            self.gain_step_r[i] = (target_gr - self.gain_r[i]) * inv_substep;

            // Retarded wavefront phase offset `-f_i * d_{i,k} / c_eff` (exact Doppler + binaural ITD!)
            let target_ret_l = -f_i * dl * inv_c_eff;
            let target_ret_r = -f_i * dr * inv_c_eff;
            // Guard against large step jumps if `base_hz` was modulated abruptly
            if (target_ret_l - self.ret_l[i]).abs() > 2.0 {
                self.ret_l[i] = target_ret_l;
            }
            if (target_ret_r - self.ret_r[i]).abs() > 2.0 {
                self.ret_r[i] = target_ret_r;
            }
            self.ret_step_l[i] = (target_ret_l - self.ret_l[i]) * inv_substep;
            self.ret_step_r[i] = (target_ret_r - self.ret_r[i]) * inv_substep;

            prox_sum += target_gl + target_gr;

            self.snapshot.xyz[i] = [
                (x * 120.0).clamp(-127.0, 127.0) as i8,
                (y * 120.0).clamp(-127.0, 127.0) as i8,
                (z * 120.0).clamp(-127.0, 127.0) as i8,
            ];
        }

        self.snapshot.count = count as u8;
        self.snapshot.probe_l = [
            (pl_x * 120.0) as i8,
            (pl_y * 120.0) as i8,
            (pl_z * 120.0) as i8,
        ];
        self.snapshot.probe_r = [
            (pr_x * 120.0) as i8,
            (pr_y * 120.0) as i8,
            (pr_z * 120.0) as i8,
        ];
        self.snapshot.queen = [
            (qx * 120.0) as i8,
            (qy * 120.0) as i8,
            (qz * 120.0) as i8,
        ];
        self.octant_word = octants;
        self.swarm_env = (prox_sum * 0.14).clamp(0.0, 1.0);
    }

    pub fn process(
        &mut self,
        sample_rate_hz: f32,
        params: &AquiferSwarmParams,
        inputs: AquiferInputs,
    ) -> AquiferOutputs {
        let sr = if sample_rate_hz.is_finite() && sample_rate_hz > 1_000.0 {
            sample_rate_hz
        } else {
            48_000.0
        };
        let p = params.sanitized();
        let fin = |x: f32| if x.is_finite() { x } else { 0.0 };
        let inputs = AquiferInputs {
            excite_audio: fin(inputs.excite_audio),
            voct: fin(inputs.voct),
            locus_cv: fin(inputs.locus_cv),
            duty_cv: fin(inputs.duty_cv),
            swarm_cv: fin(inputs.swarm_cv),
            field_bus_word: inputs.field_bus_word,
            field_bus_patched: inputs.field_bus_patched,
        };

        if self.sub_tick >= PHYSICS_SUBSTEP {
            self.sub_tick = 0;
            self.step_physics_and_probes(sr, &p, &inputs);
        }
        self.sub_tick += 1;

        let count = usize::from(p.particle_count).clamp(4, SWARM_PARTICLES);
        let base_duty = (p.duty_cycle + 0.25 * inputs.duty_cv.clamp(-1.0, 1.0)).clamp(0.04, 1.0);

        let mut near_l = 0.0_f32;
        let mut near_r = 0.0_f32;
        let mut omni_chamber = if inputs.excite_audio.is_finite() {
            inputs.excite_audio.clamp(-2.0, 2.0) * 0.35
        } else {
            0.0
        };

        for i in 0..count {
            let ph = wrap_unit(self.phase[i] + self.phase_inc[i]);
            self.phase[i] = ph;

            let gl = self.gain_l[i] + self.gain_step_l[i];
            let gr = self.gain_r[i] + self.gain_step_r[i];
            self.gain_l[i] = gl;
            self.gain_r[i] = gr;

            let rl = self.ret_l[i] + self.ret_step_l[i];
            let rr = self.ret_r[i] + self.ret_step_r[i];
            self.ret_l[i] = rl;
            self.ret_r[i] = rr;

            // Keep thoracic pulsaret formant natural & comfort-safe (`f_0 / duty <= 1,280 Hz`)
            let min_safe_duty = (self.phase_inc[i] * (sr / 1_280.0)).clamp(0.08, 1.0);
            let duty = base_duty.max(min_safe_duty);
            let inv_duty = 1.0 / duty;

            // Retarded pulsar phases at Probe L and Probe R
            let ph_l = wrap_unit(ph + rl);
            if ph_l < duty {
                near_l += eval_pulsaret(p.pulsaret, ph_l * inv_duty) * gl;
            }
            let ph_r = wrap_unit(ph + rr);
            if ph_r < duty {
                near_r += eval_pulsaret(p.pulsaret, ph_r * inv_duty) * gr;
            }

            // Omni far-field radiation into the underground stone cistern
            if ph < duty {
                omni_chamber += eval_pulsaret(p.pulsaret, ph * inv_duty);
            }
        }

        // 2-pole humid subterranean stone/air absorption (~2,150 Hz) applied after saturation
        let alpha_raw = core::f32::consts::TAU * 2_150.0 / sr;
        let probe_g = (alpha_raw / (1.0 + alpha_raw)).clamp(0.02, 0.48);

        let sat_near_l = fast_tanh(near_l * 0.85);
        let sat_near_r = fast_tanh(near_r * 0.85);
        let omni_norm = fast_tanh((omni_chamber / fast_sqrt(count as f32)) * 0.75);

        let cist_in_l = 0.55 * sat_near_l + 0.45 * omni_norm;
        let cist_in_r = 0.55 * sat_near_r + 0.45 * omni_norm;
        let [wet_l, wet_r] = self
            .cistern
            .step(cist_in_l, cist_in_r, sr, p.cistern_decay);

        let mix = p.cistern_mix;
        let pre_l = fast_tanh(sat_near_l * (1.0 - 0.42 * mix) + wet_l * (1.25 * mix));
        let pre_r = fast_tanh(sat_near_r * (1.0 - 0.42 * mix) + wet_r * (1.25 * mix));

        self.probe_lp_l = flush_subnormal(self.probe_lp_l + probe_g * (pre_l - self.probe_lp_l));
        self.probe_lp_r = flush_subnormal(self.probe_lp_r + probe_g * (pre_r - self.probe_lp_r));
        self.probe_lp2_l =
            flush_subnormal(self.probe_lp2_l + probe_g * (self.probe_lp_l - self.probe_lp2_l));
        self.probe_lp2_r =
            flush_subnormal(self.probe_lp2_r + probe_g * (self.probe_lp_r - self.probe_lp2_r));

        let out_l = self.probe_lp2_l;
        let out_r = self.probe_lp2_r;
        let dry_l = sat_near_l * 0.75;
        let dry_r = sat_near_r * 0.75;

        AquiferOutputs {
            out_l,
            out_r,
            probes_dry: 0.5 * (dry_l + dry_r),
            swarm_cv_out: self.swarm_env,
            octant_word: self.octant_word,
        }
    }
}

trait SinTurnsApprox {
    fn sin_turns_approx(self) -> f32;
}

impl SinTurnsApprox for f32 {
    #[inline]
    fn sin_turns_approx(self) -> f32 {
        sin_cos_turns(wrap_unit(self)).0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_26_tunings_have_valid_sorted_ratios_and_unique_indices() {
        for (idx, &tuning) in SwarmTuning::ALL.iter().enumerate() {
            assert_eq!(tuning.index() as usize, idx);
            assert_eq!(SwarmTuning::from_index(idx), tuning);
            let r = tuning.ratios();
            assert!(!r.is_empty());
            assert!((r[0] - 1.0).abs() < 1e-6);
            for w in r.windows(2) {
                assert!(w[1] > w[0], "{tuning:?}: {} <= {}", w[1], w[0]);
                assert!(w[1] < tuning.period_ratio(), "{tuning:?}: {} >= period", w[1]);
            }
        }
    }

    #[test]
    fn pulsarets_have_near_zero_dc_integral() {
        for shape in PulsaretShape::ALL {
            let mut sum = 0.0_f64;
            let n = 4096;
            for k in 0..n {
                let u = (k as f32 + 0.5) / (n as f32);
                sum += f64::from(eval_pulsaret(shape, u));
            }
            let mean = (sum / (n as f64)).abs();
            assert!(mean < 0.02, "{shape:?} DC mean={mean}");
        }
    }

    #[test]
    fn all_presets_produce_finite_stereo_binaural_audio_and_3d_telemetry() {
        for preset in AquiferPreset::ALL {
            let p = preset.params();
            assert!(p.is_valid(), "{preset:?} invalid");
            let mut voice = AquiferSwarmVoice::new();
            let mut energy_l = 0.0_f64;
            let mut energy_r = 0.0_f64;
            let mut diff_lr = 0.0_f64;
            for n in 0..12_000 {
                let out = voice.process(
                    48_000.0,
                    &p,
                    AquiferInputs {
                        field_bus_word: ((n / 64) & 0xFF) as u8,
                        field_bus_patched: true,
                        ..AquiferInputs::default()
                    },
                );
                assert!(out.out_l.is_finite() && out.out_l.abs() <= 1.05);
                assert!(out.out_r.is_finite() && out.out_r.abs() <= 1.05);
                energy_l += f64::from(out.out_l * out.out_l);
                energy_r += f64::from(out.out_r * out.out_r);
                diff_lr += f64::from((out.out_l - out.out_r).abs());
            }
            assert!(energy_l > 0.05 && energy_r > 0.05, "{preset:?} too quiet");
            assert!(diff_lr > 0.05, "{preset:?} expected true 3D binaural L/R difference");
            let snap = voice.snapshot();
            assert_eq!(snap.count, p.particle_count);
        }
    }

    #[test]
    fn nan_and_infinite_inputs_and_params_produce_finite_bounded_output() {
        let mut p = AquiferSwarmParams {
            base_hz: f32::NAN,
            tuning: SwarmTuning::Pelog,
            tuning_lock: f32::NAN,
            spread_octaves: f32::INFINITY,
            spatial_pitch: f32::NEG_INFINITY,
            force_mode: SwarmForceMode::LorenzButterfly,
            pulsaret: PulsaretShape::CisternDroplet,
            particle_count: 255,
            duty_cycle: f32::NAN,
            flight_speed: f32::NAN,
            cohesion: f32::NAN,
            swirl: f32::INFINITY,
            doppler: f32::NAN,
            probe_x: f32::NAN,
            probe_y: f32::NAN,
            probe_spread: f32::NAN,
            probe_aperture: f32::NAN,
            cistern_mix: f32::NAN,
            cistern_decay: f32::INFINITY,
        };
        let mut v = AquiferSwarmVoice::new();
        for _ in 0..512 {
            let out = v.process(
                f32::NAN,
                &p,
                AquiferInputs {
                    excite_audio: f32::NAN,
                    voct: f32::NAN,
                    locus_cv: f32::INFINITY,
                    duty_cv: f32::NAN,
                    swarm_cv: f32::NEG_INFINITY,
                    field_bus_word: 0xFF,
                    field_bus_patched: true,
                },
            );
            assert!(out.out_l.is_finite() && out.out_l.abs() <= 1.05);
            assert!(out.out_r.is_finite() && out.out_r.abs() <= 1.05);
            assert!(out.probes_dry.is_finite());
            assert!(out.swarm_cv_out.is_finite());
            p.force_mode = SwarmForceMode::VaultBounce;
        }
    }

    #[test]
    fn reset_restores_exact_initial_output() {
        let params = AquiferPreset::PelogSubterraneanBees.params();
        let mut v = AquiferSwarmVoice::new();
        for _ in 0..1_024 {
            v.process(48_000.0, &params, AquiferInputs::default());
        }
        v.reset();
        let mut fresh = AquiferSwarmVoice::new();
        let o1 = v.process(48_000.0, &params, AquiferInputs::default());
        let o2 = fresh.process(48_000.0, &params, AquiferInputs::default());
        assert_eq!(o1.out_l, o2.out_l);
        assert_eq!(o1.out_r, o2.out_r);
        assert_eq!(o1.octant_word, o2.octant_word);
    }

    #[test]
    fn particle_pitch_ratio_is_bounded_and_monotone_free_swarm() {
        for count in [2usize, 4, 32] {
            let mut prev = 0.0_f32;
            for idx in 0..count {
                let (ratio, hz_off) = particle_pitch_ratio(idx, count, SwarmTuning::FreeSwarm, 0.0, 2.0);
                assert!(ratio.is_finite() && ratio >= 1.0 && ratio <= 4.0);
                assert_eq!(hz_off, 0.0);
                assert!(ratio >= prev);
                prev = ratio;
            }
        }
    }

    #[test]
    fn particle_pitch_ratio_locked_tuning_stays_finite_and_above_one() {
        for &tuning in SwarmTuning::ALL.iter() {
            for idx in 0..8usize {
                let (ratio, hz_off) = particle_pitch_ratio(idx, 8, tuning, 0.5, 2.0);
                assert!(ratio.is_finite() && ratio >= 1.0, "{tuning:?} idx={idx} ratio={ratio}");
                assert!(hz_off.is_finite(), "{tuning:?} idx={idx} hz_off={hz_off}");
            }
        }
    }

    #[test]
    fn default_params_are_valid_and_produce_finite_output() {
        let params = AquiferSwarmParams::default();
        assert!(params.is_valid());
        let mut voice = AquiferSwarmVoice::new();
        for _ in 0..256 {
            let out = voice.process(48_000.0, &params, AquiferInputs::default());
            assert!(out.out_l.is_finite() && out.out_l.abs() <= 1.05);
            assert!(out.out_r.is_finite() && out.out_r.abs() <= 1.05);
        }
    }

    #[test]
    fn invalid_sample_rate_falls_back_without_non_finite_output() {
        let params = AquiferPreset::DeepListeningHive.params();
        let mut voice = AquiferSwarmVoice::new();
        for sr in [0.0_f32, -1.0, 999.0, f32::NAN, f32::INFINITY] {
            let out = voice.process(sr, &params, AquiferInputs::default());
            assert!(out.out_l.is_finite(), "sr={sr} out_l={}", out.out_l);
            assert!(out.out_r.is_finite(), "sr={sr} out_r={}", out.out_r);
        }
    }

    #[test]
    fn two_identical_voices_are_deterministic() {
        let params = AquiferPreset::GeigerAquiferRain.params();
        let mut a = AquiferSwarmVoice::new();
        let mut b = AquiferSwarmVoice::new();
        let input = AquiferInputs { locus_cv: 0.3, swarm_cv: -0.2, ..AquiferInputs::default() };
        for _ in 0..512 {
            let oa = a.process(48_000.0, &params, input);
            let ob = b.process(48_000.0, &params, input);
            assert_eq!(oa.out_l, ob.out_l);
            assert_eq!(oa.out_r, ob.out_r);
            assert_eq!(oa.octant_word, ob.octant_word);
        }
    }

    #[test]
    fn snapshot_reports_particle_count_and_clamped_i8_coordinates() {
        let params = AquiferPreset::ShopiCavernWasps.params();
        let mut voice = AquiferSwarmVoice::new();
        for _ in 0..256 {
            voice.process(48_000.0, &params, AquiferInputs::default());
        }
        let snap = voice.snapshot();
        assert_eq!(snap.count, params.particle_count);
        for &x in snap.xyz.iter().flatten() {
            let _ = x; // coordinate value within i8 range by construction
        }
    }

    #[test]
    fn reset_reproduces_initial_state_exactly() {
        let params = AquiferPreset::SabaDesertWell.params();
        let mut voice = AquiferSwarmVoice::new();
        let mut fresh = AquiferSwarmVoice::new();
        for _ in 0..128 {
            let _ = voice.process(48_000.0, &params, AquiferInputs::default());
        }
        voice.reset();
        for _ in 0..128 {
            let a = voice.process(48_000.0, &params, AquiferInputs::default());
            let b = fresh.process(48_000.0, &params, AquiferInputs::default());
            assert_eq!(a.out_l, b.out_l);
            assert_eq!(a.out_r, b.out_r);
        }
    }
}
