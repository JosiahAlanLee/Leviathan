// SPDX-License-Identifier: BSD-3-Clause
//! Stable, typed native parameter addresses and allocation-free runtime overlays.
//!
//! IDs are a project-format contract. Never renumber or recycle one. Saved editor
//! settings remain the base; a ControlFrame is an ephemeral affine overlay. Enum,
//! topology, sample import and buffer-rebuilding controls deliberately have no ID.
use leviathan_core::control::{ControlAction, ControlFrame, ControlTarget, ControlValue};
use crate::{aquifer_swarm::AquiferSwarmParams, dual_av_osc::DualAvOscParams,
    murzin_ans::AnsParams, bessel_membrane::MembraneParams, beater_impulse::BeaterParams,
    jungle_sampler::JungleLane, jungle_stretch::GateRelease,
    jungle_converter::ConverterModel, jungle_filter::FilterModel,
    patchbay::PatchModule, PercLaneMode};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParameterUpdate {
    /// Read without resetting synthesis; a module may have an internal control rate.
    Continuous,
    /// Attack geometry is latched by the physical voice at its next trigger.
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

pub const PARAMETERS: &[ParameterDescriptor] = &[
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
    ParameterDescriptor { id: 0x3FF, key: "ans.output_gain", name: "Output gain", unit: "x", min: 0.0, max: 2.0, default: 1.0, update: ParameterUpdate::Continuous },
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
];

pub fn parameter_descriptor(id: u16) -> Option<&'static ParameterDescriptor> {
    PARAMETERS.binary_search_by_key(&id, |descriptor| descriptor.id).ok().map(|index| &PARAMETERS[index])
}

pub fn parameter_by_key(key: &str) -> Option<&'static ParameterDescriptor> {
    PARAMETERS.iter().find(|descriptor| descriptor.key == key)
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
        _ => None,
    }
}

fn patch_field(module: &mut PatchModule, id: u16) -> Option<&mut f32> {
    match module {
        PatchModule::AquiferSwarm { params } => aquifer_field(params, id),
        PatchModule::DualAvOsc { params } => dual_av_field(params, id),
        PatchModule::MurzinAns { params } => ans_field(params, id),
        PatchModule::BesselMembrane { base_hz, params } => {
            if id == 0x540 { Some(base_hz) } else { membrane_field(params, id) }
        }
        PatchModule::BeaterImpulse { base_hz, params } => {
            if id == 0x640 { Some(base_hz) } else { beater_field(params, id) }
        }
        _ => None,
    }
}

pub fn patch_parameter_base(module: &PatchModule, id: u16) -> Option<f32> {
    if patch_family(module).is_some_and(|family| id == family + 0xFF) { return Some(1.0); }
    let mut copy = *module;
    patch_field(&mut copy, id).copied()
}

pub fn patch_supports_parameter(module: &PatchModule, id: u16) -> bool {
    patch_parameter_base(module, id).is_some()
}

/// Trigger excites AV/swarm, restarts the ANS scan, or strikes a physical drum.
/// Reset clears a node's owned DSP state. Neither operation changes its base.
pub fn patch_supports_action(module: &PatchModule, action: ControlAction) -> bool {
    match action {
        ControlAction::None => true,
        ControlAction::Reset => true,
        ControlAction::Trigger => patch_family(module).is_some(),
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
        PercLaneMode::Classic => None,
    }
}

#[derive(Clone, Copy)]
pub(crate) struct PatchOverlay {
    pub module: PatchModule,
    pub gain: f32,
    pub trigger: bool,
    pub reset: bool,
}

pub(crate) fn patch_overlay(base: PatchModule, node_id: u16, controls: &ControlFrame) -> PatchOverlay {
    let mut overlay = PatchOverlay { module: base, gain: 1.0, trigger: false, reset: false };
    if controls.is_empty() { return overlay; }
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Patch { node, parameter } = value.target else { continue; };
        if node != node_id { continue; }
        match value.action {
            ControlAction::Trigger => overlay.trigger = patch_supports_action(&base, value.action),
            ControlAction::Reset => overlay.reset = true,
            ControlAction::None => {},
        }
        let Some(descriptor) = parameter_descriptor(parameter) else { continue; };
        if patch_family(&base).is_some_and(|family| parameter == family + 0xFF) {
            overlay.gain = effective(1.0, value, descriptor);
        } else if let Some(field) = patch_field(&mut overlay.module, parameter) {
            // Evaluate against the authored value, even if two control lanes target it.
            *field = effective(patch_parameter_base(&base, parameter).unwrap_or(*field), value, descriptor);
        }
    }
    overlay
}

pub(crate) fn jungle_overlay(base: JungleLane, lane: usize, controls: &ControlFrame) -> JungleLane {
    let mut settings = base;
    if controls.is_empty() { return settings; }
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        let Some(descriptor) = parameter_descriptor(parameter) else { continue; };
        if let Some(field) = jungle_field(&mut settings, parameter) {
            *field = effective(jungle_parameter_base(&base, parameter).unwrap_or(*field), value, descriptor);
        }
    }
    settings
}

/// Apply after legacy macro interpretation, so named fields have explicit precedence.
pub(crate) fn membrane_overlay(params: &mut MembraneParams, base: &MembraneParams, lane: usize, controls: &ControlFrame) {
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
}

pub(crate) fn beater_overlay(params: &mut BeaterParams, base: &BeaterParams, lane: usize, controls: &ControlFrame) {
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
}

pub(crate) fn voice_gain(lane: usize, family: u16, controls: &ControlFrame) -> f32 {
    let mut gain = 1.0;
    for value in &controls.values {
        if value.is_identity() { continue; }
        if value.target == (ControlTarget::Voice { lane: lane as u8, parameter: family + 0xFF }) {
            if let Some(descriptor) = parameter_descriptor(family + 0xFF) { gain = effective(1.0, value, descriptor); }
        }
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

pub(crate) fn opm_overlay(base: crate::ym2151::OpmChannelPatch, lane: usize, controls: &ControlFrame) -> crate::ym2151::OpmChannelPatch {
    let mut patch = base;
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        if let (Some(descriptor), Some(field)) = (parameter_descriptor(parameter), opm_field(&mut patch, parameter)) {
            *field = (effective(opm_parameter_base(&base, parameter).unwrap_or(f32::from(*field)), value, descriptor) + 0.5) as u8;
        }
    }
    patch
}

pub(crate) fn opz_overlay(base: crate::ym2414::OpzChannelPatch, lane: usize, controls: &ControlFrame) -> crate::ym2414::OpzChannelPatch {
    let mut patch = base;
    for value in &controls.values {
        if value.is_identity() { continue; }
        let ControlTarget::Voice { lane: target_lane, parameter } = value.target else { continue; };
        if usize::from(target_lane) != lane { continue; }
        if let (Some(descriptor), Some(field)) = (parameter_descriptor(parameter), opz_field(&mut patch, parameter)) {
            *field = (effective(opz_parameter_base(&base, parameter).unwrap_or(f32::from(*field)), value, descriptor) + 0.5) as u8;
        }
    }
    patch
}

#[cfg(test)]
mod tests {
    use super::*;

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
