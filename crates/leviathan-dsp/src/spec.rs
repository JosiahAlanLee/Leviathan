use crate::{MachineKind, MACHINE_COUNT};
use leviathan_core::{SoundLock, NUM_LANES, SOUND_PARAMS};

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParamSpec {
    pub name: &'static str,
    pub default: f32,
}

impl ParamSpec {
    pub const fn new(name: &'static str, default: f32) -> Self {
        Self { name, default }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MachineSpec {
    pub kind: MachineKind,
    pub id: u8,
    pub slug: &'static str,
    pub badge: &'static str,
    pub name: &'static str,
    pub params: [ParamSpec; SOUND_PARAMS],
}

impl MachineSpec {
    #[inline]
    pub const fn default_params(&self) -> [f32; SOUND_PARAMS] {
        [
            self.params[0].default,
            self.params[1].default,
            self.params[2].default,
            self.params[3].default,
            self.params[4].default,
            self.params[5].default,
            self.params[6].default,
            self.params[7].default,
        ]
    }
}

pub const MACHINE_SPECS: [MachineSpec; MACHINE_COUNT] = [
    MachineSpec {
        kind: MachineKind::KickDrum,
        id: 0,
        slug: "kick",
        badge: "KICK",
        name: "Kick Drum",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Drive", 0.35),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("Resonance", 0.50),
            ParamSpec::new("Punch", 0.50),
            ParamSpec::new("Aux 5", 0.50),
            ParamSpec::new("Aux 6", 0.50),
            ParamSpec::new("Aux 7", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::FourOpFm,
        id: 1,
        slug: "fm4",
        badge: "FM4",
        name: "4-Op FM",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("FmIndex", 0.35),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("Alg(0-3)", 0.28),
            ParamSpec::new("C:M Ratio", 0.45),
            ParamSpec::new("ModDecay", 0.28),
            ParamSpec::new("Op4 Fbk", 0.20),
            ParamSpec::new("Detune", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::SubBass,
        id: 2,
        slug: "sub",
        badge: "SUB",
        name: "Sub Bass",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Drive", 0.50),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("Resonance", 0.50),
            ParamSpec::new("Aux 4", 0.50),
            ParamSpec::new("Aux 5", 0.50),
            ParamSpec::new("Aux 6", 0.50),
            ParamSpec::new("Aux 7", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::NoiseWash,
        id: 3,
        slug: "air",
        badge: "AIR",
        name: "Noise Wash",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Level", 0.50),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("Resonance", 0.50),
            ParamSpec::new("Aux 4", 0.50),
            ParamSpec::new("Aux 5", 0.50),
            ParamSpec::new("Aux 6", 0.50),
            ParamSpec::new("Aux 7", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::VarSampler,
        id: 4,
        slug: "smpl",
        badge: "SMPL",
        name: "VarSampler",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("ChipClk", 0.42),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("WaveBank", 0.50),
            ParamSpec::new("LpStart", 0.00),
            ParamSpec::new("LpWindow", 0.85),
            ParamSpec::new("LpScan", 0.15),
            ParamSpec::new("Mode/Bit", 0.55),
        ],
    },
    MachineSpec {
        kind: MachineKind::AcidLead,
        id: 5,
        slug: "acid",
        badge: "ACID",
        name: "Acid Lead",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Drive", 0.50),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("Resonance", 0.50),
            ParamSpec::new("Aux 4", 0.50),
            ParamSpec::new("Aux 5", 0.50),
            ParamSpec::new("Aux 6", 0.50),
            ParamSpec::new("Aux 7", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::ChordStab,
        id: 6,
        slug: "chrd",
        badge: "CHRD",
        name: "Chord Stab",
        params: [
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Spread", 0.50),
            ParamSpec::new("Cutoff", 0.50),
            ParamSpec::new("Resonance", 0.50),
            ParamSpec::new("Aux 4", 0.50),
            ParamSpec::new("Aux 5", 0.50),
            ParamSpec::new("Aux 6", 0.50),
            ParamSpec::new("Aux 7", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::CzPhaseDist,
        id: 7,
        slug: "czpd",
        badge: "CZPD",
        name: "CZ Phase Distortion",
        params: [
            ParamSpec::new("Wave A", 0.06),
            ParamSpec::new("Wave B / Mix", 0.38),
            ParamSpec::new("DCW Depth", 0.72),
            ParamSpec::new("DCW Decay", 0.34),
            ParamSpec::new("Amp Attack", 0.08),
            ParamSpec::new("Amp Release", 0.28),
            ParamSpec::new("Ring / Noise", 0.0),
            ParamSpec::new("Detune", 0.55),
        ],
    },
    MachineSpec {
        kind: MachineKind::PolivoksSub,
        id: 8,
        slug: "pvx2",
        badge: "PVX2",
        name: "Polivoks Subtractive",
        params: [
            ParamSpec::new("Osc Wave / Mix", 0.34),
            ParamSpec::new("Detune / Interval", 0.53),
            ParamSpec::new("Cross-FM / Sync", 0.21),
            ParamSpec::new("Cutoff", 0.37),
            ParamSpec::new("Resonance", 0.62),
            ParamSpec::new("LP/BP & Drive", 0.25),
            ParamSpec::new("Env Mod", 0.65),
            ParamSpec::new("Decay", 0.36),
        ],
    },
    MachineSpec {
        kind: MachineKind::VastFunSynth,
        id: 9,
        slug: "vast",
        badge: "VAST",
        name: "VAST FUN Synth",
        params: [
            ParamSpec::new("Algorithm", 0.12),
            ParamSpec::new("Warp / Drive", 0.32),
            ParamSpec::new("FUN Equation", 0.1),
            ParamSpec::new("FUN Depth", 0.45),
            ParamSpec::new("LFO Rate", 0.28),
            ParamSpec::new("Cutoff", 0.56),
            ParamSpec::new("Resonance", 0.33),
            ParamSpec::new("Amp Decay", 0.48),
        ],
    },
    MachineSpec {
        kind: MachineKind::ElectroPerc,
        id: 10,
        slug: "perc",
        badge: "PERC",
        name: "Electro Percussion",
        params: [
            ParamSpec::new("Decay", 0.32),
            ParamSpec::new("Mode", 0.10),
            ParamSpec::new("BodyTune", 0.45),
            ParamSpec::new("Snappy", 0.55),
            ParamSpec::new("MetalSpread", 0.50),
            ParamSpec::new("BandTone", 0.58),
            ParamSpec::new("Drive", 0.30),
            ParamSpec::new("PitchEnv", 0.40),
        ],
    },
    MachineSpec {
        kind: MachineKind::WestCoastLpg,
        id: 11,
        slug: "west",
        badge: "WEST",
        name: "West Coast LPG",
        params: [
            ParamSpec::new("VactrolDecay", 0.40),
            ParamSpec::new("FoldDrive", 0.35),
            ParamSpec::new("Symmetry", 0.50),
            ParamSpec::new("TzfmDepth", 0.25),
            ParamSpec::new("ModRatio", 0.50),
            ParamSpec::new("RingMix", 0.00),
            ParamSpec::new("LpgMode", 0.50),
            ParamSpec::new("Strike", 0.60),
        ],
    },
    MachineSpec {
        kind: MachineKind::OtisTranswave,
        id: 12,
        slug: "otis",
        badge: "OTIS",
        name: "OTIS Transwave",
        params: [
            ParamSpec::new("Decay", 0.48),
            ParamSpec::new("TableSel", 0.00),
            ParamSpec::new("FramePos", 0.20),
            ParamSpec::new("ScanDepth", 0.55),
            ParamSpec::new("K1Cutoff", 0.65),
            ParamSpec::new("K2Reso", 0.30),
            ParamSpec::new("FixedGrit", 0.25),
            ParamSpec::new("LoopMode", 0.50),
        ],
    },
    MachineSpec {
        kind: MachineKind::ByteBusR2r,
        id: 13,
        slug: "bbus",
        badge: "BBUS",
        name: "ByteBus FIR / R-2R",
        params: [
            ParamSpec::new("Decay", 0.38),
            ParamSpec::new("BusMask", 0.45),
            ParamSpec::new("FirTilt", 0.30),
            ParamSpec::new("R2rSkew", 0.20),
            ParamSpec::new("ClockHold", 0.15),
            ParamSpec::new("Cutoff", 0.60),
            ParamSpec::new("SlewGlitch", 0.30),
            ParamSpec::new("SubBit", 0.35),
        ],
    },
    MachineSpec {
        kind: MachineKind::OtisTwin,
        id: 14,
        slug: "otis2",
        badge: "OT2",
        name: "OTIS Twin / Series",
        params: [
            ParamSpec::new("Decay", 0.48),
            ParamSpec::new("TableSel", 0.00),
            ParamSpec::new("FramePos", 0.20),
            ParamSpec::new("ScanDepth", 0.55),
            ParamSpec::new("FilterF1", 0.68),
            ParamSpec::new("FilterF2", 0.35),
            ParamSpec::new("TwinSpread", 0.42),
            ParamSpec::new("ModeGrit", 0.45),
        ],
    },
    MachineSpec {
        kind: MachineKind::Fs77FormantFm,
        id: 15,
        slug: "fs77",
        badge: "FS77",
        name: "FS77 Formant FM",
        params: [
            ParamSpec::new("Decay", 0.45),
            ParamSpec::new("FmIndex", 0.38),
            ParamSpec::new("WaveRcm", 0.25),
            ParamSpec::new("FormantHz", 0.42),
            ParamSpec::new("SkirtUnv", 0.30),
            ParamSpec::new("AlgRatio", 0.35),
            ParamSpec::new("FilterCut", 0.68),
            ParamSpec::new("ResoDac", 0.32),
        ],
    },
    MachineSpec {
        kind: MachineKind::VastTriple,
        id: 16,
        slug: "k26",
        badge: "K26",
        name: "K26 Triple VAST",
        params: [
            ParamSpec::new("Decay", 0.48),
            ParamSpec::new("SourceKey", 0.25),
            ParamSpec::new("PreTilt", 0.52),
            ParamSpec::new("TripleAlg", 0.30),
            ParamSpec::new("FunEq", 0.35),
            ParamSpec::new("FunDepth", 0.46),
            ParamSpec::new("PostCut", 0.64),
            ParamSpec::new("PostReso", 0.36),
        ],
    },
    MachineSpec {
        kind: MachineKind::OtisKit,
        id: 17,
        slug: "okit",
        badge: "OKIT",
        name: "OtisKit",
        params: [
            ParamSpec::new("Slot offset", 0.5),
            ParamSpec::new("Tune offset", 0.5),
            ParamSpec::new("Decay offset", 0.5),
            ParamSpec::new("Filter offset", 0.5),
            ParamSpec::new("Start offset", 0.5),
            ParamSpec::new("Reverse flip", 0.5),
            ParamSpec::new("Clock offset", 0.5),
            ParamSpec::new("Level offset", 0.5),
        ],
    },
    MachineSpec {
        kind: MachineKind::AnalogDrum,
        id: 18,
        slug: "anadrum",
        badge: "ANDR",
        name: "Analog Drum",
        params: [
            ParamSpec::new("Tune", 0.5),
            ParamSpec::new("Sweep", 0.5),
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Noise", 0.25),
            ParamSpec::new("Drive", 0.25),
            ParamSpec::new("Tone", 0.5),
            ParamSpec::new("Punch", 0.5),
            ParamSpec::new("Body", 0.5),
        ],
    },
    MachineSpec {
        kind: MachineKind::DigitalWave,
        id: 19,
        slug: "digiwave",
        badge: "DGWV",
        name: "Digital Wave",
        params: [
            ParamSpec::new("Wave", 0.0),
            ParamSpec::new("Fold", 0.0),
            ParamSpec::new("Bits", 0.75),
            ParamSpec::new("Down", 0.0),
            ParamSpec::new("Decay", 0.4),
            ParamSpec::new("Filter", 0.5),
            ParamSpec::new("Detune", 0.0),
            ParamSpec::new("Drive", 0.25),
        ],
    },
    MachineSpec {
        kind: MachineKind::FmPercussion,
        id: 20,
        slug: "fmperc",
        badge: "FMPC",
        name: "FM Percussion",
        params: [
            ParamSpec::new("Tune", 0.5),
            ParamSpec::new("Ratio", 0.5),
            ParamSpec::new("Index", 0.35),
            ParamSpec::new("Decay", 0.35),
            ParamSpec::new("Noise", 0.15),
            ParamSpec::new("Tone", 0.5),
            ParamSpec::new("Punch", 0.4),
            ParamSpec::new("Drive", 0.25),
        ],
    },
    MachineSpec {
        kind: MachineKind::Ensemble,
        id: 21,
        slug: "ens",
        badge: "ENS",
        name: "Ensemble",
        params: [
            ParamSpec::new("Wave", 0.0),
            ParamSpec::new("Spread", 0.45),
            ParamSpec::new("Rate", 0.25),
            ParamSpec::new("Depth", 0.35),
            ParamSpec::new("Decay", 0.4),
            ParamSpec::new("Tone", 0.6),
            ParamSpec::new("Bright", 0.3),
            ParamSpec::new("Drive", 0.15),
        ],
    },
    MachineSpec {
        kind: MachineKind::Bass,
        id: 22,
        slug: "bass",
        badge: "BASS",
        name: "Bass",
        params: [
            ParamSpec::new("Wave", 2.0 / 4.0),
            ParamSpec::new("Decay", 0.4),
            ParamSpec::new("Cutoff", 0.55),
            ParamSpec::new("Resonance", 0.3),
            ParamSpec::new("Punch", 0.55),
            ParamSpec::new("Drive", 0.2),
            ParamSpec::new("Sub", 0.4),
            ParamSpec::new("Detune", 0.15),
        ],
    },
    MachineSpec {
        kind: MachineKind::Sid,
        id: 23,
        slug: "sid",
        badge: "SID",
        name: "SID",
        params: [
            ParamSpec::new("Wave", 0.2),
            ParamSpec::new("Pulse", 0.5),
            ParamSpec::new("Cutoff", 0.6),
            ParamSpec::new("Resonance", 0.35),
            ParamSpec::new("Mode", 0.2),
            ParamSpec::new("Decay", 0.4),
            ParamSpec::new("Ring", 0.0),
            ParamSpec::new("Drive", 0.15),
        ],
    },
    MachineSpec {
        kind: MachineKind::DroidFoldedPhase,
        id: 24,
        slug: "droid_fold",
        badge: "DFLD",
        name: "Droid Folded Phase",
        params: droid_params("Knee", "Fold"),
    },
    MachineSpec {
        kind: MachineKind::DroidFm,
        id: 25,
        slug: "droid_fm",
        badge: "DFM2",
        name: "Droid Two-Op FM",
        params: droid_params("Index", "Ratio"),
    },
    MachineSpec {
        kind: MachineKind::DroidInharmonic,
        id: 26,
        slug: "droid_inharm",
        badge: "DINH",
        name: "Droid Inharmonic",
        params: droid_params("Partial 2", "Partial 3"),
    },
    MachineSpec {
        kind: MachineKind::DroidPhaseFeedback,
        id: 27,
        slug: "droid_feedback",
        badge: "DPFB",
        name: "Droid Phase Feedback",
        params: droid_params("Feedback", "Modulation"),
    },
    MachineSpec {
        kind: MachineKind::DroidResonator,
        id: 28,
        slug: "droid_resonator",
        badge: "DRES",
        name: "Droid Resonator Lattice",
        params: droid_graph_params("Attack", 0.1, "Release", 0.2),
    },
    MachineSpec {
        kind: MachineKind::DroidCoupledPhase,
        id: 29,
        slug: "droid_coupled",
        badge: "DCPH",
        name: "Droid Coupled Phase",
        params: droid_graph_params("Attack", 0.1, "Release", 0.2),
    },
    MachineSpec {
        kind: MachineKind::DroidNeural,
        id: 30,
        slug: "droid_neural",
        badge: "DNEU",
        name: "Droid Neural Spectrum",
        params: droid_graph_params("Mix", 1.0, "Release", 0.2),
    },
    MachineSpec {
        kind: MachineKind::DroidRecurrent,
        id: 31,
        slug: "droid_recurrent",
        badge: "DREC",
        name: "Droid Recurrent Spectrum",
        params: droid_graph_params("Mix", 1.0, "Depth", 96.0 / 127.0),
    },
    MachineSpec {
        kind: MachineKind::DroidGranular,
        id: 32,
        slug: "droid_granular",
        badge: "DGRN",
        name: "Droid Granular Memory",
        params: droid_graph_params("Read Bank", 0.0, "Reverse", 0.0),
    },
    MachineSpec {
        kind: MachineKind::DroidImprint,
        id: 33,
        slug: "droid_imprint",
        badge: "DIMP",
        name: "Droid Spectral Imprint",
        params: droid_graph_params("Read Bank", 0.0, "Release", 0.2),
    },
    MachineSpec {
        kind: MachineKind::Esq1Hybrid,
        id: 34,
        slug: "esq1",
        badge: "ESQ1",
        name: "ESQ-1 Hybrid",
        params: [
            ParamSpec::new("Cutoff", 0.5),
            ParamSpec::new("Reso", 0.2),
            ParamSpec::new("Wave 1", 0.0),
            ParamSpec::new("Osc2 Tune", 0.5),
            ParamSpec::new("XMod", 0.25),
            ParamSpec::new("Env Mod", 0.5),
            ParamSpec::new("Decay", 0.5),
            ParamSpec::new("LFO / Pan", 0.5),
        ],
    },
    MachineSpec {
        kind: MachineKind::Ion,
        id: 35,
        slug: "ion",
        badge: "ION",
        name: "Ion Virtual Analog",
        params: [
            ParamSpec::new("Decay", 0.5),
            ParamSpec::new("Cutoff", 0.5),
            ParamSpec::new("Resonance", 0.35),
            ParamSpec::new("Filter", 0.0),
            ParamSpec::new("Shape", 0.5),
            ParamSpec::new("FM", 0.0),
            ParamSpec::new("Drive", 0.2),
            ParamSpec::new("Filt Env", 0.5),
        ],
    },
    MachineSpec {
        kind: MachineKind::Gendyn,
        id: 36,
        slug: "gendyn",
        badge: "GEND",
        name: "GENDYN Stochastic Oscillator",
        params: [
            ParamSpec::new("Amp walk", 0.29),
            ParamSpec::new("Time walk", 0.32),
            ParamSpec::new("Memory", 0.52),
            ParamSpec::new("Amp law", 0.375),
            ParamSpec::new("Time law", 0.125),
            ParamSpec::new("Bus depth", 0.0),
            ParamSpec::new("Seed", 0.25),
            ParamSpec::new("Release", 0.25),
        ],
    },
    MachineSpec {
        kind: MachineKind::PrismHarp,
        id: 37,
        slug: "prism",
        badge: "HARP",
        name: "Prism Harp",
        params: [
            ParamSpec::new("Pluck", 0.28),
            ParamSpec::new("Decay", 0.64),
            ParamSpec::new("Bright", 0.58),
            ParamSpec::new("Bridge", 0.72),
            ParamSpec::new("Stiff", 0.06),
            ParamSpec::new("Octave", 0.50),
            ParamSpec::new("Damper", 0.0),
            ParamSpec::new("Level", 0.60),
        ],
    },
];

const fn droid_params(x_name: &'static str, y_name: &'static str) -> [ParamSpec; SOUND_PARAMS] {
    [
        ParamSpec::new(x_name, 32.0 / 127.0),
        ParamSpec::new(y_name, 45.0 / 127.0),
        ParamSpec::new("Attack", 0.1),
        ParamSpec::new("Release", 0.2),
        ParamSpec::new("Pitch Bend", 0.5),
        ParamSpec::new("Phase Mod", 0.5),
        ParamSpec::new("Amp Mod", 0.5),
        ParamSpec::new("Level", 0.7),
    ]
}

const fn droid_graph_params(
    p6_name: &'static str,
    p6_default: f32,
    p7_name: &'static str,
    p7_default: f32,
) -> [ParamSpec; SOUND_PARAMS] {
    [
        ParamSpec::new("X", 32.0 / 127.0),
        ParamSpec::new("Y", 45.0 / 127.0),
        ParamSpec::new("Z", 64.0 / 127.0),
        ParamSpec::new("W", 64.0 / 127.0),
        ParamSpec::new("Shaper", 0.0),
        ParamSpec::new("Filter", 0.0),
        ParamSpec::new(p6_name, p6_default),
        ParamSpec::new(p7_name, p7_default),
    ]
}

#[inline]
pub const fn machine_spec(kind: MachineKind) -> &'static MachineSpec {
    &MACHINE_SPECS[kind as usize]
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LanePatch {
    pub machine: MachineKind,
    pub params: [f32; SOUND_PARAMS],
}

impl LanePatch {
    #[inline]
    pub const fn for_machine(machine: MachineKind) -> Self {
        Self {
            machine,
            params: machine_spec(machine).default_params(),
        }
    }

    pub const fn for_machine_with_calibration(machine: MachineKind) -> Self {
        let mut patch = Self::for_machine(machine);
        match machine {
            MachineKind::VarSampler => {
                patch.params[3] = 0.35;
                patch.params[5] = 1.0;
            }
            MachineKind::CzPhaseDist => patch.params[7] = 0.5,
            MachineKind::PolivoksSub => patch.params[1] = 0.5,
            _ => {}
        }
        patch
    }

    #[inline]
    pub fn is_valid(&self) -> bool {
        let mut i = 0;
        while i < SOUND_PARAMS {
            let v = self.params[i];
            if !v.is_finite() || v < 0.0 || v > 1.0 {
                return false;
            }
            i += 1;
        }
        true
    }

    #[inline]
    pub fn sanitized(mut self) -> Self {
        let defaults = machine_spec(self.machine).default_params();
        let mut i = 0;
        while i < SOUND_PARAMS {
            let v = self.params[i];
            self.params[i] = if v.is_finite() {
                v.clamp(0.0, 1.0)
            } else {
                defaults[i]
            };
            i += 1;
        }
        self
    }

    #[inline]
    pub const fn step_base_params(&self, machine: MachineKind) -> [f32; SOUND_PARAMS] {
        if matches!(machine, MachineKind::OtisKit) && !matches!(self.machine, MachineKind::OtisKit) {
            machine_spec(machine).default_params()
        } else {
            self.params
        }
    }

    #[inline]
    pub const fn resolve_lock(&self, step_lock: &SoundLock) -> SoundLock {
        let machine = MachineKind::from_patch_and_lock(self, step_lock);
        step_lock.resolved_with_base(self.machine as i16, &self.step_base_params(machine))
    }
}

impl Default for LanePatch {
    fn default() -> Self {
        Self::for_machine(MachineKind::KickDrum)
    }
}

pub const DEFAULT_LANE_MACHINES: [MachineKind; NUM_LANES] = [
    MachineKind::KickDrum,
    MachineKind::FourOpFm,
    MachineKind::SubBass,
    MachineKind::NoiseWash,
    MachineKind::VarSampler,
    MachineKind::AcidLead,
    MachineKind::KickDrum,
    MachineKind::KickDrum,
];

pub const DEFAULT_LANE_PATCHES: [LanePatch; NUM_LANES] = {
    let mut patches = [LanePatch::for_machine(MachineKind::KickDrum); NUM_LANES];
    let mut lane = 0;
    while lane < NUM_LANES {
        patches[lane] = LanePatch::for_machine(DEFAULT_LANE_MACHINES[lane]);
        lane += 1;
    }
    patches
};

#[inline]
pub const fn default_lane_patches() -> [LanePatch; NUM_LANES] {
    DEFAULT_LANE_PATCHES
}
