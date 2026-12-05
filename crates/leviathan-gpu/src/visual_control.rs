//! Score overlays for the existing 64-byte visual uniform contract.
//!
//! A target changes the current CV-derived value; it never writes back into
//! the pattern or removes that source. Scene-dependent fields retain their
//! existing shader meanings. Reset is consumed by the visual timeline, not
//! by this scalar mapper. There is no generic visual Trigger operation.

use leviathan_core::control::{ControlFrame, ControlTarget};
use leviathan_core::morph::MorphBank;
use leviathan_core::CvFrame;

use crate::VisualUniforms;

#[derive(Clone, Copy, Debug)]
pub struct VisualParameterDescriptor {
    pub id: u16,
    pub label: &'static str,
    pub unit: &'static str,
    pub min: f32,
    pub max: f32,
}

/// IDs are project-format identities. Field M/N and gate-derived accents have
/// scene-dependent meanings; custom shaders may use these fields differently.
pub const VISUAL_PARAMETERS: &[VisualParameterDescriptor] = &[
    VisualParameterDescriptor { id: 1, label: "Zoom", unit: "", min: 0.0, max: 1.0 },
    VisualParameterDescriptor { id: 2, label: "Roll", unit: "π rad", min: -1.0, max: 1.0 },
    VisualParameterDescriptor { id: 3, label: "Feedback", unit: "", min: 0.0, max: 0.98 },
    VisualParameterDescriptor { id: 4, label: "Red pulse", unit: "", min: 0.0, max: 1.0 },
    VisualParameterDescriptor { id: 5, label: "Grid X / polar blend", unit: "", min: 0.0, max: 1.0 },
    VisualParameterDescriptor { id: 6, label: "Grid Y", unit: "", min: 0.0, max: 1.0 },
    VisualParameterDescriptor { id: 7, label: "Blue accent", unit: "", min: 0.0, max: 1.0 },
    VisualParameterDescriptor { id: 8, label: "Field M / feedback twist", unit: "V", min: -5.0, max: 5.0 },
    VisualParameterDescriptor { id: 9, label: "Field N", unit: "V", min: -5.0, max: 5.0 },
    VisualParameterDescriptor { id: 10, label: "Byte pattern", unit: "", min: 0.0, max: 255.0 },
];

/// Current row/CV base, before score overlays. There is no separate saved knob.
pub fn base_value(id: u16, cv: &CvFrame) -> Option<f32> {
    match id {
        1 => Some((cv.z_v * 0.1).clamp(0.0, 1.0)),
        2 => Some(cv.roll_v / 5.0),
        3 => Some((cv.feedback_v * 0.1).clamp(0.0, 0.98)),
        4..=7 => Some((cv.gate_v[usize::from(id - 4)] * 0.1).clamp(0.0, 1.0)),
        8..=9 => Some(cv.pitch_v[usize::from(id - 8)]),
        10 => Some(cv.bytebus_v[..8].iter().enumerate().fold(0u8, |mask, (bit, &v)| {
            mask | (u8::from(v > 5.0) << bit)
        }) as f32),
        _ => None,
    }
}

fn effective(controls: &ControlFrame, id: u16, base: f32) -> Option<f32> {
    let value = controls.values.iter().find(|value| value.target == ControlTarget::Visual { parameter: id })?;
    // Identity must preserve legacy CV, including values outside the editor's
    // convenient range. A reset-only cell likewise retains its scalar base.
    if value.base_mix == 1.0 && value.offset == 0.0 { return None; }
    let descriptor = VISUAL_PARAMETERS.iter().find(|p| p.id == id)?;
    let result = value.apply(base);
    result.is_finite().then(|| result.clamp(descriptor.min, descriptor.max))
}

pub fn apply(uniforms: &mut VisualUniforms, controls: &ControlFrame) {
    if let Some(v) = effective(controls, 1, uniforms.z_norm) { uniforms.z_norm = v; }
    if let Some(v) = effective(controls, 2, uniforms.roll_rad / core::f32::consts::PI) {
        uniforms.roll_rad = v * core::f32::consts::PI;
    }
    if let Some(v) = effective(controls, 3, uniforms.feedback_norm) { uniforms.feedback_norm = v; }
    for i in 0..4 {
        if let Some(v) = effective(controls, 4 + i as u16, uniforms.gate_energy[i]) { uniforms.gate_energy[i] = v; }
    }
    for i in 0..2 {
        if let Some(v) = effective(controls, 8 + i as u16, uniforms.pitch_norm[i]) { uniforms.pitch_norm[i] = v; }
    }
    uniforms.byte_mask = byte_mask(controls, uniforms.byte_mask);
}

