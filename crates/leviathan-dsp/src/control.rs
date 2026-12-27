// SPDX-License-Identifier: BSD-3-Clause
//! Stable, typed native parameter addresses and allocation-free runtime overlays.
//!
//! IDs are a project-format contract. Never renumber or recycle one. Saved editor
//! settings remain the base; a ControlFrame is an ephemeral affine overlay.
//! Registered enum controls quantize after score and morph overlays; a module
//! may restart its owned state when its performance mode changes. Wiring,
//! sample import and buffer-rebuilding controls deliberately have no ID.
use leviathan_core::control::{ControlAction, ControlFrame, ControlTarget, ControlValue};
use leviathan_core::morph_compiled::{MorphInput, MorphLookup};
#[cfg(test)]
use leviathan_core::morph::MorphBank;
use crate::{aquifer_swarm::AquiferSwarmParams, dual_av_osc::DualAvOscParams,
    murzin_ans::AnsParams, bessel_membrane::MembraneParams, beater_impulse::BeaterParams,
    jungle_sampler::JungleLane, jungle_stretch::GateRelease,
    jungle_converter::ConverterModel, jungle_filter::FilterModel,
    patchbay::PatchModule, PercLaneMode, LaneChannel, LaneInsert, LanePatch};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterUpdate {
    /// Read live; a module may have an internal control rate or restart on a mode change.
    Continuous,
    /// A voice latches this setting at its next trigger.
    OnTrigger,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ParameterDescriptor {
    pub id: u16,
    pub key: &'static str,
    pub name: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
    pub default: f32,
    pub update: ParameterUpdate,
}

/// Validated finite affine evaluation. Identity avoids even a rounding change.
fn effective(base: f32, value: &ControlValue, descriptor: &ParameterDescriptor) -> f32 {
    if value.base_mix == 1.0 && value.offset == 0.0 { return base; }
    let result = base * value.base_mix + value.offset;
    if result.is_finite() { result.clamp(descriptor.min, descriptor.max) } else { base }
}

const ESQ1_DEFAULT: crate::esq1::Esq1Patch = crate::esq1::Esq1Preset::SizzlyPulseBass.patch();

const fn bus_parameter(id: u16, key: &'static str, name: &'static str, unit: &'static str,
    min: f32, max: f32, default: f32) -> ParameterDescriptor {
    ParameterDescriptor { id, key, name, unit, min, max, default, update: ParameterUpdate::Continuous }
}

/// Stable Master-domain IDs. Four controls per group followed by two per return.
pub const BUS_PARAMETERS: [ParameterDescriptor; 47] = [
    bus_parameter(0x8A0, "bus.a.level", "Group A level", "x", 0., 2., 1.),
    bus_parameter(0x8A1, "bus.a.balance", "Group A balance", "", -1., 1., 0.),
    bus_parameter(0x8A2, "bus.a.delay_send", "Group A delay send", "", 0., 1., 0.),
    bus_parameter(0x8A3, "bus.a.fx_send", "Group A FX send", "", 0., 1., 0.),
    bus_parameter(0x8A4, "bus.b.level", "Group B level", "x", 0., 2., 1.),
    bus_parameter(0x8A5, "bus.b.balance", "Group B balance", "", -1., 1., 0.),
    bus_parameter(0x8A6, "bus.b.delay_send", "Group B delay send", "", 0., 1., 0.),
    bus_parameter(0x8A7, "bus.b.fx_send", "Group B FX send", "", 0., 1., 0.),
    bus_parameter(0x8A8, "bus.c.level", "Group C level", "x", 0., 2., 1.),
    bus_parameter(0x8A9, "bus.c.balance", "Group C balance", "", -1., 1., 0.),
    bus_parameter(0x8AA, "bus.c.delay_send", "Group C delay send", "", 0., 1., 0.),
    bus_parameter(0x8AB, "bus.c.fx_send", "Group C FX send", "", 0., 1., 0.),
    bus_parameter(0x8AC, "bus.d.level", "Group D level", "x", 0., 2., 1.),
    bus_parameter(0x8AD, "bus.d.balance", "Group D balance", "", -1., 1., 0.),
    bus_parameter(0x8AE, "bus.d.delay_send", "Group D delay send", "", 0., 1., 0.),
    bus_parameter(0x8AF, "bus.d.fx_send", "Group D FX send", "", 0., 1., 0.),
    bus_parameter(0x8B0, "bus.delay.level", "Delay return level", "x", 0., 2., 1.),
    bus_parameter(0x8B1, "bus.delay.balance", "Delay return balance", "", -1., 1., 0.),
    bus_parameter(0x8B2, "bus.echo.level", "Echo / BEND return level", "x", 0., 2., 1.),
    bus_parameter(0x8B3, "bus.echo.balance", "Echo / BEND return balance", "", -1., 1., 0.),
    bus_parameter(0x8B4, "bus.ir.level", "Convolution return level", "x", 0., 2., 1.),
    bus_parameter(0x8B5, "bus.ir.balance", "Convolution return balance", "", -1., 1., 0.),
    bus_parameter(0x8B6, "bus.a.ir_send", "Group A convolution send", "", 0., 1., 0.),
    bus_parameter(0x8B7, "bus.b.ir_send", "Group B convolution send", "", 0., 1., 0.),
    bus_parameter(0x8B8, "bus.c.ir_send", "Group C convolution send", "", 0., 1., 0.),
    bus_parameter(0x8B9, "bus.d.ir_send", "Group D convolution send", "", 0., 1., 0.),
    bus_parameter(0x8BA, "bus.a.duck_depth", "Group A duck depth", "", 0., 1., 0.),
    bus_parameter(0x8BB, "bus.b.duck_depth", "Group B duck depth", "", 0., 1., 0.),
    bus_parameter(0x8BC, "bus.c.duck_depth", "Group C duck depth", "", 0., 1., 0.),
    bus_parameter(0x8BD, "bus.d.duck_depth", "Group D duck depth", "", 0., 1., 0.),
    bus_parameter(0x8BE, "bus.delay.duck_depth", "Delay return duck depth", "", 0., 1., 0.),
    bus_parameter(0x8BF, "bus.echo.duck_depth", "Echo / BEND return duck depth", "", 0., 1., 0.),
    bus_parameter(0x8C0, "bus.ir.duck_depth", "Convolution return duck depth", "", 0., 1., 0.),
    bus_parameter(0x8C1, "bus.a.ring_amount", "Group A resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C2, "bus.b.ring_amount", "Group B resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C3, "bus.c.ring_amount", "Group C resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C4, "bus.d.ring_amount", "Group D resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C5, "bus.delay.ring_amount", "Delay return resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C6, "bus.echo.ring_amount", "Echo / BEND return resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C7, "bus.ir.ring_amount", "Convolution return resonator amount", "x", 0., 2., 0.),
    bus_parameter(0x8C8, "bus.a.insert_mix", "Group A insert mix", "", 0., 1., 1.),
    bus_parameter(0x8C9, "bus.b.insert_mix", "Group B insert mix", "", 0., 1., 1.),
    bus_parameter(0x8CA, "bus.c.insert_mix", "Group C insert mix", "", 0., 1., 1.),
    bus_parameter(0x8CB, "bus.d.insert_mix", "Group D insert mix", "", 0., 1., 1.),
    bus_parameter(0x8CC, "bus.delay.insert_mix", "Delay return insert mix", "", 0., 1., 1.),
    bus_parameter(0x8CD, "bus.echo.insert_mix", "Echo / BEND return insert mix", "", 0., 1., 1.),
    bus_parameter(0x8CE, "bus.ir.insert_mix", "Convolution return insert mix", "", 0., 1., 1.),
];

pub const PARAMETERS: &[ParameterDescriptor] = &[
    ParameterDescriptor { id: 0x001, key: "voice.macro_0", name: "Macro 1", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x002, key: "voice.macro_1", name: "Macro 2", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x003, key: "voice.macro_2", name: "Macro 3", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x004, key: "voice.macro_3", name: "Macro 4", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x005, key: "voice.macro_4", name: "Macro 5", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x006, key: "voice.macro_5", name: "Macro 6", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x007, key: "voice.macro_6", name: "Macro 7", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x008, key: "voice.macro_7", name: "Macro 8", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x100, key: "aquifer.base_hz", name: "Root frequency", unit: "Hz", min: 2.0, max: 880.0, default: 130.8128, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x101, key: "aquifer.tuning_lock", name: "Tuning lock", unit: "", min: 0.0, max: 1.0, default: 0.92, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x102, key: "aquifer.spread_octaves", name: "Register spread", unit: "oct", min: 0.0, max: 3.0, default: 1.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x103, key: "aquifer.spatial_pitch", name: "Spatial pitch", unit: "", min: 0.0, max: 1.0, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x104, key: "aquifer.duty_cycle", name: "Pulsar duty", unit: "", min: 0.04, max: 1.0, default: 0.32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x105, key: "aquifer.flight_speed", name: "Flight speed", unit: "", min: 0.0, max: 1.0, default: 0.44, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x106, key: "aquifer.cohesion", name: "Cohesion", unit: "", min: 0.0, max: 1.0, default: 0.56, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x107, key: "aquifer.swirl", name: "Swirl", unit: "", min: 0.0, max: 1.0, default: 0.62, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x108, key: "aquifer.doppler", name: "Doppler", unit: "", min: 0.0, max: 1.0, default: 0.45, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x109, key: "aquifer.probe_x", name: "Probe X", unit: "", min: -0.9, max: 0.9, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x10A, key: "aquifer.probe_y", name: "Probe Y", unit: "", min: -0.9, max: 0.9, default: 0.08, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x10B, key: "aquifer.probe_spread", name: "Probe spacing", unit: "", min: 0.05, max: 0.95, default: 0.52, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x10C, key: "aquifer.probe_aperture", name: "Probe aperture", unit: "", min: 0.08, max: 1.0, default: 0.36, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x10D, key: "aquifer.cistern_mix", name: "Cistern mix", unit: "", min: 0.0, max: 1.0, default: 0.64, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x10E, key: "aquifer.cistern_decay", name: "Cistern decay", unit: "", min: 0.0, max: 0.97, default: 0.86, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1FF, key: "aquifer.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x200, key: "dual_av.base_hz", name: "Root frequency", unit: "Hz", min: 20.0, max: 2000.0, default: 110.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x201, key: "dual_av.ratio_b", name: "Oscillator B ratio", unit: "ratio", min: 0.125, max: 8.0, default: 1.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x202, key: "dual_av.spatial_m", name: "Plate mode M", unit: "", min: 1.0, max: 12.0, default: 3.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x203, key: "dual_av.spatial_n", name: "Plate mode N", unit: "", min: 1.0, max: 12.0, default: 5.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x204, key: "dual_av.cross_mod", name: "Cross modulation", unit: "", min: 0.0, max: 1.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x205, key: "dual_av.optic_fb", name: "Optical feedback", unit: "", min: 0.0, max: 1.0, default: 0.58, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x206, key: "dual_av.plate_persist", name: "Plate persistence", unit: "", min: 0.0, max: 0.96, default: 0.8, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x207, key: "dual_av.fb_warp", name: "Feedback warp", unit: "", min: -1.0, max: 1.0, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x208, key: "dual_av.probe_x", name: "Probe X", unit: "", min: -0.95, max: 0.95, default: 0.28, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x209, key: "dual_av.probe_y", name: "Probe Y", unit: "", min: -0.95, max: 0.95, default: -0.18, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x20A, key: "dual_av.scan_orbit", name: "Scan orbit", unit: "", min: 0.0, max: 1.0, default: 0.42, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x20B, key: "dual_av.plate_mix", name: "Plate mix", unit: "", min: 0.0, max: 1.0, default: 0.74, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x2FF, key: "dual_av.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x300, key: "ans.base_hz", name: "Root frequency", unit: "Hz", min: 32.0, max: 520.0, default: 110.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x301, key: "ans.scan_speed", name: "Scan speed", unit: "", min: -1.0, max: 1.0, default: 0.14, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x302, key: "ans.scan_pos", name: "Scan offset", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x303, key: "ans.stereo_slit", name: "Stereo slit", unit: "", min: 0.0, max: 1.0, default: 0.28, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x304, key: "ans.cell_slew", name: "Photocell inertia", unit: "", min: 0.0, max: 1.0, default: 0.58, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x305, key: "ans.lamp_drive", name: "Lamp drive", unit: "", min: 0.0, max: 1.0, default: 0.65, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x306, key: "ans.field_mask_mix", name: "Field mask mix", unit: "", min: 0.0, max: 1.0, default: 0.45, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: ANS_OUTPUT_GAIN, key: "ans.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x400, key: "jungle.anchor_rate", name: "Source speed", unit: "ratio", min: 0.0, max: 2.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x401, key: "jungle.pitch_ratio", name: "Grain pitch", unit: "ratio", min: 0.125, max: 8.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x402, key: "jungle.cycle_ms", name: "Grain cycle", unit: "ms", min: 2.5, max: 60.0, default: 10.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x403, key: "jungle.overlap", name: "Grain overlap", unit: "", min: 0.05, max: 0.5, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x404, key: "jungle.release_seconds", name: "Gate release", unit: "s", min: 0.0, max: 10.0, default: 0.03, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x405, key: "jungle.clock_hz", name: "S950 clock", unit: "Hz", min: 1000.0, max: 100000.0, default: 26000.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x406, key: "jungle.cutoff_hz", name: "Filter cutoff", unit: "Hz", min: 40.0, max: 20000.0, default: 9000.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x4FF, key: "jungle.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x500, key: "membrane.decay", name: "Membrane decay", unit: "", min: 0.0, max: 1.0, default: 0.34, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x501, key: "membrane.strike_radius", name: "Strike radius", unit: "", min: 0.0, max: 0.95, default: 0.36, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0x502, key: "membrane.strike_azimuth", name: "Strike azimuth", unit: "turn", min: 0.0, max: 1.0, default: 0.18, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0x503, key: "membrane.tension_glide", name: "Tension glide", unit: "", min: 0.0, max: 1.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x504, key: "membrane.snare_wire", name: "Snare wire", unit: "", min: 0.0, max: 1.0, default: 0.78, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x505, key: "membrane.shell_mix", name: "Shell mix", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x506, key: "membrane.shell_depth", name: "Shell depth", unit: "", min: 0.0, max: 1.0, default: 0.28, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x507, key: "membrane.shell_reflect", name: "Shell reflection", unit: "", min: -0.92, max: 0.92, default: -0.58, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x508, key: "membrane.air_cavity", name: "Air cavity", unit: "", min: 0.0, max: 1.0, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x509, key: "membrane.beater_hardness", name: "Beater hardness", unit: "", min: 0.0, max: 1.0, default: 0.8, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0x50A, key: "membrane.rim_asymmetry", name: "Rim asymmetry", unit: "", min: 0.0, max: 1.0, default: 0.16, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x50B, key: "membrane.sympathetic_gain", name: "Sympathetic excitation", unit: "", min: 0.0, max: 1.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x540, key: "membrane.base_hz", name: "Root frequency", unit: "Hz", min: 22.0, max: 1800.0, default: 180.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x5FF, key: "membrane.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x600, key: "beater.body_decay", name: "Body decay", unit: "", min: 0.0, max: 1.0, default: 0.48, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x601, key: "beater.click_window", name: "Click window", unit: "", min: 0.0, max: 1.0, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x602, key: "beater.alg_index", name: "Algebra index", unit: "", min: 0.0, max: 1.0, default: 0.68, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x603, key: "beater.mod_ratio", name: "Modulation ratio", unit: "", min: 0.0, max: 1.0, default: 0.38, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x604, key: "beater.pitch_sweep", name: "Pitch sweep", unit: "", min: 0.0, max: 1.0, default: 0.74, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x605, key: "beater.click_mix", name: "Click mix", unit: "", min: 0.0, max: 1.0, default: 0.52, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x606, key: "beater.body_character", name: "Body character", unit: "", min: 0.0, max: 1.0, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x607, key: "beater.feedback", name: "Feedback", unit: "", min: 0.0, max: 1.0, default: 0.34, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x640, key: "beater.base_hz", name: "Root frequency", unit: "Hz", min: 24.0, max: 3200.0, default: 55.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x6FF, key: "beater.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x700, key: "native_fm.op1.tl", name: "Operator 1 attenuation", unit: "register", min: 0.0, max: 127.0, default: 36.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x701, key: "native_fm.op2.tl", name: "Operator 2 attenuation", unit: "register", min: 0.0, max: 127.0, default: 6.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x702, key: "native_fm.op3.tl", name: "Operator 3 attenuation", unit: "register", min: 0.0, max: 127.0, default: 42.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x703, key: "native_fm.op4.tl", name: "Operator 4 attenuation", unit: "register", min: 0.0, max: 127.0, default: 12.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x710, key: "native_fm.op1.mul", name: "Operator 1 multiplier register", unit: "register", min: 0.0, max: 15.0, default: 2.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x711, key: "native_fm.op2.mul", name: "Operator 2 multiplier register", unit: "register", min: 0.0, max: 15.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x712, key: "native_fm.op3.mul", name: "Operator 3 multiplier register", unit: "register", min: 0.0, max: 15.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x713, key: "native_fm.op4.mul", name: "Operator 4 multiplier register", unit: "register", min: 0.0, max: 15.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x720, key: "native_fm.op1.ar", name: "Operator 1 attack rate", unit: "register", min: 0.0, max: 31.0, default: 31.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x721, key: "native_fm.op2.ar", name: "Operator 2 attack rate", unit: "register", min: 0.0, max: 31.0, default: 31.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x722, key: "native_fm.op3.ar", name: "Operator 3 attack rate", unit: "register", min: 0.0, max: 31.0, default: 31.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x723, key: "native_fm.op4.ar", name: "Operator 4 attack rate", unit: "register", min: 0.0, max: 31.0, default: 31.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x730, key: "native_fm.op1.d1r", name: "Operator 1 decay rate", unit: "register", min: 0.0, max: 31.0, default: 14.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x731, key: "native_fm.op2.d1r", name: "Operator 2 decay rate", unit: "register", min: 0.0, max: 31.0, default: 9.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x732, key: "native_fm.op3.d1r", name: "Operator 3 decay rate", unit: "register", min: 0.0, max: 31.0, default: 12.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x733, key: "native_fm.op4.d1r", name: "Operator 4 decay rate", unit: "register", min: 0.0, max: 31.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x740, key: "native_fm.op1.rr", name: "Operator 1 release rate", unit: "register", min: 0.0, max: 15.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x741, key: "native_fm.op2.rr", name: "Operator 2 release rate", unit: "register", min: 0.0, max: 15.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x742, key: "native_fm.op3.rr", name: "Operator 3 release rate", unit: "register", min: 0.0, max: 15.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x743, key: "native_fm.op4.rr", name: "Operator 4 release rate", unit: "register", min: 0.0, max: 15.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x750, key: "native_fm.feedback", name: "FM feedback", unit: "register", min: 0.0, max: 7.0, default: 2.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x7FF, key: "native_fm.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x800, key: "mixer.level", name: "Lane level", unit: "", min: 0.0, max: 1.25, default: crate::DEFAULT_LANE_CHANNELS[0].level, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x801, key: "mixer.pan", name: "Lane pan", unit: "", min: -1.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x802, key: "mixer.delay_send", name: "Lane delay send", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x803, key: "mixer.fx_send", name: "Lane FX send", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x810, key: "insert.mix", name: "Insert mix", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x811, key: "insert.rate", name: "Insert rate", unit: "", min: 0.0, max: 1.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x812, key: "insert.depth", name: "Insert depth", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x813, key: "insert.tone", name: "Insert tone", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x820, key: "master.delay_send", name: "Master delay send", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x821, key: "master.bend_shift", name: "BEND shift", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x822, key: "master.bend_feedback", name: "BEND feedback", unit: "", min: 0.0, max: 1.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x823, key: "master.bend_decay", name: "BEND decay", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x824, key: "master.bend_freeze", name: "BEND freeze", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: MASTER_SPACE_LEVEL, key: "master.space_level", name: "BEND Space level", unit: "x", min: 0.0, max: 4.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x830, key: "optical.gain", name: "Optical gain", unit: "", min: 0.0, max: 1.0, default: 0.8, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x831, key: "optical.scan_hz", name: "Optical scan rate", unit: "Hz", min: 20.0, max: 440.0, default: 100.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x832, key: "optical.tone_hz", name: "Optical tone", unit: "Hz", min: 250.0, max: 8000.0, default: 2000.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x833, key: "optical.slit_x", name: "Optical slit X", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x834, key: "optical.slit_spread", name: "Optical slit spread", unit: "", min: 0.0, max: 0.45, default: 0.2, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x835, key: "optical.threshold", name: "Optical threshold", unit: "", min: 0.05, max: 0.95, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x836, key: "optical.return_threshold_offset", name: "Return threshold offset", unit: "", min: -1.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x837, key: "optical.return_centre_x", name: "Return centre X", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x838, key: "optical.return_centre_y", name: "Return centre Y", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x840, key: "performance.morph", name: "Performance morph", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x841, key: "performance.snapshot_a", name: "Snapshot A", unit: "", min: 0.0, max: 7.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x842, key: "performance.snapshot_b", name: "Snapshot B", unit: "", min: 0.0, max: 7.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x850, key: "eq.hpf.hz", name: "HPF frequency", unit: "Hz", min: 10.0, max: 22000.0, default: 30.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x851, key: "eq.hpf.gain_db", name: "HPF gain", unit: "dB", min: -24.0, max: 24.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x852, key: "eq.low_shelf.hz", name: "Low shelf frequency", unit: "Hz", min: 10.0, max: 22000.0, default: 120.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x853, key: "eq.low_shelf.gain_db", name: "Low shelf gain", unit: "dB", min: -24.0, max: 24.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x854, key: "eq.peak1.hz", name: "Peak 1 frequency", unit: "Hz", min: 10.0, max: 22000.0, default: 500.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x855, key: "eq.peak1.gain_db", name: "Peak 1 gain", unit: "dB", min: -24.0, max: 24.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x856, key: "eq.peak2.hz", name: "Peak 2 frequency", unit: "Hz", min: 10.0, max: 22000.0, default: 2200.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x857, key: "eq.peak2.gain_db", name: "Peak 2 gain", unit: "dB", min: -24.0, max: 24.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x858, key: "eq.high_shelf.hz", name: "High shelf frequency", unit: "Hz", min: 10.0, max: 22000.0, default: 6500.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x859, key: "eq.high_shelf.gain_db", name: "High shelf gain", unit: "dB", min: -24.0, max: 24.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x85A, key: "eq.lpf.hz", name: "LPF frequency", unit: "Hz", min: 10.0, max: 22000.0, default: 18000.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x85B, key: "eq.lpf.gain_db", name: "LPF gain", unit: "dB", min: -24.0, max: 24.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x860, key: "drive.drive_db", name: "Drive input", unit: "dB", min: 0.0, max: 36.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x861, key: "drive.mix", name: "Drive mix", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x862, key: "drive.tone", name: "Drive tone", unit: "", min: 0.0, max: 1.0, default: 0.45, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x870, key: "echo_drive.drive_db", name: "Echo drive input", unit: "dB", min: 0.0, max: 36.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x871, key: "echo_drive.mix", name: "Echo drive mix", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x872, key: "echo_drive.tone", name: "Echo drive tone", unit: "", min: 0.0, max: 1.0, default: 0.45, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x880, key: "seance.freeze", name: "Freeze", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x881, key: "seance.mix", name: "Dry/wet", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x882, key: "seance.slot1.amount", name: "Slot 1 amount", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x883, key: "seance.slot2.amount", name: "Slot 2 amount", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x884, key: "seance.slot3.amount", name: "Slot 3 amount", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x885, key: "seance.slot4.amount", name: "Slot 4 amount", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x890, key: "delay.beats", name: "Delay time", unit: "beats", min: crate::patch_delay::MIN_DELAY_BEATS, max: 16.0, default: 0.75, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x891, key: "delay.ms", name: "Delay time", unit: "ms", min: 1.0, max: 4000.0, default: 250.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x892, key: "delay.feedback", name: "Delay feedback", unit: "", min: 0.0, max: 0.98, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x893, key: "delay.tone", name: "Delay tone", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x894, key: "delay.low_cut_hz", name: "Delay low cut", unit: "Hz", min: 20.0, max: 2000.0, default: 20.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x895, key: "delay.mix", name: "Delay mix", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    BUS_PARAMETERS[0],
    BUS_PARAMETERS[1],
    BUS_PARAMETERS[2],
    BUS_PARAMETERS[3],
    BUS_PARAMETERS[4],
    BUS_PARAMETERS[5],
    BUS_PARAMETERS[6],
    BUS_PARAMETERS[7],
    BUS_PARAMETERS[8],
    BUS_PARAMETERS[9],
    BUS_PARAMETERS[10],
    BUS_PARAMETERS[11],
    BUS_PARAMETERS[12],
    BUS_PARAMETERS[13],
    BUS_PARAMETERS[14],
    BUS_PARAMETERS[15],
    BUS_PARAMETERS[16],
    BUS_PARAMETERS[17],
    BUS_PARAMETERS[18],
    BUS_PARAMETERS[19],
    BUS_PARAMETERS[20],
    BUS_PARAMETERS[21],
    BUS_PARAMETERS[22],
    BUS_PARAMETERS[23],
    BUS_PARAMETERS[24],
    BUS_PARAMETERS[25],
    BUS_PARAMETERS[26],
    BUS_PARAMETERS[27],
    BUS_PARAMETERS[28],
    BUS_PARAMETERS[29],
    BUS_PARAMETERS[30],
    BUS_PARAMETERS[31],
    BUS_PARAMETERS[32],
    BUS_PARAMETERS[33],
    BUS_PARAMETERS[34],
    BUS_PARAMETERS[35],
    BUS_PARAMETERS[36],
    BUS_PARAMETERS[37],
    BUS_PARAMETERS[38],
    BUS_PARAMETERS[39],
    BUS_PARAMETERS[40],
    BUS_PARAMETERS[41],
    BUS_PARAMETERS[42],
    BUS_PARAMETERS[43],
    BUS_PARAMETERS[44],
    BUS_PARAMETERS[45],
    BUS_PARAMETERS[46],
    ParameterDescriptor { id: 0x900, key: "pickup_looper.feedback", name: "Overdub feedback", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x901, key: "pickup_looper.beats", name: "Loop length", unit: "beats", min: 1.0, max: 16.0, default: 4.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x902, key: "pickup_looper.gain", name: "Loop gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x9FF, key: "pickup_looper.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA00, key: "droid_graph.source", name: "Droid source", unit: "", min: 0.0, max: 5.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA01, key: "droid_graph.x", name: "Droid X", unit: "", min: 0.0, max: 1.0, default: 32.0 / 127.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA02, key: "droid_graph.y", name: "Droid Y", unit: "", min: 0.0, max: 1.0, default: 45.0 / 127.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA03, key: "droid_graph.z", name: "Droid Z", unit: "", min: 0.0, max: 1.0, default: 64.0 / 127.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA04, key: "droid_graph.w", name: "Droid W", unit: "", min: 0.0, max: 1.0, default: 64.0 / 127.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA05, key: "droid_graph.shaper", name: "Droid shaper", unit: "", min: 0.0, max: 3.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA06, key: "droid_graph.filter", name: "Droid filter", unit: "", min: 0.0, max: 3.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA07, key: "droid_graph.neural_mix", name: "Droid neural mix", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA08, key: "droid_graph.depth", name: "Recurrent depth", unit: "", min: 0.0, max: 1.0, default: 96.0 / 127.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA09, key: "droid_graph.attack", name: "Droid attack", unit: "s", min: 0.001, max: 0.301, default: 0.004, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA0A, key: "droid_graph.release", name: "Droid release", unit: "s", min: 0.005, max: 2.005, default: 0.085, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA0B, key: "droid_graph.level", name: "Droid level", unit: "", min: 0.0, max: 1.0, default: 0.7, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA0C, key: "droid_graph.memory_bank", name: "Droid read bank", unit: "", min: 0.0, max: 7.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xA0D, key: "droid_graph.reverse", name: "Droid grain reverse", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xAFF, key: "droid_graph.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB00, key: "esq1.cutoff", name: "ESQ cutoff", unit: "", min: 0.0, max: 127.0, default: ESQ1_DEFAULT.filt.cutoff as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB01, key: "esq1.resonance", name: "ESQ resonance", unit: "", min: 0.0, max: 31.0, default: ESQ1_DEFAULT.filt.reso as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB02, key: "esq1.wave1", name: "ESQ wave 1", unit: "", min: 0.0, max: 31.0, default: ESQ1_DEFAULT.oscs[0].wave as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB03, key: "esq1.wave2", name: "ESQ wave 2", unit: "", min: 0.0, max: 31.0, default: ESQ1_DEFAULT.oscs[1].wave as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB04, key: "esq1.wave3", name: "ESQ wave 3", unit: "", min: 0.0, max: 31.0, default: ESQ1_DEFAULT.oscs[2].wave as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB05, key: "esq1.pan", name: "ESQ pan", unit: "", min: 0.0, max: 15.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB06, key: "esq1.glide", name: "ESQ glide", unit: "", min: 0.0, max: 63.0, default: ESQ1_DEFAULT.filt.glide as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB07, key: "esq1.dca4", name: "ESQ DCA4", unit: "", min: 0.0, max: 63.0, default: ESQ1_DEFAULT.filt.dca4_env4 as f32, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB08, key: "esq1.wheel", name: "ESQ wheel source", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB09, key: "esq1.pedal", name: "ESQ pedal source", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xB0A, key: "esq1.pressure", name: "ESQ pressure source", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xBFF, key: "esq1.output_gain", name: "ESQ output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC00, key: "cz5000.tone_a_level", name: "Tone A level", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC01, key: "cz5000.tone_b_level", name: "Tone B level", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC02, key: "cz5000.tone_b_detune_cents", name: "Tone B detune", unit: "cents", min: -50.0, max: 50.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC03, key: "cz5000.chip_pan_spread", name: "Chip pan spread", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC04, key: "cz5000.vel_to_dcw", name: "Velocity to DCW", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0xC05, key: "cz5000.vel_to_dca", name: "Velocity to DCA", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0xC06, key: "cz5000.chorus.depth", name: "Chorus depth", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC07, key: "cz5000.chorus.rate_hz", name: "Chorus rate", unit: "Hz", min: 0.08, max: 6.0, default: 0.62, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC08, key: "cz5000.chorus.mix", name: "Chorus mix", unit: "", min: 0.0, max: 1.0, default: 0.48, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC09, key: "cz5000.bytebus_dcw_depth", name: "ByteBus DCW depth", unit: "", min: 0.0, max: 1.0, default: 0.175, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC0A, key: "cz5000.split_note", name: "Key split note", unit: "MIDI", min: 24.0, max: 96.0, default: 60.0, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0xC0B, key: "cz5000.mode", name: "Play mode (restarts held gate)", unit: "", min: 0.0, max: 3.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC0C, key: "cz5000.chip_a_octave", name: "Chip A octave", unit: "oct", min: -2.0, max: 2.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC0D, key: "cz5000.chip_b_octave", name: "Chip B octave", unit: "oct", min: -2.0, max: 2.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC30, key: "cz5000.tone_b_mix", name: "Tone A / B mix", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xC31, key: "cz5000.macro_depth", name: "Tone macro depth", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xCFF, key: "cz5000.output_gain", name: "CZ output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD00, key: "mn3209_chorus.depth", name: "Chorus depth", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD01, key: "mn3209_chorus.rate_hz", name: "Chorus rate", unit: "Hz", min: 0.08, max: 6.0, default: 0.62, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD02, key: "mn3209_chorus.mix", name: "Dry / wet mix", unit: "", min: 0.0, max: 1.0, default: 0.48, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD03, key: "mn3209_chorus.bbd_cutoff_hz", name: "BBD filter cutoff", unit: "Hz", min: 2500.0, max: 12000.0, default: 7400.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD04, key: "mn3209_chorus.drive", name: "BBD drive", unit: "", min: 0.0, max: 1.0, default: 0.18, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD05, key: "mn3209_chorus.noise_level", name: "BBD noise level", unit: "", min: 0.0, max: 0.005, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD06, key: "mn3209_chorus.stereo_width", name: "Wet stereo width", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xD07, key: "mn3209_chorus.mode", name: "Chorus modulation mode", unit: "", min: 0.0, max: 2.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xDFF, key: "mn3209_chorus.output_gain", name: "Chorus output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE00, key: "disorder.base_hz", name: "Centre frequency", unit: "Hz", min: 20.0, max: 2000.0, default: 261.625_58, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE01, key: "disorder.coupling", name: "Coupling", unit: "", min: 0.0, max: 1.0, default: 0.6, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE02, key: "disorder.disorder", name: "Disorder", unit: "", min: 0.0, max: 1.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE03, key: "disorder.decay_s", name: "Amplitude decay RT60", unit: "s", min: 0.05, max: 20.0, default: 4.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE04, key: "disorder.excite_position", name: "Excitation position", unit: "", min: 0.0, max: 1.0, default: 0.2, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE05, key: "disorder.excite_width", name: "Excitation width", unit: "", min: 0.0, max: 1.0, default: 0.08, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE06, key: "disorder.pickup_position", name: "Pickup position", unit: "", min: 0.0, max: 1.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE07, key: "disorder.pickup_spread", name: "Pickup spacing", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE08, key: "disorder.input_gain", name: "External excitation gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xE09, key: "disorder.strike_level", name: "Strike level", unit: "", min: 0.0, max: 1.0, default: 0.8, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0xEFF, key: "disorder.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF00, key: "coda_vowel.time_stretch", name: "Time stretch", unit: "x", min: 1.0, max: 16.0, default: 8.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF01, key: "coda_vowel.sac_length_cm", name: "Distal sac length", unit: "cm", min: 2.0, max: 5.0, default: 2.19, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF02, key: "coda_vowel.diphthong_cm", name: "Diphthong sac glide", unit: "cm", min: -1.5, max: 1.5, default: 0.66, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF03, key: "coda_vowel.vowel_morph", name: "Distal valve morph", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF04, key: "coda_vowel.coarticulation", name: "Coarticulation inertia", unit: "", min: 0.0, max: 1.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF05, key: "coda_vowel.ipi_ms", name: "Spermaceti IPI", unit: "ms", min: 1.5, max: 6.0, default: 3.104, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF06, key: "coda_vowel.echo_decay", name: "Spermaceti echo decay", unit: "", min: 0.0, max: 0.88, default: 0.45, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF07, key: "coda_vowel.first_pulse_gate", name: "First-pulse isolation", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF08, key: "coda_vowel.formant_q", name: "Cavity resonance Q", unit: "", min: 3.0, max: 16.0, default: 6.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF09, key: "coda_vowel.coda_duration_s", name: "Coda phrase duration", unit: "s", min: 0.08, max: 4.0, default: 1.15, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF0A, key: "coda_vowel.input_gain", name: "External excitation gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF0B, key: "coda_vowel.stereo_spread", name: "Junk stereo spread", unit: "", min: 0.0, max: 1.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF0C, key: "coda_vowel.strike_level", name: "Phonic lip strike level", unit: "", min: 0.0, max: 1.0, default: 0.85, update: ParameterUpdate::OnTrigger },
    ParameterDescriptor { id: 0xF0D, key: "coda_vowel.off_axis", name: "Zimmer off-axis angle", unit: "", min: 0.0, max: 1.0, default: 0.22, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xF0E, key: "coda_vowel.valve_shunt", name: "Kirchhoff air-sac shunt", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0xFFF, key: "coda_vowel.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1000, key: "aggregate.morph", name: "Map morph", unit: "", min: 0.0, max: 1.0, default: 0.7, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1001, key: "aggregate.root_hz", name: "Harmonic root", unit: "Hz", min: 20.0, max: 1000.0, default: 110.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1002, key: "aggregate.harmonic", name: "Harmonic tuning", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1003, key: "aggregate.release_ms", name: "Envelope release", unit: "ms", min: 2.0, max: 2000.0, default: 55.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1004, key: "aggregate.ring_ms", name: "Bell decay", unit: "ms", min: 10.0, max: 4000.0, default: 340.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1005, key: "aggregate.mix", name: "Wet mix", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1006, key: "aggregate.gain", name: "Wet gain", unit: "x", min: 0.0, max: 4.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x10FF, key: "aggregate.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1100, key: "waveset.repeats", name: "Repeats", unit: "", min: 1.0, max: 16.0, default: 2.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1101, key: "waveset.depth", name: "Depth", unit: "", min: 1.0, max: 16.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1102, key: "waveset.exchange", name: "Exchange", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1103, key: "waveset.grid_ms", name: "Grid", unit: "ms", min: 0.0, max: 50.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1104, key: "waveset.min_ms", name: "Min", unit: "ms", min: 0.0, max: 10.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1105, key: "waveset.threshold", name: "Threshold", unit: "", min: 0.0, max: 0.25, default: 0.003, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1106, key: "waveset.mix", name: "Mix", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x11FF, key: "waveset.output_gain", name: "Output gain", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1200, key: "tau.partials", name: "Partials", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1201, key: "tau.residual", name: "Residual", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1202, key: "tau.attacks", name: "Attacks", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1203, key: "tau.envelope", name: "Envelope", unit: "", min: 0.0, max: 1.0, default: 0.65, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1204, key: "tau.pitch", name: "Pitch", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1205, key: "tau.partials_rate", name: "Partials rate", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1206, key: "tau.residual_rate", name: "Residual rate", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1207, key: "tau.attacks_rate", name: "Attacks rate", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1208, key: "tau.envelope_rate", name: "Envelope rate", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1209, key: "tau.pitch_rate", name: "Pitch rate", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x120A, key: "tau.partials_level", name: "Partials level", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x120B, key: "tau.residual_level", name: "Residual level", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x120C, key: "tau.attacks_level", name: "Attacks level", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x120D, key: "tau.mix", name: "Mix", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x12FF, key: "tau.output_gain", name: "Output gain", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1300, key: "cathedral.program", name: "Program", unit: "", min: 0.0, max: 7.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1301, key: "cathedral.decay", name: "Decay", unit: "", min: 0.0, max: 1.0, default: 0.72, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1302, key: "cathedral.diffusion", name: "Diffusion", unit: "", min: 0.0, max: 1.0, default: 0.75, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1303, key: "cathedral.shimmer", name: "Shimmer", unit: "", min: 0.0, max: 1.0, default: 0.18, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1304, key: "cathedral.mix", name: "Mix", unit: "", min: 0.0, max: 1.0, default: 0.42, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1305, key: "cathedral.return_gain", name: "Return gain", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1306, key: "cathedral.root_hz", name: "Root", unit: "Hz", min: 30.0, max: 880.0, default: 110.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1307, key: "cathedral.damping", name: "Damping", unit: "", min: 0.0, max: 1.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1308, key: "cathedral.modulation", name: "Modulation", unit: "", min: 0.0, max: 1.0, default: 0.25, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1309, key: "cathedral.rate_hz", name: "Rate", unit: "Hz", min: 0.01, max: 12.0, default: 0.23, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x130A, key: "cathedral.predelay_ms", name: "Predelay", unit: "ms", min: 0.0, max: 1000.0, default: 18.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x130B, key: "cathedral.beats", name: "Beats", unit: "", min: 0.0625, max: 2.0, default: 0.5, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x130C, key: "cathedral.strings", name: "Strings", unit: "", min: 0.0, max: 1.0, default: 0.15, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x130D, key: "cathedral.course_1", name: "Course 1", unit: "st", min: -12.0, max: 36.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x130E, key: "cathedral.course_2", name: "Course 2", unit: "st", min: -12.0, max: 36.0, default: 7.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x130F, key: "cathedral.course_3", name: "Course 3", unit: "st", min: -12.0, max: 36.0, default: 12.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1310, key: "cathedral.course_4", name: "Course 4", unit: "st", min: -12.0, max: 36.0, default: 15.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1311, key: "cathedral.interval_1", name: "Interval 1", unit: "st", min: -24.0, max: 24.0, default: 12.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1312, key: "cathedral.interval_2", name: "Interval 2", unit: "st", min: -24.0, max: 24.0, default: 7.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: crate::cartridge::cathedral::VOICING, key: "cathedral.voicing", name: "Voicing", unit: "slot", min: 0.0, max: 16.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x13FF, key: "cathedral.output_gain", name: "Output gain", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1400, key: "parametron.drive", name: "Drive", unit: "", min: 0.0, max: 1.0, default: 0.55, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1401, key: "parametron.ring", name: "Ring", unit: "", min: 4.0, max: 400.0, default: 40.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1402, key: "parametron.spread", name: "Spread", unit: "", min: 0.0, max: 1.0, default: 1.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1403, key: "parametron.vote", name: "Vote", unit: "", min: -1.0, max: 1.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1404, key: "parametron.memory", name: "Memory", unit: "", min: 0.0, max: 1.0, default: 0.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1405, key: "parametron.rest_ms", name: "Rest", unit: "ms", min: 1.0, max: 250.0, default: 18.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1406, key: "parametron.bite", name: "Bite", unit: "", min: 0.0, max: 1.0, default: 0.35, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1407, key: "parametron.tilt", name: "Tilt", unit: "", min: 0.0, max: 1.0, default: 0.4, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1408, key: "parametron.width", name: "Width", unit: "", min: 0.0, max: 1.0, default: 0.3, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x1409, key: "parametron.base_hz", name: "Base", unit: "Hz", min: 20.0, max: 2000.0, default: 110.0, update: ParameterUpdate::Continuous },
    ParameterDescriptor { id: 0x14FF, key: "parametron.output_gain", name: "Output gain", unit: "", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
];

/// Compact voice macro IDs (`0x001..=0x008` -> `LanePatch.params[0..8]`).
/// ID `0x000` remains reserved as the action-only Trigger/Reset sentinel.
pub const VOICE_MACRO_BASE: u16 = 0x001;
pub const MIXER_LEVEL: u16 = 0x800;
pub const MIXER_PAN: u16 = 0x801;
pub const MIXER_DELAY_SEND: u16 = 0x802;
pub const MIXER_FX_SEND: u16 = 0x803;
pub const INSERT_MIX: u16 = 0x810;
pub const INSERT_RATE: u16 = 0x811;
pub const INSERT_DEPTH: u16 = 0x812;
pub const INSERT_TONE: u16 = 0x813;
const ANS_OUTPUT_GAIN: u16 = 0x3FF;
pub const MASTER_DELAY_SEND: u16 = 0x820;
pub const MASTER_BEND_SHIFT: u16 = 0x821;
pub const MASTER_BEND_FEEDBACK: u16 = 0x822;
pub const MASTER_BEND_DECAY: u16 = 0x823;
pub const MASTER_BEND_FREEZE: u16 = 0x824;
pub const MASTER_SPACE_LEVEL: u16 = 0x825;
pub const OPTICAL_GAIN: u16 = 0x830;
pub const OPTICAL_SCAN_HZ: u16 = 0x831;
pub const OPTICAL_TONE_HZ: u16 = 0x832;
pub const OPTICAL_SLIT_X: u16 = 0x833;
pub const OPTICAL_SLIT_SPREAD: u16 = 0x834;
pub const OPTICAL_THRESHOLD: u16 = 0x835;
pub const RETURN_THRESHOLD_OFFSET: u16 = 0x836;
pub const RETURN_CENTRE_X: u16 = 0x837;
pub const RETURN_CENTRE_Y: u16 = 0x838;
pub const PERFORMANCE_MORPH: u16 = 0x840;
pub const PERFORMANCE_SNAPSHOT_A: u16 = 0x841;
pub const PERFORMANCE_SNAPSHOT_B: u16 = 0x842;
pub const DRIVE_DB: u16 = 0x860;
pub const ECHO_DRIVE_DB: u16 = 0x870;
const SEANCE_FREEZE: u16 = 0x880;
const SEANCE_MIX: u16 = 0x881;
const SEANCE_SLOT: u16 = 0x882;
pub const PICKUP_LOOPER_FEEDBACK: u16 = 0x900;
pub const PICKUP_LOOPER_BEATS: u16 = 0x901;
pub const PICKUP_LOOPER_GAIN: u16 = 0x902;

/// What the active values of a [`ControlFrame`] can change. Computed once per
/// sample so parts of the mix no control addresses skip their parameter lookups.
#[derive(Clone, Copy, Default)]
pub(crate) struct Reach {
    pub any: bool,
    pub master: bool,
    // One bit per lane.
    pub voices: u8,
    pub inserts: u8,
    pub faders: u8,
    pub eqs: u8,
    pub drives: u8,
}

impl Reach {
    #[inline]
    pub fn of(frame: &ControlFrame) -> Self {
        let mut reach = Self::default();
        for value in &frame.values {
            if value.is_identity() { continue; }
            reach.any = true;
            match value.target {
                ControlTarget::Master { .. } => reach.master = true,
                ControlTarget::Voice { lane, .. } if lane < 8 => reach.voices |= 1 << lane,
                ControlTarget::LaneInsert { lane, .. } if lane < 8 => reach.inserts |= 1 << lane,
                ControlTarget::Mixer { lane, parameter } if lane < 8 => {
                    let lanes = match parameter {
                        MIXER_LEVEL..=MIXER_FX_SEND => &mut reach.faders,
                        DRIVE_DB.. => &mut reach.drives,
                        _ => &mut reach.eqs,
                    };
                    *lanes |= 1 << lane;
                }
                _ => {},
            }
        }
        reach
    }
}

/// Stands in for a frame whose controls do not reach the parameter being resolved.
pub(crate) static NO_CONTROLS: ControlFrame = ControlFrame {
    values: [leviathan_core::control::ControlValue {
        target: ControlTarget::None, base_mix: 1.0, offset: 0.0, action: ControlAction::None,
    }; leviathan_core::control::MAX_CONTROL_LANES + leviathan_core::control::LIVE_CONTROLS],
};

/// `PARAMETERS` position plus one for every ID, zero when unassigned. Automation
/// looks descriptors up on every audio sample.
static PARAMETER_INDEX: [u16; PARAMETER_IDS] = {
    let mut table = [0; PARAMETER_IDS];
    let mut index = 0;
    while index < PARAMETERS.len() {
        table[PARAMETERS[index].id as usize] = index as u16 + 1;
        index += 1;
    }
    table
};
const PARAMETER_IDS: usize = PARAMETERS[PARAMETERS.len() - 1].id as usize + 1;

#[inline]
pub fn parameter_descriptor(id: u16) -> Option<&'static ParameterDescriptor> {
    let position = *PARAMETER_INDEX.get(usize::from(id))?;
    PARAMETERS.get(usize::from(position).checked_sub(1)?)
}

pub fn parameter_by_key(key: &str) -> Option<&'static ParameterDescriptor> {
    PARAMETERS.iter().find(|descriptor| descriptor.key == key)
}

/// Resolve a scalar target through the score control overlay and then the
/// performance morph, clamping to the target's registered range when one
/// exists. This is the single arithmetic path live playback and WAV export
/// share for `Mixer`, `LaneInsert`, `Master`, `Optical`, `Performance`, and the
/// scalar halves of `Voice` and `Patch`.
#[inline]
pub fn resolve_scalar(
    base: f32,
    target: ControlTarget,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> f32 {
    let overlay = frame.apply(target, base);
    let (a, b) = bank.map_or((None, None), |bank| bank.entries(target));
    if a.is_none() && b.is_none() && overlay == base { return base; }
    let resolved = leviathan_core::morph::resolve(overlay, a, b, m);
    if !resolved.is_finite() {
        return base;
    }
    match parameter_descriptor(target.parameter()) {
        Some(descriptor) => resolved.clamp(descriptor.min, descriptor.max),
        None => resolved,
    }
}

/// Boolean/switch variant of [`resolve_scalar`]; threshold at `0.5`.
#[inline]
pub fn resolve_stepped_scalar(
    base: f32,
    target: ControlTarget,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> bool {
    resolve_scalar(base, target, frame, bank, m) >= 0.5
}

/// Resolve a lane's voice macros (`params[0..8]`, IDs `0x001..=0x008`) through control + morph.
#[inline]
pub fn resolve_lane_patch(
    base: LanePatch,
    lane: usize,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> LanePatch {
    let mut patch = base;
    for (index, param) in patch.params.iter_mut().enumerate() {
        let target = ControlTarget::Voice {
            lane: lane as u8,
            parameter: VOICE_MACRO_BASE + index as u16,
        };
        *param = resolve_scalar(base.params[index], target, frame, bank, m).clamp(0.0, 1.0);
    }
    patch
}

/// Resolve a lane's mixer channel (level/pan/delay_send/fx_send) through
/// control + morph.
#[inline]
pub fn resolve_lane_channel(
    base: LaneChannel,
    lane: usize,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> LaneChannel {
    let lane = lane as u8;
    LaneChannel {
        level: resolve_scalar(base.level, ControlTarget::Mixer { lane, parameter: MIXER_LEVEL }, frame, bank, m),
        pan: resolve_scalar(base.pan, ControlTarget::Mixer { lane, parameter: MIXER_PAN }, frame, bank, m),
        delay_send: resolve_scalar(base.delay_send, ControlTarget::Mixer { lane, parameter: MIXER_DELAY_SEND }, frame, bank, m),
        fx_send: resolve_scalar(base.fx_send, ControlTarget::Mixer { lane, parameter: MIXER_FX_SEND }, frame, bank, m),
    }
}

/// Resolve a lane's insert settings (mix/rate/depth/tone) through control +
/// morph. The insert kind is not scalar and is left untouched.
#[inline]
pub fn resolve_lane_insert(
    base: LaneInsert,
    lane: usize,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> LaneInsert {
    let lane = lane as u8;
    LaneInsert {
        kind: base.kind,
        mix: resolve_scalar(base.mix, ControlTarget::LaneInsert { lane, parameter: INSERT_MIX }, frame, bank, m),
        rate: resolve_scalar(base.rate, ControlTarget::LaneInsert { lane, parameter: INSERT_RATE }, frame, bank, m),
        depth: resolve_scalar(base.depth, ControlTarget::LaneInsert { lane, parameter: INSERT_DEPTH }, frame, bank, m),
        tone: resolve_scalar(base.tone, ControlTarget::LaneInsert { lane, parameter: INSERT_TONE }, frame, bank, m),
    }
}

/// Resolve the effective performance morph crossfader `m` in `0..=1`: if a score
/// `ControlLane` targets `Performance::Morph`, that overlay wins over `live_morph`.
#[inline]
pub fn resolve_morph_value(live_morph: f32, frame: &ControlFrame) -> f32 {
    let base = if live_morph.is_finite() {
        live_morph.clamp(0.0, 1.0)
    } else {
        0.0
    };
    let target = ControlTarget::Performance { parameter: PERFORMANCE_MORPH };
    let val = frame.apply(target, base);
    if val.is_finite() {
        val.clamp(0.0, 1.0)
    } else {
        base
    }
}

/// Resolve the master delay send (`0..=1`) through control + morph.
#[inline]
pub fn resolve_master_send(
    base_send: f32,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> f32 {
    resolve_scalar(
        base_send,
        ControlTarget::Master { parameter: MASTER_DELAY_SEND },
        frame,
        bank,
        m,
    )
}

/// Resolve master BEND parameters through control + morph (`freeze` stepped at `>= 0.5`).
#[inline]
pub fn resolve_bender_params(
    base: crate::BenderParams,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> crate::BenderParams {
    crate::BenderParams {
        shift_norm: resolve_scalar(
            base.shift_norm,
            ControlTarget::Master { parameter: MASTER_BEND_SHIFT },
            frame,
            bank,
            m,
        ),
        feedback: resolve_scalar(
            base.feedback,
            ControlTarget::Master { parameter: MASTER_BEND_FEEDBACK },
            frame,
            bank,
            m,
        ),
        decay: resolve_scalar(
            base.decay,
            ControlTarget::Master { parameter: MASTER_BEND_DECAY },
            frame,
            bank,
            m,
        ),
        freeze: resolve_stepped_scalar(
            if base.freeze { 1.0 } else { 0.0 },
            ControlTarget::Master { parameter: MASTER_BEND_FREEZE },
            frame,
            bank,
            m,
        ),
    }
}

/// Resolve Optical Visual-to-Audio reader scalar parameters through control + morph.
#[inline]
pub fn resolve_optical_params(
    base: crate::optical_reader::OpticalParams,
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> crate::optical_reader::OpticalParams {
    crate::optical_reader::OpticalParams {
        enabled: base.enabled,
        mode: base.mode,
        gain: resolve_scalar(
            base.gain,
            ControlTarget::Optical { parameter: OPTICAL_GAIN },
            frame,
            bank,
            m,
        ),
        scan_hz: resolve_scalar(
            base.scan_hz,
            ControlTarget::Optical { parameter: OPTICAL_SCAN_HZ },
            frame,
            bank,
            m,
        ),
        tone_hz: resolve_scalar(
            base.tone_hz,
            ControlTarget::Optical { parameter: OPTICAL_TONE_HZ },
            frame,
            bank,
            m,
        ),
        slit_x: resolve_scalar(
            base.slit_x,
            ControlTarget::Optical { parameter: OPTICAL_SLIT_X },
            frame,
            bank,
            m,
        ),
        slit_spread: resolve_scalar(
            base.slit_spread,
            ControlTarget::Optical { parameter: OPTICAL_SLIT_SPREAD },
            frame,
            bank,
            m,
        ),
        threshold: resolve_scalar(
            base.threshold,
            ControlTarget::Optical { parameter: OPTICAL_THRESHOLD },
            frame,
            bank,
            m,
        ),
    }
    .sanitized()
}

/// Resolved return control values for the LumaKeyer comparator stage.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ReturnControlValues {
    pub offset: f32,
    pub centre: [f32; 2],
}

/// Resolve return control values (threshold offset and centre) through control + morph.
/// The offset's base is always 0.0. The centre's base comes from the patch's centre.
#[inline]
pub fn resolve_return_controls(
    base_centre: [f32; 2],
    frame: &ControlFrame,
    bank: Option<&dyn MorphLookup>,
    m: f32,
) -> ReturnControlValues {
    ReturnControlValues {
        offset: resolve_scalar(
            0.0,
            ControlTarget::Optical { parameter: RETURN_THRESHOLD_OFFSET },
            frame,
            bank,
            m,
        ),
        centre: [
            resolve_scalar(
                base_centre[0],
                ControlTarget::Optical { parameter: RETURN_CENTRE_X },
                frame,
                bank,
                m,
            ),
            resolve_scalar(
                base_centre[1],
                ControlTarget::Optical { parameter: RETURN_CENTRE_Y },
                frame,
                bank,
                m,
            ),
        ],
    }
}

/// Apply each assigned morph target once, after its score overlay. Lookups and
/// membership are compiled on bank/pair changes in native playback and export.
fn visit_morph(morph: MorphInput<'_>, domain: ControlTarget, mut apply: impl FnMut(ControlTarget, &dyn MorphLookup, f32)) {
    if let Some((bank, m)) = morph.filter(|(bank, _)| bank.affects(domain)) {
        bank.visit_targets(&mut |target| apply(target, bank, m));
    }
}

fn morph_scalar(base: f32, target: ControlTarget, bank: &dyn MorphLookup, m: f32) -> f32 {
    let (a, b) = bank.entries(target);
    let value = leviathan_core::morph::resolve(base, a, b, m);
    if !value.is_finite() { return base; }
    parameter_descriptor(target.parameter()).map_or(value, |d| value.clamp(d.min, d.max))
}

fn aquifer_field(params: &mut AquiferSwarmParams, id: u16) -> Option<&mut f32> {
    match id {
        0x100 => Some(&mut params.base_hz),
        0x101 => Some(&mut params.tuning_lock),
        0x102 => Some(&mut params.spread_octaves),
        0x103 => Some(&mut params.spatial_pitch),
        0x104 => Some(&mut params.duty_cycle),
        0x105 => Some(&mut params.flight_speed),
        0x106 => Some(&mut params.cohesion),
        0x107 => Some(&mut params.swirl),
        0x108 => Some(&mut params.doppler),
        0x109 => Some(&mut params.probe_x),
        0x10A => Some(&mut params.probe_y),
        0x10B => Some(&mut params.probe_spread),
        0x10C => Some(&mut params.probe_aperture),
        0x10D => Some(&mut params.cistern_mix),
        0x10E => Some(&mut params.cistern_decay),
        _ => None,
    }
}

fn dual_av_field(params: &mut DualAvOscParams, id: u16) -> Option<&mut f32> {
    match id {
        0x200 => Some(&mut params.base_hz),
        0x201 => Some(&mut params.ratio_b),
        0x202 => Some(&mut params.spatial_m),
        0x203 => Some(&mut params.spatial_n),
        0x204 => Some(&mut params.cross_mod),
        0x205 => Some(&mut params.optic_fb),
        0x206 => Some(&mut params.plate_persist),
        0x207 => Some(&mut params.fb_warp),
        0x208 => Some(&mut params.probe_x),
        0x209 => Some(&mut params.probe_y),
        0x20A => Some(&mut params.scan_orbit),
        0x20B => Some(&mut params.plate_mix),
        _ => None,
    }
}

fn ans_field(params: &mut AnsParams, id: u16) -> Option<&mut f32> {
    match id {
        0x300 => Some(&mut params.base_hz),
        0x301 => Some(&mut params.scan_speed),
        0x302 => Some(&mut params.scan_pos),
        0x303 => Some(&mut params.stereo_slit),
        0x304 => Some(&mut params.cell_slew),
        0x305 => Some(&mut params.lamp_drive),
        0x306 => Some(&mut params.field_mask_mix),
        ANS_OUTPUT_GAIN => Some(&mut params.output_gain),
        _ => None,
    }
}

fn membrane_field(params: &mut MembraneParams, id: u16) -> Option<&mut f32> {
    match id {
        0x500 => Some(&mut params.decay),
        0x501 => Some(&mut params.strike_radius),
        0x502 => Some(&mut params.strike_azimuth),
        0x503 => Some(&mut params.tension_glide),
        0x504 => Some(&mut params.snare_wire),
        0x505 => Some(&mut params.shell_mix),
        0x506 => Some(&mut params.shell_depth),
        0x507 => Some(&mut params.shell_reflect),
        0x508 => Some(&mut params.air_cavity),
        0x509 => Some(&mut params.beater_hardness),
        0x50A => Some(&mut params.rim_asymmetry),
        0x50B => Some(&mut params.sympathetic_gain),
        _ => None,
    }
}

fn beater_field(params: &mut BeaterParams, id: u16) -> Option<&mut f32> {
    match id {
        0x600 => Some(&mut params.body_decay),
        0x601 => Some(&mut params.click_window),
        0x602 => Some(&mut params.alg_index),
        0x603 => Some(&mut params.mod_ratio),
        0x604 => Some(&mut params.pitch_sweep),
        0x605 => Some(&mut params.click_mix),
        0x606 => Some(&mut params.body_character),
        0x607 => Some(&mut params.feedback),
        _ => None,
    }
}

fn patch_family(module: &PatchModule) -> Option<u16> {
    match module {
        PatchModule::AquiferSwarm { .. } => Some(0x100),
        PatchModule::DualAvOsc { .. } => Some(0x200),
        PatchModule::MurzinAns { .. } => Some(0x300),
        PatchModule::BesselMembrane { .. } => Some(0x500),
        PatchModule::BeaterImpulse { .. } => Some(0x600),
        PatchModule::PickupLooper { .. } => Some(0x900),
        PatchModule::DroidGraph { .. } => Some(0xA00),
        PatchModule::Esq1Voice { .. } => Some(0xB00),
        PatchModule::Cz5000 { .. } => Some(0xC00),
        PatchModule::Mn3209Chorus { .. } => Some(0xD00),
        PatchModule::Cathedral { .. } => Some(0x1300),
        PatchModule::Waveset { .. } => Some(0x1100),
        PatchModule::Tau { .. } => Some(0x1200),
        PatchModule::Parametron { .. } => Some(0x1400),
        PatchModule::Aggregate { .. } => Some(0x1000),
        PatchModule::DisorderResonator { .. } => Some(0xE00),
        PatchModule::CodaVowel { .. } => Some(0xF00),
        _ => None,
    }
}

fn seance_slot(module: &mut PatchModule, id: u16) -> Option<&mut crate::patchbay::SeanceSlotConfig> {
    let PatchModule::Seance { slots, .. } = module else { return None; };
    slots.get_mut(usize::from(id.checked_sub(SEANCE_SLOT)?))
}

fn seance_amount(slot: &mut crate::patchbay::SeanceSlotConfig, value: Option<f32>) -> Option<f32> {
    use crate::patchbay::SeanceSlotConfig::*;
    let (field, low, high) = match slot {
        Off => return None,
        Freeze { drift, .. } => (drift, 0.0, 1.0),
        Scramble { phase_diffuse, .. } => (phase_diffuse, 0.0, 1.0),
        Cross { depth, .. } => (depth, 0.0, 1.0),
        Wipe { wipe, .. } => (wipe, -1.0, 1.0),
        Bridge { thresh_dbfs, .. } => (thresh_dbfs, -72.0, 0.0),
    };
    if let Some(value) = value {
        *field = low + value * (high - low);
    }
    Some((*field - low) / (high - low))
}

fn patch_field(module: &mut PatchModule, id: u16) -> Option<&mut f32> {
    match module {
        PatchModule::Seance { mix, .. } if id == SEANCE_MIX => Some(mix),
        PatchModule::Drive { params } => match id {
            DRIVE_DB => Some(&mut params.drive_db),
            id if id == DRIVE_DB + 1 => Some(&mut params.mix),
            id if id == DRIVE_DB + 2 => Some(&mut params.tone),
            _ => None,
        },
        PatchModule::AquiferSwarm { params } => aquifer_field(params, id),
        PatchModule::DualAvOsc { params } => dual_av_field(params, id),
        PatchModule::MurzinAns { params } => ans_field(params, id),
        PatchModule::BesselMembrane { base_hz, params } => {
            if id == 0x540 { Some(base_hz) } else { membrane_field(params, id) }
        }
        PatchModule::BeaterImpulse { base_hz, params } => {
            if id == 0x640 { Some(base_hz) } else { beater_field(params, id) }
        }
        PatchModule::Cathedral { params } => match id {
            0x1300 => Some(&mut params.program),
            0x1301 => Some(&mut params.macros[0]),
            0x1302 => Some(&mut params.macros[1]),
            0x1303 => Some(&mut params.macros[2]),
            0x1304 => Some(&mut params.mix),
            0x1305 => Some(&mut params.feedback),
            0x1306 => Some(&mut params.settings.root_hz),
            0x1307 => Some(&mut params.settings.damping),
            0x1308 => Some(&mut params.settings.modulation),
            0x1309 => Some(&mut params.settings.rate_hz),
            0x130A => Some(&mut params.settings.predelay_ms),
            0x130B => Some(&mut params.settings.beats),
            0x130C => Some(&mut params.settings.strings),
            0x130D => Some(&mut params.settings.chord[0]),
            0x130E => Some(&mut params.settings.chord[1]),
            0x130F => Some(&mut params.settings.chord[2]),
            0x1310 => Some(&mut params.settings.chord[3]),
            0x1311 => Some(&mut params.settings.intervals[0]),
            0x1312 => Some(&mut params.settings.intervals[1]),
            crate::cartridge::cathedral::VOICING => Some(&mut params.settings.voicing),
            _ => None,
        },
        PatchModule::Waveset { params } => match id {
            0x1100 => Some(&mut params.repeats),
            0x1101 => Some(&mut params.depth),
            0x1102 => Some(&mut params.exchange),
            0x1103 => Some(&mut params.grid_ms),
            0x1104 => Some(&mut params.min_ms),
            0x1105 => Some(&mut params.threshold),
            0x1106 => Some(&mut params.mix),
            _ => None,
        },
        PatchModule::Parametron { params } => match id {
            0x1400 => Some(&mut params.drive),
            0x1401 => Some(&mut params.ring),
            0x1402 => Some(&mut params.spread),
            0x1403 => Some(&mut params.vote),
            0x1404 => Some(&mut params.memory),
            0x1405 => Some(&mut params.rest_ms),
            0x1406 => Some(&mut params.bite),
            0x1407 => Some(&mut params.tilt),
            0x1408 => Some(&mut params.width),
            0x1409 => Some(&mut params.base_hz),
            _ => None,
        },
        PatchModule::Tau { params } => match id {
            0x1200 => Some(&mut params.blend[0]),
            0x1201 => Some(&mut params.blend[1]),
            0x1202 => Some(&mut params.blend[2]),
            0x1203 => Some(&mut params.blend[3]),
            0x1204 => Some(&mut params.blend[4]),
            0x1205 => Some(&mut params.speed[0]),
            0x1206 => Some(&mut params.speed[1]),
            0x1207 => Some(&mut params.speed[2]),
            0x1208 => Some(&mut params.speed[3]),
            0x1209 => Some(&mut params.speed[4]),
            0x120A => Some(&mut params.levels[0]),
            0x120B => Some(&mut params.levels[1]),
            0x120C => Some(&mut params.levels[2]),
            0x120D => Some(&mut params.mix),
            _ => None,
        },
        PatchModule::Aggregate { params } => match id {
            0x1000 => Some(&mut params.morph),
            0x1001 => Some(&mut params.root_hz),
            0x1002 => Some(&mut params.harmonic),
            0x1003 => Some(&mut params.release_ms),
            0x1004 => Some(&mut params.ring_ms),
            0x1005 => Some(&mut params.mix),
            0x1006 => Some(&mut params.gain),
            _ => None,
        },
        PatchModule::DisorderResonator { base_hz, params } => match id {
            0xE00 => Some(base_hz),
            0xE01 => Some(&mut params.coupling),
            0xE02 => Some(&mut params.disorder),
            0xE03 => Some(&mut params.decay_s),
            0xE04 => Some(&mut params.excite_position),
            0xE05 => Some(&mut params.excite_width),
            0xE06 => Some(&mut params.pickup_position),
            0xE07 => Some(&mut params.pickup_spread),
            0xE08 => Some(&mut params.input_gain),
            0xE09 => Some(&mut params.strike_level),
            _ => None,
        },
        PatchModule::CodaVowel { params } => match id {
            0xF00 => Some(&mut params.time_stretch),
            0xF01 => Some(&mut params.sac_length_cm),
            0xF02 => Some(&mut params.diphthong_cm),
            0xF03 => Some(&mut params.vowel_morph),
            0xF04 => Some(&mut params.coarticulation),
            0xF05 => Some(&mut params.ipi_ms),
            0xF06 => Some(&mut params.echo_decay),
            0xF07 => Some(&mut params.first_pulse_gate),
            0xF08 => Some(&mut params.formant_q),
            0xF09 => Some(&mut params.coda_duration_s),
            0xF0A => Some(&mut params.input_gain),
            0xF0B => Some(&mut params.stereo_spread),
            0xF0C => Some(&mut params.strike_level),
            0xF0D => Some(&mut params.off_axis),
            0xF0E => Some(&mut params.valve_shunt),
            _ => None,
        },
        PatchModule::DroidGraph { params } => match id {
            0xA01..=0xA04 => Some(&mut params.xyzw[usize::from(id - 0xA01)]),
            0xA07 => Some(&mut params.neural_mix),
            0xA08 => Some(&mut params.depth),
            0xA09 => Some(&mut params.attack),
            0xA0A => Some(&mut params.release),
            0xA0B => Some(&mut params.level),
            _ => None,
        },
        PatchModule::Delay { params } => match id {
            0x890 => Some(&mut params.beats),
            0x891 => Some(&mut params.ms),
            0x892 => Some(&mut params.feedback),
            0x893 => Some(&mut params.tone),
            0x894 => Some(&mut params.low_cut_hz),
            0x895 => Some(&mut params.mix),
            _ => None,
        },
        PatchModule::PickupLooper { feedback, beats, gain } => match id {
            0x900 => Some(feedback),
            0x901 => Some(beats),
            0x902 => Some(gain),
            _ => None,
        },
        _ => None,
    }
}

pub fn patch_parameter_base(module: &PatchModule, id: u16) -> Option<f32> {
    if let PatchModule::Esq1Voice { patch, performance, .. } = module {
        return esq1_parameter_base(patch, *performance, id);
    }
    if let PatchModule::Cz5000 { perf, .. } = module {
        return cz5000_parameter_base(perf, id);
    }
    if let PatchModule::Mn3209Chorus { params } = module {
        return mn3209_parameter_base(params, id);
    }
    if let PatchModule::DroidGraph { params } = module {
        match id {
            0xA00 => return Some(params.source.index() as f32),
            0xA05 => return Some(params.shaper.index() as f32),
            0xA06 => return Some(params.filter.index() as f32),
            0xA0C => return Some(f32::from(params.memory_bank)),
            0xA0D => return Some(f32::from(u8::from(params.reverse))),
            _ => {},
        }
    }
    if id != ANS_OUTPUT_GAIN && patch_family(module).is_some_and(|family| id == family + 0xFF) { return Some(1.0); }
    if let PatchModule::Seance { slots, .. } = module {
        if id == SEANCE_FREEZE {
            return Some(if slots.iter().any(|slot| matches!(slot, crate::patchbay::SeanceSlotConfig::Freeze { active: true, .. })) {
                1.0
            } else {
                0.0
            });
        }
    }
    let mut copy = *module;
    if let Some(slot) = seance_slot(&mut copy, id) {
        return seance_amount(slot, None);
    }
    patch_field(&mut copy, id).copied()
}

pub fn patch_supports_parameter(module: &PatchModule, id: u16) -> bool {
    patch_parameter_base(module, id).is_some()
}

/// Trigger excites AV/swarm, restarts ANS, strikes a drum, or retriggers a voice.
/// Reset clears a node's owned DSP state. Neither operation changes its base.
pub fn patch_supports_action(module: &PatchModule, action: ControlAction) -> bool {
    match action {
        ControlAction::None => true,
        ControlAction::Reset => true,
        ControlAction::Trigger => patch_family(module).is_some()
            && !matches!(module, PatchModule::Mn3209Chorus { .. }),
    }
}

fn jungle_field(settings: &mut JungleLane, id: u16) -> Option<&mut f32> {
    match id {
        0x400 => settings.grain.as_mut().map(|p| &mut p.anchor_rate),
        0x401 => settings.grain.as_mut().map(|p| &mut p.pitch_ratio),
        0x402 => settings.grain.as_mut().map(|p| &mut p.cycle_ms),
        0x403 => settings.grain.as_mut().map(|p| &mut p.overlap),
        0x404 => match &mut settings.release { GateRelease::Seconds(s) => Some(s), _ => None },
        0x405 => match &mut settings.converter { ConverterModel::S950 { clock_hz, .. } => Some(clock_hz), _ => None },
        0x406 => match &mut settings.filter { FilterModel::Butterworth6 { cutoff_hz, .. } => Some(cutoff_hz), _ => None },
        _ => None,
    }
}

/// A disabled algorithm/model is not implicitly enabled by automation.
pub fn jungle_parameter_base(settings: &JungleLane, id: u16) -> Option<f32> {
    if id == 0x4FF && settings.active() { return Some(1.0); }
    let mut copy = *settings;
    jungle_field(&mut copy, id).copied()
}

pub fn perc_parameter_base(mode: PercLaneMode, id: u16) -> Option<f32> {
    match mode {
        PercLaneMode::BesselMembrane { mut params, .. } => {
            // The compact tracker model has no external excitation input.
            if id == 0x50B { None }
            else if id == 0x5FF { Some(1.0) } else { membrane_field(&mut params, id).copied() }
        }
        PercLaneMode::BeaterImpulse { mut params, .. } => {
            if id == 0x6FF { Some(1.0) } else { beater_field(&mut params, id).copied() }
        }
        PercLaneMode::Classic | PercLaneMode::Fpga { .. } | PercLaneMode::Scanned { .. } | PercLaneMode::Fof { .. } => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PatchOverlay {
    pub module: PatchModule,
    pub gain: f32,
    pub trigger: bool,
    pub reset: bool,
    pub freeze: Option<bool>,
}

#[cfg(test)]
pub(crate) fn patch_overlay(base: PatchModule, node_id: u16, controls: &ControlFrame) -> PatchOverlay {
    patch_overlay_with_morph(base, node_id, controls, None)
}

fn set_patch_value(overlay: &mut PatchOverlay, parameter: u16, value: f32) {
    if matches!(overlay.module, PatchModule::Seance { .. }) && parameter == SEANCE_FREEZE {
        overlay.freeze = Some(value >= 0.5);
    } else if let Some(slot) = seance_slot(&mut overlay.module, parameter) {
        seance_amount(slot, Some(value));
    } else if let Some(field) = patch_field(&mut overlay.module, parameter) {
        *field = value;
    }
}

pub(crate) fn patch_overlay_with_morph(base: PatchModule, node_id: u16, controls: &ControlFrame, morph: MorphInput<'_>) -> PatchOverlay {
    let mut overlay = PatchOverlay { module: base, gain: 1.0, trigger: false, reset: false, freeze: None };
    // Untargeted nodes keep their authored values without a lookup per field.
    let mut reached = morph.is_some();
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Patch { node, parameter } = value.target else { continue; };
        if node != node_id { continue; }
        reached = true;
        match value.action {
            ControlAction::Trigger => overlay.trigger = patch_supports_action(&base, value.action),
            ControlAction::Reset => overlay.reset = true,
            ControlAction::None => {},
        }
        let Some(descriptor) = parameter_descriptor(parameter) else { continue; };
        if parameter != ANS_OUTPUT_GAIN && patch_family(&base).is_some_and(|family| parameter == family + 0xFF) {
            overlay.gain = effective(1.0, value, descriptor);
        } else if let Some(authored) = patch_parameter_base(&base, parameter) {
            set_patch_value(&mut overlay, parameter, effective(authored, value, descriptor));
        }
    }
    visit_morph(morph, ControlTarget::Patch { node: node_id, parameter: 0 }, |target, bank, m| {
        let ControlTarget::Patch { node, parameter } = target else { return; };
        if node != node_id { return; }
        if parameter != ANS_OUTPUT_GAIN && patch_family(&base).is_some_and(|family| parameter == family + 0xFF) {
            overlay.gain = morph_scalar(overlay.gain, target, bank, m);
        } else if let Some(value) = patch_parameter_base(&overlay.module, parameter) {
            let value = if parameter == SEANCE_FREEZE {
                overlay.freeze.map_or(value, |active| if active { 1.0 } else { 0.0 })
            } else {
                value
            };
            set_patch_value(&mut overlay, parameter, morph_scalar(value, target, bank, m));
        }
    });
    let (bank, amount) = morph.map_or((None, 0.0), |(bank, amount)| (Some(bank), amount));
    let resolve = |authored: f32, parameter: u16| {
        if !reached { return authored; }
        resolve_scalar(authored, ControlTarget::Patch { node: node_id, parameter }, controls, bank, amount)
    };
    if let (PatchModule::DroidGraph { params: authored }, PatchModule::DroidGraph { params }) =
        (base, &mut overlay.module)
    {
        let resolve_enum = |index, parameter| {
            let value = resolve(index as f32, parameter);
            (value + 0.5) as usize
        };
        // Resolve fractional score and morph values together, then quantize once.
        params.source = crate::droid_graph::Source::from_index(
            resolve_enum(authored.source.index(), 0xA00),
        );
        params.shaper = crate::droid_graph::Shaper::from_index(
            resolve_enum(authored.shaper.index(), 0xA05),
        );
        params.filter = crate::droid_graph::Filter::from_index(
            resolve_enum(authored.filter.index(), 0xA06),
        );
        params.memory_bank = resolve_enum(usize::from(authored.memory_bank), 0xA0C) as u8;
        params.reverse = resolve_enum(usize::from(authored.reverse), 0xA0D) != 0;
    }
    if let (PatchModule::Esq1Voice { patch: authored, performance: authored_performance, .. },
        PatchModule::Esq1Voice { patch, performance, .. }) = (base, &mut overlay.module)
    {
        if controls.is_empty() && morph.is_none() { return overlay; }
        // Resolve score and morph together, then round integer registers once.
        for parameter in 0xB00..=0xB0A {
            let authored_value = esq1_parameter_base(&authored, authored_performance, parameter).unwrap();
            let value = resolve(authored_value, parameter);
            set_esq1_value(patch, performance, parameter, value);
        }
    }
    if controls.is_empty() && morph.is_none() { return overlay; }
    // These families resolve from the authored values once. In particular,
    // split notes, signed octaves and enums must retain fractional score values
    // until the morph has been applied; early rounding changes the result.
    match (base, &mut overlay.module) {
        (PatchModule::Cz5000 { perf: authored, .. }, PatchModule::Cz5000 { perf, .. }) => {
            for parameter in 0xC00..=0xC0D {
                let value = resolve(cz5000_parameter_base(&authored, parameter).unwrap(), parameter);
                set_cz5000_value(perf, parameter, value);
            }
        }
        (PatchModule::Mn3209Chorus { params: authored }, PatchModule::Mn3209Chorus { params }) => {
            for parameter in 0xD00..=0xD07 {
                let value = resolve(mn3209_parameter_base(&authored, parameter).unwrap(), parameter);
                set_mn3209_value(params, parameter, value);
            }
        }
        _ => {},
    }
    overlay
}

fn cz5000_parameter_base(perf: &crate::cz5000::Cz5000PerfRegs, id: u16) -> Option<f32> {
    Some(match id {
        0xC00 => perf.tone_a_level,
        0xC01 => perf.tone_b_level,
        0xC02 => perf.tone_b_detune_cents,
        0xC03 => perf.chip_pan_spread,
        0xC04 => perf.vel_to_dcw,
        0xC05 => perf.vel_to_dca,
        0xC06 => perf.chorus.depth,
        0xC07 => perf.chorus.rate_hz,
        0xC08 => perf.chorus.mix,
        0xC09 => perf.bytebus_dcw_depth,
        0xC0A => f32::from(perf.split_note),
        0xC0B => perf.mode as u8 as f32,
        0xC0C => f32::from(perf.chip_a_octave),
        0xC0D => f32::from(perf.chip_b_octave),
        0xCFF => 1.0,
        _ => return None,
    })
}

fn set_cz5000_value(perf: &mut crate::cz5000::Cz5000PerfRegs, id: u16, value: f32) {
    let Some(descriptor) = parameter_descriptor(id) else { return; };
    if !value.is_finite() { return; }
    let value = value.clamp(descriptor.min, descriptor.max);
    // Signed casts truncate toward zero, so negative octaves need a negative
    // half-step for symmetric nearest-integer quantization.
    let signed = (value + if value >= 0.0 { 0.5 } else { -0.5 }) as i8;
    match id {
        0xC00 => perf.tone_a_level = value,
        0xC01 => perf.tone_b_level = value,
        0xC02 => perf.tone_b_detune_cents = value,
        0xC03 => perf.chip_pan_spread = value,
        0xC04 => perf.vel_to_dcw = value,
        0xC05 => perf.vel_to_dca = value,
        0xC06 => perf.chorus.depth = value,
        0xC07 => perf.chorus.rate_hz = value,
        0xC08 => perf.chorus.mix = value,
        0xC09 => perf.bytebus_dcw_depth = value,
        0xC0A => perf.split_note = (value + 0.5) as u8,
        0xC0B => perf.mode = crate::cz5000::Cz5000PlayMode::ALL[(value + 0.5) as usize],
        0xC0C => perf.chip_a_octave = signed,
        0xC0D => perf.chip_b_octave = signed,
        _ => {},
    }
}

fn mn3209_parameter_base(params: &crate::mn3209_chorus::Mn3209Params, id: u16) -> Option<f32> {
    Some(match id {
        0xD00 => params.depth,
        0xD01 => params.rate_hz,
        0xD02 => params.mix,
        0xD03 => params.bbd_cutoff_hz,
        0xD04 => params.drive,
        0xD05 => params.noise_level,
        0xD06 => params.stereo_width,
        0xD07 => params.mode as u8 as f32,
        0xDFF => 1.0,
        _ => return None,
    })
}

fn set_mn3209_value(params: &mut crate::mn3209_chorus::Mn3209Params, id: u16, value: f32) {
    let Some(descriptor) = parameter_descriptor(id) else { return; };
    if !value.is_finite() { return; }
    let value = value.clamp(descriptor.min, descriptor.max);
    match id {
        0xD00 => params.depth = value,
        0xD01 => params.rate_hz = value,
        0xD02 => params.mix = value,
        0xD03 => params.bbd_cutoff_hz = value,
        0xD04 => params.drive = value,
        0xD05 => params.noise_level = value,
        0xD06 => params.stereo_width = value,
        0xD07 => params.mode = crate::mn3209_chorus::ChorusMode::ALL[(value + 0.5) as usize],
        _ => {},
    }
}

/// Authored tracker extension bases. Availability follows the explicit enable
/// switch; an automation target must never activate the extension implicitly.
pub fn cz_lane_parameter_base(config: &crate::cz_lane::Config, id: u16) -> Option<f32> {
    if !config.enabled { return None; }
    Some(match id {
        0xC02 => config.tone_b_detune_cents,
        0xC06 => config.chorus.depth,
        0xC07 => config.chorus.rate_hz,
        0xC08 => config.chorus.mix,
        0xC30 => config.tone_b_mix,
        0xC31 => config.macro_depth,
        _ => return None,
    })
}

/// Apply only live scalar controls, leaving enable/Tone Mix switches and the
/// complete Tone B patch intact. No oscillator or chorus state is stored here.
pub(crate) fn cz_lane_overlay_with_morph(mut config: crate::cz_lane::Config, lane: usize,
    controls: &ControlFrame, morph: MorphInput<'_>) -> crate::cz_lane::Config {
    if !config.enabled || lane >= leviathan_core::NUM_LANES
        || (controls.is_empty() && morph.is_none()) { return config; }
    let (bank, amount) = morph.map_or((None, 0.0), |(bank, amount)| (Some(bank), amount));
    for parameter in [0xC02, 0xC06, 0xC07, 0xC08, 0xC30, 0xC31] {
        let value = resolve_scalar(cz_lane_parameter_base(&config, parameter).unwrap(),
            ControlTarget::Voice { lane: lane as u8, parameter }, controls, bank, amount);
        match parameter {
            0xC02 => config.tone_b_detune_cents = value,
            0xC06 => config.chorus.depth = value,
            0xC07 => config.chorus.rate_hz = value,
            0xC08 => config.chorus.mix = value,
            0xC30 => config.tone_b_mix = value,
            0xC31 => config.macro_depth = value,
            _ => {},
        }
    }
    config
}

pub fn esq1_parameter_base(patch: &crate::esq1::Esq1Patch, performance: [f32; 3], id: u16) -> Option<f32> {
    Some(match id {
        0xB00 => f32::from(patch.filt.cutoff),
        0xB01 => f32::from(patch.filt.reso),
        0xB02..=0xB04 => f32::from(patch.oscs[usize::from(id - 0xB02)].wave),
        0xB05 => f32::from(patch.filt.pan),
        0xB06 => f32::from(patch.filt.glide),
        0xB07 => f32::from(patch.filt.dca4_env4),
        0xB08..=0xB0A => performance[usize::from(id - 0xB08)],
        0xBFF => 1.0,
        _ => return None,
    })
}

fn set_esq1_value(patch: &mut crate::esq1::Esq1Patch, performance: &mut [f32; 3], id: u16, value: f32) {
    let Some(descriptor) = parameter_descriptor(id) else { return; };
    if !value.is_finite() { return; }
    let value = value.clamp(descriptor.min, descriptor.max);
    let register = (value + 0.5) as u8;
    match id {
        0xB00 => patch.filt.cutoff = register,
        0xB01 => patch.filt.reso = register,
        0xB02..=0xB04 => patch.oscs[usize::from(id - 0xB02)].wave = register,
        0xB05 => patch.filt.pan = register,
        0xB06 => patch.filt.glide = register,
        0xB07 => patch.filt.dca4_env4 = register,
        0xB08..=0xB0A => performance[usize::from(id - 0xB08)] = value,
        _ => {},
    }
}

pub(crate) fn esq1_overlay_with_morph(
    mut patch: crate::esq1::Esq1Patch, mut performance: [f32; 3], lane: usize,
    controls: &ControlFrame, morph: MorphInput<'_>,
) -> (crate::esq1::Esq1Patch, [f32; 3]) {
    if controls.is_empty() && morph.is_none() { return (patch, performance); }
    let (bank, amount) = morph.map_or((None, 0.0), |(bank, amount)| (Some(bank), amount));
    let reached = morph.is_some() || Reach::of(controls).voices & (1 << lane) != 0;
    for parameter in 0xB00..=0xB0A {
        let mut value = esq1_parameter_base(&patch, performance, parameter).unwrap();
        if reached {
            value = resolve_scalar(value, ControlTarget::Voice { lane: lane as u8, parameter },
                controls, bank, amount);
        }
        set_esq1_value(&mut patch, &mut performance, parameter, value);
    }
    (patch, performance)
}

#[cfg(test)]
pub(crate) fn jungle_overlay(base: JungleLane, lane: usize, controls: &ControlFrame) -> JungleLane {
    jungle_overlay_with_morph(base, lane, controls, None)
}

pub(crate) fn jungle_overlay_with_morph(base: JungleLane, lane: usize, controls: &ControlFrame, morph: MorphInput<'_>) -> JungleLane {
    let mut settings = base;
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        let Some(descriptor) = parameter_descriptor(parameter) else { continue; };
        if let Some(field) = jungle_field(&mut settings, parameter) {
            *field = effective(jungle_parameter_base(&base, parameter).unwrap_or(*field), value, descriptor);
        }
    }
    visit_morph(morph, ControlTarget::Voice { lane: lane as u8, parameter: 0 }, |target, bank, m| {
        let ControlTarget::Voice { lane: target_lane, parameter } = target else { return; };
        if usize::from(target_lane) != lane { return; }
        if let Some(field) = jungle_field(&mut settings, parameter) {
            *field = morph_scalar(*field, target, bank, m);
        }
    });
    settings
}

/// Apply after legacy macro interpretation, so named fields have explicit precedence.
#[cfg(test)]
pub(crate) fn membrane_overlay(params: &mut MembraneParams, base: &MembraneParams, lane: usize, controls: &ControlFrame) {
    membrane_overlay_with_morph(params, base, lane, controls, None);
}

pub(crate) fn membrane_overlay_with_morph(params: &mut MembraneParams, base: &MembraneParams, lane: usize, controls: &ControlFrame, morph: MorphInput<'_>) {
    for value in &controls.values {
        if value.base_mix == 1.0 && value.offset == 0.0 { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane || parameter == 0x50B { continue; }
        if let (Some(descriptor), Some(field)) = (parameter_descriptor(parameter), membrane_field(params, parameter)) {
            let mut authored = *base;
            let base_value = membrane_field(&mut authored, parameter).copied().unwrap_or(*field);
            *field = effective(base_value, value, descriptor);
        }
    }
    visit_morph(morph, ControlTarget::Voice { lane: lane as u8, parameter: 0 }, |target, bank, m| {
        let ControlTarget::Voice { lane: target_lane, parameter } = target else { return; };
        if usize::from(target_lane) != lane || parameter == 0x50B { return; }
        if let Some(field) = membrane_field(params, parameter) {
            *field = morph_scalar(*field, target, bank, m);
        }
    });
}

pub(crate) fn beater_overlay_with_morph(params: &mut BeaterParams, base: &BeaterParams, lane: usize, controls: &ControlFrame, morph: MorphInput<'_>) {
    for value in &controls.values {
        if value.base_mix == 1.0 && value.offset == 0.0 { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        if let (Some(descriptor), Some(field)) = (parameter_descriptor(parameter), beater_field(params, parameter)) {
            let mut authored = *base;
            let base_value = beater_field(&mut authored, parameter).copied().unwrap_or(*field);
            *field = effective(base_value, value, descriptor);
        }
    }
    visit_morph(morph, ControlTarget::Voice { lane: lane as u8, parameter: 0 }, |target, bank, m| {
        let ControlTarget::Voice { lane: target_lane, parameter } = target else { return; };
        if usize::from(target_lane) != lane { return; }
        if let Some(field) = beater_field(params, parameter) {
            *field = morph_scalar(*field, target, bank, m);
        }
    });
}

pub(crate) fn voice_gain(lane: usize, family: u16, controls: &ControlFrame, morph: MorphInput<'_>) -> f32 {
    let mut gain = 1.0;
    for value in &controls.values {
        if value.is_identity() { continue; }
        if value.target == (ControlTarget::Voice { lane: lane as u8, parameter: family + 0xFF }) {
            if let Some(descriptor) = parameter_descriptor(family + 0xFF) { gain = effective(1.0, value, descriptor); }
        }
    }
    if let Some((bank, m)) = morph {
        gain = morph_scalar(gain, ControlTarget::Voice { lane: lane as u8, parameter: family + 0xFF }, bank, m);
    }
    gain
}

pub(crate) fn voice_actions(lane: usize, controls: &ControlFrame) -> (bool, bool) {
    let mut trigger = false;
    let mut reset = false;
    for value in &controls.values {
        if value.is_identity() { continue; }
        if matches!(value.target, ControlTarget::Voice { lane: target, .. } if usize::from(target) == lane) {
            trigger |= value.action == ControlAction::Trigger;
            reset |= value.action == ControlAction::Reset;
        }
    }
    (trigger, reset)
}

fn opm_field(patch: &mut crate::ym2151::OpmChannelPatch, id: u16) -> Option<&mut u8> {
    match id {
        0x700..=0x703 => Some(&mut patch.ops[usize::from(id - 0x700)].tl),
        0x710..=0x713 => Some(&mut patch.ops[usize::from(id - 0x710)].mul),
        0x720..=0x723 => Some(&mut patch.ops[usize::from(id - 0x720)].ar),
        0x730..=0x733 => Some(&mut patch.ops[usize::from(id - 0x730)].d1r),
        0x740..=0x743 => Some(&mut patch.ops[usize::from(id - 0x740)].rr),
        0x750 => Some(&mut patch.fb),
        _ => None,
    }
}

fn opz_field(patch: &mut crate::ym2414::OpzChannelPatch, id: u16) -> Option<&mut u8> {
    match id {
        0x700..=0x703 => Some(&mut patch.ops[usize::from(id - 0x700)].tl),
        0x710..=0x713 => Some(&mut patch.ops[usize::from(id - 0x710)].mul),
        0x720..=0x723 => Some(&mut patch.ops[usize::from(id - 0x720)].ar),
        0x730..=0x733 => Some(&mut patch.ops[usize::from(id - 0x730)].d1r),
        0x740..=0x743 => Some(&mut patch.ops[usize::from(id - 0x740)].rr),
        0x750 => Some(&mut patch.fb),
        _ => None,
    }
}

/// Shared register IDs address synthesis-order operators in either native FM backend.
pub fn opm_parameter_base(patch: &crate::ym2151::OpmChannelPatch, id: u16) -> Option<f32> {
    if id == 0x7FF { return Some(1.0); }
    let mut copy = *patch;
    opm_field(&mut copy, id).copied().map(f32::from)
}

pub fn opz_parameter_base(patch: &crate::ym2414::OpzChannelPatch, id: u16) -> Option<f32> {
    if id == 0x7FF { return Some(1.0); }
    let mut copy = *patch;
    opz_field(&mut copy, id).copied().map(f32::from)
}

pub(crate) fn opm_overlay_with_morph(base: crate::ym2151::OpmChannelPatch, lane: usize, controls: &ControlFrame, morph: MorphInput<'_>) -> crate::ym2151::OpmChannelPatch {
    let mut patch = base;
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        if let (Some(descriptor), Some(field)) = (parameter_descriptor(parameter), opm_field(&mut patch, parameter)) {
            *field = (effective(opm_parameter_base(&base, parameter).unwrap_or(f32::from(*field)), value, descriptor) + 0.5) as u8;
        }
    }
    visit_morph(morph, ControlTarget::Voice { lane: lane as u8, parameter: 0 }, |target, bank, m| {
        let ControlTarget::Voice { lane: target_lane, parameter } = target else { return; };
        if usize::from(target_lane) != lane { return; }
        if let Some(field) = opm_field(&mut patch, parameter) {
            // Keep fractional score ramps through morph; quantize the
            // final register value once, after both overlays.
            let base_value = opm_parameter_base(&base, parameter).unwrap_or(f32::from(*field));
            *field = (resolve_scalar(base_value, target, controls, Some(bank), m) + 0.5) as u8;
        }
    });
    patch
}

pub(crate) fn opz_overlay_with_morph(base: crate::ym2414::OpzChannelPatch, lane: usize, controls: &ControlFrame, morph: MorphInput<'_>) -> crate::ym2414::OpzChannelPatch {
    let mut patch = base;
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        if let (Some(descriptor), Some(field)) = (parameter_descriptor(parameter), opz_field(&mut patch, parameter)) {
            *field = (effective(opz_parameter_base(&base, parameter).unwrap_or(f32::from(*field)), value, descriptor) + 0.5) as u8;
        }
    }
    visit_morph(morph, ControlTarget::Voice { lane: lane as u8, parameter: 0 }, |target, bank, m| {
        let ControlTarget::Voice { lane: target_lane, parameter } = target else { return; };
        if usize::from(target_lane) != lane { return; }
        if let Some(field) = opz_field(&mut patch, parameter) {
            // Keep fractional score ramps through morph; quantize the
            // final register value once, after both overlays.
            let base_value = opz_parameter_base(&base, parameter).unwrap_or(f32::from(*field));
            *field = (resolve_scalar(base_value, target, controls, Some(bank), m) + 0.5) as u8;
        }
    });
    patch
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reach_covers_every_mixer_parameter_the_rack_resolves() {
        let channel = LaneChannel::dry(0.5, 0.0);
        let mut eq = crate::eq::EqSettings { enabled: true, ..Default::default() };
        for band in &mut eq.bands { band.enabled = true; }
        let drive = crate::drive::Params::default();
        for descriptor in PARAMETERS {
            let mut frame = ControlFrame::default();
            // Halve and shift, so the value moves whatever its base is.
            frame.values[0] = ControlValue {
                target: ControlTarget::Mixer { lane: 2, parameter: descriptor.id },
                base_mix: 0.5, offset: 0.1, ..Default::default()
            };
            let reach = Reach::of(&frame);
            assert!(reach.any && !reach.master && reach.voices | reach.inserts == 0);
            let id = descriptor.id;
            let moved = resolve_lane_channel(channel, 2, &frame, None, 0.0) != channel;
            assert!(!moved || reach.faders == 4, "fader {id:#x}");
            let moved = crate::eq::effective(eq, Some(2), Some(&frame), None) != eq;
            assert!(!moved || reach.eqs == 4, "eq {id:#x}");
            let moved = crate::drive::effective(drive, Some(2), DRIVE_DB, Some(&frame), None) != drive;
            assert!(!moved || reach.drives == 4, "drive {id:#x}");
        }
    }

    #[test]
    fn disorder_controls_preserve_the_authored_body_and_bound_every_scalar() {
        let base = PatchModule::DisorderResonator {
            base_hz: 261.625_58, params: crate::disorder_resonator::DisorderParams::default(),
        };
        for descriptor in PARAMETERS {
            assert_eq!(patch_supports_parameter(&base, descriptor.id),
                (0xE00..=0xE09).contains(&descriptor.id) || descriptor.id == 0xEFF);
        }
        for parameter in (0xE00..=0xE09).chain(core::iter::once(0xEFF)) {
            let descriptor = parameter_descriptor(parameter).unwrap();
            assert_eq!(patch_parameter_base(&base, parameter), Some(descriptor.default));
            for bound in [descriptor.min, descriptor.max] {
                let mut controls = ControlFrame::default();
                controls.values[0] = ControlValue {
                    target: ControlTarget::Patch { node: 42, parameter }, base_mix: 0.0,
                    offset: if bound == descriptor.min { bound - 100.0 } else { bound + 100.0 },
                    ..Default::default()
                };
                let overlay = patch_overlay(base, 42, &controls);
                let actual = if parameter == 0xEFF { overlay.gain } else {
                    patch_parameter_base(&overlay.module, parameter).unwrap()
                };
                assert_eq!(actual, bound, "parameter {parameter:#x}");
                assert!(overlay.module.valid_parameters());
                let PatchModule::DisorderResonator { params, .. } = overlay.module else { unreachable!() };
                let defaults = crate::disorder_resonator::DisorderParams::default();
                assert_eq!((params.seed, params.topology), (defaults.seed, defaults.topology));
                assert!(!overlay.trigger && !overlay.reset);
                assert_eq!(patch_overlay(base, 43, &controls).module, base);
                controls.values[0].target = ControlTarget::Voice { lane: 0, parameter };
                assert_eq!(patch_overlay(base, 42, &controls).module, base);
            }
        }
        assert!(patch_supports_action(&base, ControlAction::Trigger));
        assert!(patch_supports_action(&base, ControlAction::Reset));
        assert_eq!(parameter_descriptor(0xE09).unwrap().update, ParameterUpdate::OnTrigger);
        assert!(parameter_by_key("disorder.seed").is_none());
        assert!(parameter_by_key("disorder.topology").is_none());

        for (module, base, count) in [
            (PatchModule::Cathedral { params: Default::default() }, 0x1300, 20),
            (PatchModule::Waveset { params: Default::default() }, 0x1100, 7),
            (PatchModule::Tau { params: Default::default() }, 0x1200, 14),
            (PatchModule::Parametron { params: Default::default() }, 0x1400, 10),
        ] {
            for id in (base..base+count).chain(core::iter::once(base+255)) {
                assert_eq!(patch_parameter_base(&module, id), Some(parameter_descriptor(id).unwrap().default));
            }
        }
        let aggregate = PatchModule::Aggregate { params: Default::default() };
        for id in (0x1000..=0x1006).chain(core::iter::once(0x10FF)) {
            assert_eq!(patch_parameter_base(&aggregate, id), Some(parameter_descriptor(id).unwrap().default));
        }
        assert!(patch_supports_action(&aggregate, ControlAction::Trigger));

        let coda_base = PatchModule::CodaVowel {
            params: crate::coda_vowel::CodaVowelParams::default(),
        };
        for parameter in (0xF00..=0xF0E).chain(core::iter::once(0xFFF)) {
            let descriptor = parameter_descriptor(parameter).unwrap();
            assert_eq!(patch_parameter_base(&coda_base, parameter), Some(descriptor.default));
        }
        assert!(patch_supports_action(&coda_base, ControlAction::Trigger));
        assert!(patch_supports_action(&coda_base, ControlAction::Reset));
    }

    #[test]
    fn cz_and_chorus_controls_are_bounded_scoped_and_match_defaults() {
        let cz = PatchModule::Cz5000 {
            tone_a: Default::default(), tone_b: Default::default(), perf: Default::default(),
        };
        let chorus = PatchModule::Mn3209Chorus { params: Default::default() };
        for (base, first, last, gain) in [(cz, 0xC00, 0xC0D, 0xCFF), (chorus, 0xD00, 0xD07, 0xDFF)] {
            assert!(base.valid_parameters());
            for descriptor in PARAMETERS {
                let supported = (first..=last).contains(&descriptor.id) || descriptor.id == gain;
                assert_eq!(patch_supports_parameter(&base, descriptor.id), supported);
            }
            for parameter in (first..=last).chain(core::iter::once(gain)) {
                let descriptor = parameter_descriptor(parameter).unwrap();
                assert_eq!(patch_parameter_base(&base, parameter), Some(descriptor.default));
                for bound in [descriptor.min, descriptor.max] {
                    let mut controls = ControlFrame::default();
                    controls.values[0] = ControlValue {
                        target: ControlTarget::Patch { node: 42, parameter }, base_mix: 0.0,
                        offset: if bound == descriptor.min { bound - 10.0 } else { bound + 10.0 },
                        ..Default::default()
                    };
                    let overlay = patch_overlay(base, 42, &controls);
                    let actual = if parameter == gain { overlay.gain } else {
                        patch_parameter_base(&overlay.module, parameter).unwrap()
                    };
                    assert_eq!(actual, bound, "parameter {parameter:#x}");
                    assert!(overlay.module.valid_parameters());
                    let other_node = patch_overlay(base, 43, &controls);
                    assert_eq!(other_node.module, base);
                    assert_eq!(other_node.gain, 1.0);
                    controls.values[0].target = ControlTarget::Voice { lane: 0, parameter };
                    assert_eq!(patch_overlay(base, 42, &controls).module, base);
                }
            }
        }
        for parameter in [0xC04, 0xC05, 0xC0A] {
            assert_eq!(parameter_descriptor(parameter).unwrap().update, ParameterUpdate::OnTrigger);
        }
        for parameter in [0xC02, 0xC0B, 0xC0C, 0xC0D, 0xD07] {
            assert_eq!(parameter_descriptor(parameter).unwrap().update, ParameterUpdate::Continuous);
        }
    }

    #[test]
    fn cz_signed_octaves_split_and_modes_quantize_after_score_and_morph() {
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        let cz = PatchModule::Cz5000 {
            tone_a: Default::default(), tone_b: Default::default(), perf: Default::default(),
        };
        let chorus = PatchModule::Mn3209Chorus { params: Default::default() };
        // At a half morph, 0.6 towards 0 becomes 0.3, not the 0.5 that
        // would result from rounding the score first. Check both signs.
        for (base, parameter, score, endpoint, expected) in [
            (cz, 0xC0A, 60.6, 60.0, 60.0),
            (cz, 0xC0B, 0.6, 0.0, 0.0),
            (cz, 0xC0C, -0.6, 0.0, 0.0),
            (cz, 0xC0D, 0.6, 0.0, 0.0),
            (chorus, 0xD07, 0.6, 0.0, 0.0),
            (cz, 0xC02, -0.6, 0.0, -0.3),
            (chorus, 0xD05, 0.004, 0.0, 0.002),
        ] {
            let target = ControlTarget::Patch { node: 42, parameter };
            let mut frame = ControlFrame::default();
            frame.values[0] = ControlValue { target, base_mix: 0.0, offset: score, ..Default::default() };
            let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
            bank.snapshots[1].entries[0] = MorphEntry { target, value: endpoint, depth: 1.0 };
            let plan = CompiledMorph::new(&bank);
            let overlay = patch_overlay_with_morph(base, 42, &frame, Some((&plan, 0.5)));
            let actual = patch_parameter_base(&overlay.module, parameter).unwrap();
            assert!((actual - expected).abs() < 1.0e-6, "parameter {parameter:#x}: {actual}");
            assert!(overlay.module.valid_parameters());
        }
        for (score, expected) in [(-1.6, -2.0), (-0.6, -1.0), (-0.3, 0.0), (0.6, 1.0)] {
            let mut frame = ControlFrame::default();
            frame.values[0] = ControlValue {
                target: ControlTarget::Patch { node: 42, parameter: 0xC0C },
                base_mix: 0.0, offset: score, ..Default::default()
            };
            assert_eq!(patch_parameter_base(&patch_overlay(cz, 42, &frame).module, 0xC0C), Some(expected));
        }
    }

    #[test]
    fn cz_lane_automation_preserves_explicit_enable_tone_mix_and_authored_tones() {
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        let authored = crate::cz_lane::Config {
            tone_b: Some(crate::cz_env::CzTonePatch::preset(crate::cz_env::CzPreset::ElectricPiano8Stage)),
            ..Default::default()
        };
        let parameters = [0xC02, 0xC06, 0xC07, 0xC08, 0xC30, 0xC31];
        let mut frame = ControlFrame::default();
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        for (index, &parameter) in parameters.iter().enumerate() {
            let target = ControlTarget::Voice { lane: 1, parameter };
            frame.values[index] = ControlValue { target, base_mix: 0.0, offset: 1.0, ..Default::default() };
            bank.snapshots[1].entries[index] = MorphEntry { target, value: 0.5, depth: 1.0 };
            assert_eq!(cz_lane_parameter_base(&authored, parameter), None);
        }
        let plan = CompiledMorph::new(&bank);
        assert_eq!(cz_lane_overlay_with_morph(authored, 1, &frame, Some((&plan, 0.5))), authored);
        let enabled = crate::cz_lane::Config { enabled: true, ..authored };
        for descriptor in PARAMETERS {
            assert_eq!(cz_lane_parameter_base(&enabled, descriptor.id).is_some(), parameters.contains(&descriptor.id));
        }
        assert_eq!(cz_lane_overlay_with_morph(enabled, 0, &frame, Some((&plan, 0.5))), enabled);
        assert_eq!(cz_lane_overlay_with_morph(enabled, 257, &frame, Some((&plan, 0.5))), enabled);
        let overlay = cz_lane_overlay_with_morph(enabled, 1, &frame, Some((&plan, 0.5)));
        for parameter in parameters {
            assert_eq!(cz_lane_parameter_base(&overlay, parameter), Some(0.75));
        }
        assert!(overlay.enabled);
        assert!(!overlay.tone_mix, "controls must not turn on the second oscillator implicitly");
        assert_eq!(overlay.tone_b, authored.tone_b);
        assert!(overlay.is_valid());
        assert_eq!(cz_lane_overlay_with_morph(enabled, 1, &ControlFrame::default(), None), enabled);
    }

    #[test]
    fn chorus_accepts_reset_but_cannot_be_triggered() {
        let chorus = PatchModule::Mn3209Chorus { params: Default::default() };
        let cz = PatchModule::Cz5000 {
            tone_a: Default::default(), tone_b: Default::default(), perf: Default::default(),
        };
        assert!(!patch_supports_action(&chorus, ControlAction::Trigger));
        assert!(patch_supports_action(&chorus, ControlAction::Reset));
        assert!(patch_supports_action(&cz, ControlAction::Trigger));
        assert!(patch_supports_action(&cz, ControlAction::Reset));
        let mut controls = ControlFrame::default();
        controls.values[0] = ControlValue {
            target: ControlTarget::Patch { node: 42, parameter: 0 },
            action: ControlAction::Trigger, ..Default::default()
        };
        assert!(!patch_overlay(chorus, 42, &controls).trigger);
        assert!(patch_overlay(cz, 42, &controls).trigger);
        controls.values[0].action = ControlAction::Reset;
        assert!(patch_overlay(chorus, 42, &controls).reset);
        assert_eq!(patch_overlay(chorus, 42, &controls).module, chorus);
    }

    #[test]
    fn esq1_register_and_performance_targets_are_bounded_and_scoped() {
        let patch = crate::esq1::Esq1Preset::CurtisBrassPad.patch();
        let performance = [0.2, 0.3, 0.4];
        let base = PatchModule::Esq1Voice {
            patch, performance, wave_scan_mode: false, bytebus_modes: false,
        };
        for parameter in (0xB00..=0xB0A).chain(core::iter::once(0xBFF)) {
            let descriptor = parameter_descriptor(parameter).unwrap();
            assert!(patch_supports_parameter(&base, parameter));
            let mut controls = ControlFrame::default();
            controls.values[0] = ControlValue {
                target: ControlTarget::Patch { node: 42, parameter },
                base_mix: 0.0, offset: descriptor.max + 5.0,
                ..Default::default()
            };
            let overlay = patch_overlay(base, 42, &controls);
            let actual = if parameter == 0xBFF { overlay.gain } else {
                patch_parameter_base(&overlay.module, parameter).unwrap()
            };
            assert_eq!(actual, descriptor.max, "parameter {parameter:#x}");
            assert_eq!(patch_overlay(base, 43, &controls).module, base);
            assert_eq!(esq1_overlay_with_morph(patch, performance, 0, &controls, None), (patch, performance),
                "patch controls must not reach tracker voices");
            controls.values[0].target = ControlTarget::Voice { lane: 1, parameter };
            assert_eq!(patch_overlay(base, 42, &controls).module, base);
            assert_eq!(esq1_overlay_with_morph(patch, performance, 0, &controls, None), (patch, performance));
            if parameter != 0xBFF {
                let (voice, sources) = esq1_overlay_with_morph(patch, performance, 1, &controls, None);
                assert_eq!(esq1_parameter_base(&voice, sources, parameter), Some(descriptor.max));
            }
        }
        assert!(!patch_supports_parameter(&base, 0xA00));
        assert!(patch_supports_action(&base, ControlAction::Trigger));
        assert_eq!(patch, crate::esq1::Esq1Preset::CurtisBrassPad.patch());
        assert_eq!(performance, [0.2, 0.3, 0.4]);
    }

    #[test]
    fn esq1_score_and_morph_quantize_registers_once_and_keep_expression_fractional() {
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        let patch = crate::esq1::Esq1Patch::default();
        let base = PatchModule::Esq1Voice {
            patch, performance: [0.0; 3], wave_scan_mode: false, bytebus_modes: false,
        };
        // At a half morph, score 0.6 becomes 0.3. Rounding the score first
        // would incorrectly yield register 1 instead of 0.
        for parameter in 0xB00..=0xB0A {
            for target in [ControlTarget::Voice { lane: 0, parameter }, ControlTarget::Patch { node: 42, parameter }] {
                let mut frame = ControlFrame::default();
                frame.values[0] = ControlValue { target, base_mix: 0.0, offset: 0.6, ..Default::default() };
                let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
                bank.snapshots[1].entries[0] = MorphEntry { target, value: 0.0, depth: 1.0 };
                let plan = CompiledMorph::new(&bank);
                let expected = if parameter < 0xB08 { 0.0 } else { 0.3 };
                let actual = match target {
                    ControlTarget::Voice { .. } => {
                        let (voice, sources) = esq1_overlay_with_morph(patch, [0.0; 3], 0, &frame, Some((&plan, 0.5)));
                        esq1_parameter_base(&voice, sources, parameter).unwrap()
                    }
                    _ => patch_parameter_base(&patch_overlay_with_morph(base, 42, &frame, Some((&plan, 0.5))).module, parameter).unwrap(),
                };
                assert!((actual - expected).abs() < 1.0e-6, "parameter {parameter:#x}: {actual}");
            }
        }
    }

    #[test]
    fn droid_targets_cover_all_fields_and_quantize_after_morph() {
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        let base = PatchModule::DroidGraph { params: Default::default() };
        for parameter in (0xA00..=0xA0D).chain(core::iter::once(0xAFF)) {
            let descriptor = parameter_descriptor(parameter).unwrap();
            assert!(patch_supports_parameter(&base, parameter));
            let mut controls = ControlFrame::default();
            controls.values[0] = ControlValue {
                target: ControlTarget::Patch { node: 42, parameter },
                base_mix: 0.0,
                offset: descriptor.max + 5.0,
                ..Default::default()
            };
            let overlay = patch_overlay(base, 42, &controls);
            let value = if parameter == 0xAFF { overlay.gain } else {
                patch_parameter_base(&overlay.module, parameter).unwrap()
            };
            assert_eq!(value, descriptor.max, "parameter {parameter:#x}");
            assert_eq!(patch_overlay(base, 43, &controls).module, base);
        }
        assert!(!patch_supports_parameter(&base, 0x900));
        for parameter in [0xA00, 0xA05, 0xA06, 0xA0C, 0xA0D] {
            let target = ControlTarget::Patch { node: 42, parameter };
            let mut controls = ControlFrame::default();
            controls.values[0] = ControlValue { target, base_mix: 0.0, offset: 0.6, ..Default::default() };
            let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
            bank.snapshots[1].entries[0] = MorphEntry { target, value: 0.0, depth: 1.0 };
            let plan = CompiledMorph::new(&bank);
            for amount in [0.0, 0.25, 0.5, 0.75, 1.0] {
                let overlay = patch_overlay_with_morph(base, 42, &controls, Some((&plan, amount)));
                let expected = (resolve_scalar(0.0, target, &controls, Some(&plan), amount) + 0.5) as usize;
                assert_eq!(patch_parameter_base(&overlay.module, parameter), Some(expected as f32));
            }
        }
        assert_eq!(base, PatchModule::DroidGraph { params: Default::default() });
    }

    #[test]
    fn native_fm_quantizes_once_after_fractional_score_and_morph() {
        use leviathan_core::morph::MorphEntry;
        use leviathan_core::morph_compiled::CompiledMorph;
        let target = ControlTarget::Voice { lane: 0, parameter: 0x700 };
        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue { target, base_mix: 0.0, offset: 0.6, ..Default::default() };
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry { target, value: 0.0, depth: 1.0 };
        let plan = CompiledMorph::new(&bank);
        let opm = crate::ym2151::OpmChannelPatch::default();
        let opz = crate::ym2414::OpzChannelPatch::default();
        for m in [0.0, 0.25, 0.5, 0.75, 1.0] {
            let a = opm_overlay_with_morph(opm, 0, &frame, Some((&plan, m)));
            let b = opz_overlay_with_morph(opz, 0, &frame, Some((&plan, m)));
            let expected = (resolve_scalar(0.0, target, &frame, Some(&plan), m) + 0.5) as u8;
            assert_eq!(a.ops[0].tl, expected);
            assert_eq!(b.ops[0].tl, expected);
        }
    }

    #[test]
    fn stable_registry_is_unique_ordered_and_has_valid_ranges() {
        for (index, descriptor) in PARAMETERS.iter().enumerate() {
            assert!(descriptor.min.is_finite() && descriptor.max.is_finite());
            assert!(descriptor.min <= descriptor.default && descriptor.default <= descriptor.max);
            assert_eq!(parameter_descriptor(descriptor.id), Some(descriptor));
            assert_eq!(parameter_by_key(descriptor.key), Some(descriptor));
            assert!(PARAMETERS[..index].iter().all(|previous| previous.id < descriptor.id && previous.key != descriptor.key));
        }
        assert!(parameter_descriptor(0).is_none());
        assert!(parameter_descriptor(0x1FE).is_none());
    }

    #[test]
    fn affine_overlay_restores_live_base_and_rejects_foreign_fields() {
        let mut base = PatchModule::AquiferSwarm { params: AquiferSwarmParams::default() };
        let mut controls = ControlFrame::default();
        controls.values[0] = ControlValue { target: ControlTarget::Patch { node: 42, parameter: 0x104 },
            base_mix: 0.5, offset: 0.2, ..ControlValue::default() };
        let overlay = patch_overlay(base, 42, &controls);
        assert_eq!(patch_parameter_base(&overlay.module, 0x104), Some(0.36));
        assert_eq!(patch_parameter_base(&base, 0x104), Some(0.32));
        assert_eq!(patch_overlay(base, 43, &controls).module, base);
        // Editing the authored base changes the live affine result without a graph edit.
        if let PatchModule::AquiferSwarm { params } = &mut base { params.duty_cycle = 0.6; }
        assert_eq!(patch_parameter_base(&patch_overlay(base, 42, &controls).module, 0x104), Some(0.5));
        controls.values[0].base_mix = 1.0;
        controls.values[0].offset = 0.0;
        assert_eq!(patch_overlay(base, 42, &controls).module, base);
        controls.values[0].offset = f32::NAN;
        assert_eq!(patch_overlay(base, 42, &controls).module, base);
        controls.values[0].target = ControlTarget::Patch { node: 42, parameter: 0x200 };
        controls.values[0].base_mix = 0.0;
        controls.values[0].offset = 800.0;
        assert_eq!(patch_overlay(base, 42, &controls).module, base);
    }

    #[test]
    fn disabled_jungle_models_are_never_enabled_by_a_lock() {
        let base = JungleLane::default();
        for id in 0x400..=0x406 { assert!(jungle_parameter_base(&base, id).is_none()); }
        let mut controls = ControlFrame::default();
        controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0x400 },
            base_mix: 0.0, offset: 1.0, ..ControlValue::default() };
        assert_eq!(jungle_overlay(base, 0, &controls), base);
        let configured = JungleLane::s950();
        assert_eq!(jungle_parameter_base(&configured, 0x405), Some(26000.0));
        assert_eq!(jungle_parameter_base(&configured, 0x406), Some(9000.0));
    }

    #[test]
    fn named_percussion_fields_win_macros_but_identity_leaves_them_intact() {
        let base = MembraneParams::default();
        let mut macro_params = base;
        macro_params.decay = 0.8;
        let mut controls = ControlFrame::default();
        controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 1, parameter: 0x500 },
            base_mix: 0.0, offset: 0.2, ..ControlValue::default() };
        membrane_overlay(&mut macro_params, &base, 1, &controls);
        assert_eq!(macro_params.decay, 0.2);
        macro_params.decay = 0.8;
        controls.values[0].base_mix = 1.0;
        controls.values[0].offset = 0.0;
        membrane_overlay(&mut macro_params, &base, 1, &controls);
        assert_eq!(macro_params.decay, 0.8);
        assert_eq!(base, MembraneParams::default());
    }

    #[test]
    fn effective_identity_returns_base_unchanged() {
        let descriptor = &PARAMETERS[0];
        let value = ControlValue::default();
        assert_eq!(effective(5.0, &value, descriptor), 5.0);
    }

    #[test]
    fn effective_clamps_to_descriptor_range() {
        let descriptor = &PARAMETERS[0];
        let value = ControlValue { base_mix: 1.0, offset: 1.0e9, ..ControlValue::default() };
        let out = effective(5.0, &value, descriptor);
        assert_eq!(out, descriptor.max);
        let value = ControlValue { base_mix: 1.0, offset: -1.0e9, ..ControlValue::default() };
        assert_eq!(effective(5.0, &value, descriptor), descriptor.min);
    }

    #[test]
    fn effective_non_finite_result_falls_back_to_base() {
        let descriptor = &PARAMETERS[0];
        let value = ControlValue { base_mix: f32::NAN, offset: 0.0, ..ControlValue::default() };
        assert_eq!(effective(5.0, &value, descriptor), 5.0);
        let value = ControlValue { base_mix: 1.0, offset: f32::INFINITY, ..ControlValue::default() };
        assert_eq!(effective(5.0, &value, descriptor), 5.0);
    }

    #[test]
    fn parameter_lookup_misses_return_none() {
        assert_eq!(parameter_descriptor(0x0000), None);
        assert_eq!(parameter_descriptor(0xFFFF), None);
        assert_eq!(parameter_by_key("does.not.exist"), None);
        assert_eq!(parameter_by_key(""), None);
    }

    #[test]
    fn parameter_descriptor_is_deterministic() {
        let first = parameter_descriptor(0x100);
        let second = parameter_descriptor(0x100);
        assert_eq!(first.map(|d| d.key), second.map(|d| d.key));
        assert_eq!(parameter_by_key("aquifer.base_hz").map(|d| d.id), Some(0x100));
    }

    #[test]
    fn voice_actions_ignore_identity_and_wrong_lane() {
        let controls = ControlFrame::default();
        assert_eq!(voice_actions(0, &controls), (false, false));

        let mut controls = ControlFrame::default();
        controls.values[0] = ControlValue { target: ControlTarget::Voice { lane: 1, parameter: 0x100 },
            action: ControlAction::Trigger, ..ControlValue::default() };
        assert_eq!(voice_actions(0, &controls), (false, false));
        assert_eq!(voice_actions(1, &controls), (true, false));

        controls.values[1] = ControlValue { target: ControlTarget::Voice { lane: 0, parameter: 0x101 },
            action: ControlAction::Reset, ..ControlValue::default() };
        assert_eq!(voice_actions(0, &controls), (false, true));
    }

    #[test]
    fn patch_supports_action_none_and_reset_are_always_true() {
        let module = PatchModule::AquiferSwarm { params: AquiferSwarmParams::default() };
        assert!(patch_supports_action(&module, ControlAction::None));
        assert!(patch_supports_action(&module, ControlAction::Reset));
    }

    #[test]
    fn patch_supports_parameter_is_false_for_unknown_id() {
        let module = PatchModule::AquiferSwarm { params: AquiferSwarmParams::default() };
        assert!(!patch_supports_parameter(&module, 0x0000));
        assert!(!patch_supports_parameter(&module, 0xFFFF));
    }
}

#[cfg(test)]
mod morph_resolution_tests {
    use super::*;
    use leviathan_core::morph::MorphEntry;

    #[test]
    fn scalar_resolution_blends_morph_over_control() {
        let target = ControlTarget::Mixer { lane: 0, parameter: MIXER_LEVEL };
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry { target, value: 0.75, depth: 1.0 };
        let resolved = resolve_scalar(0.25, target, &ControlFrame::default(), Some(&bank), 0.5);
        assert!((resolved - 0.5).abs() < 1e-6);
    }

    #[test]
    fn scalar_resolution_clamps_to_descriptor() {
        let target = ControlTarget::Master { parameter: MASTER_DELAY_SEND };
        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue { target, base_mix: 0.0, offset: 5.0, ..Default::default() };
        assert_eq!(resolve_scalar(0.0, target, &frame, None, 0.0), 1.0);
    }

    #[test]
    fn scalar_resolution_applies_affine_overlay_then_morph() {
        let target = ControlTarget::LaneInsert { lane: 2, parameter: INSERT_RATE };
        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue { target, base_mix: 0.5, offset: 0.1, ..Default::default() };
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry { target, value: 1.0, depth: 1.0 };
        let resolved = resolve_scalar(0.3, target, &frame, Some(&bank), 0.25);
        assert!((resolved - 0.4375).abs() < 1e-6);
    }

    #[test]
    fn stepped_resolution_thresholds_at_half() {
        let target = ControlTarget::Master { parameter: MASTER_BEND_FREEZE };
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry { target, value: 0.0, depth: 1.0 };
        bank.snapshots[1].entries[0] = MorphEntry { target, value: 1.0, depth: 1.0 };
        let frame = ControlFrame::default();
        assert!(!resolve_stepped_scalar(0.5, target, &frame, Some(&bank), 0.49));
        assert!(resolve_stepped_scalar(0.5, target, &frame, Some(&bank), 0.51));
    }

    #[test]
    fn lane_channel_resolution_morphs_each_target() {
        let base = LaneChannel { level: 1.0, pan: 0.0, delay_send: 0.0, fx_send: 0.0 };
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] =
            MorphEntry { target: ControlTarget::Mixer { lane: 0, parameter: MIXER_DELAY_SEND }, value: 0.8, depth: 1.0 };
        let resolved = resolve_lane_channel(base, 0, &ControlFrame::default(), Some(&bank), 1.0);
        assert!((resolved.delay_send - 0.8).abs() < 1e-6);
        assert_eq!(resolved.level, 1.0);
        assert_eq!(resolved.pan, 0.0);
    }

    #[test]
    fn master_optical_and_timeline_morph_resolve_cleanly() {
        assert!(ControlTarget::Master { parameter: MASTER_DELAY_SEND }.is_valid());
        assert!(ControlTarget::Optical { parameter: OPTICAL_GAIN }.is_valid());
        assert!(ControlTarget::Performance { parameter: PERFORMANCE_MORPH }.is_valid());

        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue {
            target: ControlTarget::Performance { parameter: PERFORMANCE_MORPH },
            base_mix: 0.0,
            offset: 0.75,
            ..Default::default()
        };
        assert!((resolve_morph_value(0.2, &frame) - 0.75).abs() < 1e-6);

        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Master { parameter: MASTER_BEND_SHIFT },
            value: 0.9,
            depth: 1.0,
        };
        bank.snapshots[1].entries[1] = MorphEntry {
            target: ControlTarget::Master { parameter: MASTER_BEND_FREEZE },
            value: 1.0,
            depth: 1.0,
        };
        bank.snapshots[1].entries[2] = MorphEntry {
            target: ControlTarget::Optical { parameter: OPTICAL_GAIN },
            value: 0.85,
            depth: 1.0,
        };
        let bender = resolve_bender_params(crate::BenderParams::default(), &ControlFrame::default(), Some(&bank), 0.75);
        assert!(bender.shift_norm > 0.75 && bender.freeze);
        let opt = resolve_optical_params(crate::optical_reader::OpticalParams::default(), &ControlFrame::default(), Some(&bank), 1.0);
        assert!((opt.gain - 0.85).abs() < 1e-6);
    }

    #[test]
    fn resolve_return_controls_empty_frame_no_bank_returns_bases() {
        let base_centre = [0.5, 0.5];
        let frame = ControlFrame::default();
        let result = resolve_return_controls(base_centre, &frame, None, 0.0);
        assert_eq!(result.offset, 0.0);
        assert_eq!(result.centre, base_centre);
    }

    #[test]
    fn resolve_return_controls_offset_from_frame_and_clamped() {
        let base_centre = [0.5, 0.5];
        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue {
            target: ControlTarget::Optical { parameter: RETURN_THRESHOLD_OFFSET },
            base_mix: 1.0,
            offset: 0.3,
            ..Default::default()
        };
        let result = resolve_return_controls(base_centre, &frame, None, 0.0);
        assert!((result.offset - 0.3).abs() < 1e-6);
        assert_eq!(result.centre, base_centre);

        let mut frame2 = ControlFrame::default();
        frame2.values[0] = ControlValue {
            target: ControlTarget::Optical { parameter: RETURN_THRESHOLD_OFFSET },
            base_mix: 1.0,
            offset: 5.0,
            ..Default::default()
        };
        let result2 = resolve_return_controls(base_centre, &frame2, None, 0.0);
        assert_eq!(result2.offset, 1.0);
    }

    #[test]
    fn pickup_looper_control_parameters_are_sorted_and_overlay_cleanly() {
        for pair in PARAMETERS.windows(2) {
            assert!(pair[0].id < pair[1].id, "PARAMETERS must stay strictly sorted");
        }
        let base = PatchModule::PickupLooper { feedback: 0.5, beats: 4.0, gain: 1.0 };
        assert!(patch_supports_parameter(&base, PICKUP_LOOPER_FEEDBACK));
        assert!(patch_supports_parameter(&base, PICKUP_LOOPER_BEATS));
        assert!(patch_supports_parameter(&base, PICKUP_LOOPER_GAIN));
        assert!(patch_supports_parameter(&base, 0x9FF));
        assert!(patch_supports_action(&base, ControlAction::Trigger));
        assert!(patch_supports_action(&base, ControlAction::Reset));

        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue {
            target: ControlTarget::Patch { node: 9, parameter: PICKUP_LOOPER_FEEDBACK },
            base_mix: 0.0,
            offset: 0.8,
            ..Default::default()
        };
        frame.values[1] = ControlValue {
            target: ControlTarget::Patch { node: 9, parameter: PICKUP_LOOPER_BEATS },
            base_mix: 0.0,
            offset: 8.0,
            ..Default::default()
        };
        frame.values[2] = ControlValue {
            target: ControlTarget::Patch { node: 9, parameter: 0x9FF },
            base_mix: 0.0,
            offset: 1.5,
            ..Default::default()
        };
        let overlay = patch_overlay(base, 9, &frame);
        assert_eq!(overlay.module, PatchModule::PickupLooper { feedback: 0.8, beats: 8.0, gain: 1.0 });
        assert!((overlay.gain - 1.5).abs() < 1e-6);
    }
}
