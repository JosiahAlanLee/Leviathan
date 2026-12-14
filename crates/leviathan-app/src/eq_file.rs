use leviathan_core::NUM_LANES;
use leviathan_dsp::eq::{EqBand, EqSettings, MixerEq, EQ_BANDS};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(remote = "EqBand")]
struct EqBandDef {
    enabled: bool,
    hz: f32,
    gain_db: f32,
    q: f32,
    #[serde(default)]
    steep: bool,
}

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(transparent)]
struct StoredBand(#[serde(with = "EqBandDef")] EqBand);

#[derive(Clone, Copy, Serialize, Deserialize)]
#[serde(default)]
struct StoredEq {
    enabled: bool,
    bands: [StoredBand; EQ_BANDS],
}

impl Default for StoredEq {
    fn default() -> Self {
        Self::from(EqSettings::default())
    }
}

impl From<EqSettings> for StoredEq {
    fn from(eq: EqSettings) -> Self {
        Self {
            enabled: eq.enabled,
            bands: eq.bands.map(StoredBand),
        }
    }
}

impl From<StoredEq> for EqSettings {
    fn from(eq: StoredEq) -> Self {
        Self {
            enabled: eq.enabled,
            bands: eq.bands.map(|band| band.0),
        }
    }
}

// Use the same on-disk band representation for the bus editor.
pub(crate) mod strip {
    use super::*;

    pub(crate) fn is_default(eq: &EqSettings) -> bool { *eq == EqSettings::default() }

    pub(crate) fn serialize<S: serde::Serializer>(eq: &EqSettings, s: S) -> Result<S::Ok, S::Error> {
        StoredEq::from(*eq).serialize(s)
    }

    pub(crate) fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<EqSettings, D::Error> {
        StoredEq::deserialize(d).map(EqSettings::from)
    }
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct EqFile {
    master: StoredEq,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lanes: [StoredEq; NUM_LANES],
}

impl EqFile {
    pub(crate) fn is_default(&self) -> bool {
        MixerEq::from(self) == MixerEq::default()
    }
}

impl From<&EqFile> for MixerEq {
    fn from(file: &EqFile) -> Self {
        Self {
            master: file.master.into(),
            lanes: file.lanes.map(EqSettings::from),
        }
    }
}

impl From<MixerEq> for EqFile {
    fn from(eq: MixerEq) -> Self {
        Self {
            master: eq.master.into(),
            lanes: eq.lanes.map(StoredEq::from),
        }
    }
}
