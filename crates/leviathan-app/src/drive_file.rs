// SPDX-License-Identifier: BSD-3-Clause
use leviathan_core::NUM_LANES;
use leviathan_dsp::drive::{MixerDrive, Mode, Oversampling, Params};
use leviathan_dsp::patchbay::LaneReturnMode;
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize)]
#[serde(remote = "Mode", rename_all = "snake_case")]
enum ModeDef {
    Tape,
    Tube,
    Diode,
    Fold,
    Crush,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Oversampling", rename_all = "snake_case")]
enum OversamplingDef {
    X1,
    X2,
    X4,
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "Params", default)]
struct ParamsDef {
    drive_db: f32,
    #[serde(with = "ModeDef")]
    mode: Mode,
    bias: f32,
    tone: f32,
    mix: f32,
    output_db: f32,
    auto_gain: bool,
    #[serde(with = "OversamplingDef")]
    oversampling: Oversampling,
}

impl Default for ParamsDef {
    fn default() -> Self {
        let Params {
            drive_db,
            mode,
            bias,
            tone,
            mix,
            output_db,
            auto_gain,
            oversampling,
        } = Params::default();
        Self {
            drive_db,
            mode,
            bias,
            tone,
            mix,
            output_db,
            auto_gain,
            oversampling,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredDrive(#[serde(with = "ParamsDef")] pub Params);

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct DriveFile {
    master: StoredDrive,
    echo: StoredDrive,
    #[serde(deserialize_with = "leviathan_core::lane_serde::deserialize")]
    lanes: [StoredDrive; NUM_LANES],
}

impl DriveFile {
    pub(crate) fn is_default(&self) -> bool {
        MixerDrive::from(self) == MixerDrive::default()
    }
}

impl From<&DriveFile> for MixerDrive {
    fn from(file: &DriveFile) -> Self {
        Self {
            master: file.master.0,
            echo: file.echo.0,
            lanes: file.lanes.map(|params| params.0),
        }
    }
}

impl From<MixerDrive> for DriveFile {
    fn from(settings: MixerDrive) -> Self {
        Self {
            master: StoredDrive(settings.master),
            echo: StoredDrive(settings.echo),
            lanes: settings.lanes.map(StoredDrive),
        }
    }
}

#[derive(Serialize, Deserialize)]
#[serde(remote = "LaneReturnMode", rename_all = "snake_case")]
enum ReturnModeDef {
    Auto,
    Sum,
    Replace,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct StoredReturnMode(#[serde(with = "ReturnModeDef")] pub LaneReturnMode);