/// Apply Performance Morph A/B blend across all 10 visual parameters after score overlays.
pub fn apply_morph(uniforms: &mut VisualUniforms, bank: &MorphBank, m: f32) {
    if !bank.has_active_targets() {
        return;
    }
    let blend = |id: u16, base: f32| -> f32 {
        let target = ControlTarget::Visual { parameter: id };
        let (a, b) = bank.entries(target);
        if a.is_none() && b.is_none() {
            return base;
        }
        let resolved = leviathan_core::morph::resolve(base, a, b, m);
        match VISUAL_PARAMETERS.iter().find(|p| p.id == id) {
            Some(desc) if resolved.is_finite() => resolved.clamp(desc.min, desc.max),
            _ => base,
        }
    };
    uniforms.z_norm = blend(1, uniforms.z_norm);
    uniforms.roll_rad = blend(2, uniforms.roll_rad / core::f32::consts::PI) * core::f32::consts::PI;
    uniforms.feedback_norm = blend(3, uniforms.feedback_norm);
    for i in 0..4 {
        uniforms.gate_energy[i] = blend(4 + i as u16, uniforms.gate_energy[i]);
    }
    for i in 0..2 {
        uniforms.pitch_norm[i] = blend(8 + i as u16, uniforms.pitch_norm[i]);
    }
    let mask_f = blend(10, uniforms.byte_mask as f32);
    uniforms.byte_mask = mask_f.round().clamp(0.0, 255.0) as u32;
}

/// Re-evaluate against a shader-bus word when that is the actual visual base.
pub fn byte_mask(controls: &ControlFrame, base: u32) -> u32 {
    effective(controls, 10, base as f32).map_or(base, |v| v.round() as u32)
}

/// The software renderer historically uses no byte input without a shader-bus
/// probe. Keep that default while allowing an explicitly authored byte target.
pub fn has_byte_overlay(controls: &ControlFrame) -> bool {
    controls.values.iter().any(|value| value.target == ControlTarget::Visual { parameter: 10 }
        && (value.base_mix != 1.0 || value.offset != 0.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::control::ControlValue;

    #[test]
    fn visual_locks_keep_abi_and_unlocked_cv_sources() {
        let mut cv = CvFrame { z_v: 8.0, roll_v: -2.5, feedback_v: 7.0, ..CvFrame::default() };
        cv.gate_v[2] = 10.0;
        let original = VisualUniforms::from_cv(&cv, 19, 640, 360);
        assert_eq!(original.as_bytes().len(), 64);
        cv.controls.values[0] = ControlValue { target: ControlTarget::Visual { parameter: 1 }, base_mix: 0.5,
            offset: 0.1, ..ControlValue::default() };
        let changed = VisualUniforms::from_cv(&cv, 19, 640, 360);
        assert!((changed.z_norm - 0.5).abs() < 1e-6);
        assert_eq!(changed.roll_rad, original.roll_rad);
        assert_eq!(changed.gate_energy, original.gate_energy);
        cv.z_v = 4.0;
        assert!((VisualUniforms::from_cv(&cv, 19, 640, 360).z_norm - 0.3).abs() < 1e-6);
        cv.controls = ControlFrame::default();
        assert_eq!(VisualUniforms::from_cv(&cv, 19, 640, 360).z_norm, 0.4);
    }

    #[test]
    fn controls_clamp_and_ignore_unknown_or_nonfinite_values() {
        let mut cv = CvFrame::default();
        for (i, (id, value)) in [(3, 9.0), (2, -9.0), (10, 127.6), (1, f32::NAN), (255, 1.0)].into_iter().enumerate() {
            cv.controls.values[i] = ControlValue { target: ControlTarget::Visual { parameter: id }, base_mix: 0.0,
                offset: value, ..ControlValue::default() };
        }
        let u = VisualUniforms::from_cv(&cv, 0, 1, 1);
        assert_eq!(u.feedback_norm, 0.98);
        assert_eq!(u.roll_rad, -core::f32::consts::PI);
        assert_eq!(u.byte_mask, 128);
        assert_eq!(u.z_norm, 0.0);
        assert!(base_value(0, &cv).is_none());
        assert_eq!(byte_mask(&cv.controls, 255), 128);
    }

    #[test]
    fn visual_morph_blends_zoom_roll_and_feedback() {
        use leviathan_core::morph::MorphEntry;
        let cv = CvFrame { z_v: 2.0, roll_v: 0.0, feedback_v: 2.0, ..CvFrame::default() };
        let mut u = VisualUniforms::from_cv(&cv, 0, 640, 360);
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[0].entries[0] = MorphEntry { target: ControlTarget::Visual { parameter: 1 }, value: 0.1, depth: 1.0 };
        bank.snapshots[1].entries[0] = MorphEntry { target: ControlTarget::Visual { parameter: 1 }, value: 0.9, depth: 1.0 };
        bank.snapshots[1].entries[1] = MorphEntry { target: ControlTarget::Visual { parameter: 3 }, value: 0.8, depth: 1.0 };
        apply_morph(&mut u, &bank, 0.5);
        assert!((u.z_norm - 0.5).abs() < 1e-6);
        assert!((u.feedback_norm - 0.5).abs() < 1e-6);
    }
}
