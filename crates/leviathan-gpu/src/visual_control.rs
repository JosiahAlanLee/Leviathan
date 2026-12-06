//! Score overlays for the existing 64-byte visual uniform contract.
//!
//! A target changes the current CV-derived value; it never writes back into
//! the pattern or removes that source. Scene-dependent fields retain their
//! existing shader meanings. Reset is consumed by the visual timeline, not
//! by this scalar mapper. There is no generic visual Trigger operation.

use leviathan_core::control::{ControlFrame, ControlTarget};
use leviathan_core::morph::{MorphBank, MorphEntry};
use leviathan_core::morph_compiled::MorphLookup;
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

/// Fixed-size visual subset of one effective morph. Captured at an audio-owned
/// simulation tick, so stalled presentation never borrows a newer bank/fader.
/// Preserve the original resolver's float operation order rather than folding
/// its equations into approximate affine coefficients.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VisualMorphState {
    entries: [[Option<MorphEntry>; 2]; 10],
    amount: f32,
    active: u16,
}

impl VisualMorphState {
    pub fn capture(bank: &dyn MorphLookup, amount: f32) -> Self {
        let mut state = Self { amount, ..Self::default() };
        if !bank.affects(ControlTarget::Visual { parameter: 0 }) { return state; }
        for (index, entries) in state.entries.iter_mut().enumerate() {
            let (a, b) = bank.entries(ControlTarget::Visual { parameter: index as u16 + 1 });
            *entries = [a, b];
            if a.is_some() || b.is_some() { state.active |= 1 << index; }
        }
        state
    }

    pub fn affects(&self, parameter: u16) -> bool {
        (1..=10).contains(&parameter) && self.active & (1 << (parameter - 1)) != 0
    }

    /// Resolve a captured CV frame and optional live bus word together. Byte
    /// controls retain their fractional score value through morph and quantize
    /// only at the final integer uniform boundary.
    pub fn uniforms_from_cv(&self, cv: &CvFrame, frame: u32, width: u32, height: u32,
        word: Option<u8>) -> VisualUniforms {
        let mut uniforms = VisualUniforms::from_cv(cv, frame, width, height);
        if self.affects(10) {
            let base = word.map(f32::from).unwrap_or_else(|| base_value(10, cv).unwrap());
            let score = effective(&cv.controls, 10, base).unwrap_or(base);
            self.apply_with_byte_value(&mut uniforms, score);
        } else {
            if let Some(word) = word {
                uniforms.byte_mask = byte_mask(&cv.controls, u32::from(word));
            }
            self.apply(&mut uniforms);
        }
        uniforms
    }

    /// Blend already-resolved uniforms. When a score and morph can both target
    /// the integer byte field, use `uniforms_from_cv` to retain fractional input.
    pub fn apply(&self, uniforms: &mut VisualUniforms) {
        let byte_value = uniforms.byte_mask as f32;
        self.apply_with_byte_value(uniforms, byte_value);
    }

    fn apply_with_byte_value(&self, uniforms: &mut VisualUniforms, byte_value: f32) {
        if self.active == 0 { return; }
        let blend = |id: u16, base: f32| -> f32 {
            if !self.affects(id) { return base; }
            let [a, b] = self.entries[usize::from(id - 1)];
            let resolved = leviathan_core::morph::resolve(base, a, b, self.amount);
            match VISUAL_PARAMETERS.iter().find(|p| p.id == id) {
                Some(desc) if resolved.is_finite() => resolved.clamp(desc.min, desc.max),
                _ => base,
            }
        };
        uniforms.z_norm = blend(1, uniforms.z_norm);
        if self.affects(2) {
            uniforms.roll_rad = blend(2, uniforms.roll_rad / core::f32::consts::PI) * core::f32::consts::PI;
        }
        uniforms.feedback_norm = blend(3, uniforms.feedback_norm);
        for i in 0..4 {
            uniforms.gate_energy[i] = blend(4 + i as u16, uniforms.gate_energy[i]);
        }
        for i in 0..2 {
            uniforms.pitch_norm[i] = blend(8 + i as u16, uniforms.pitch_norm[i]);
        }
        if self.affects(10) {
            uniforms.byte_mask = blend(10, byte_value).round().clamp(0.0, 255.0) as u32;
        }
    }
}

/// Apply Performance Morph A/B blend across all 10 visual parameters after score overlays.
pub fn apply_morph(uniforms: &mut VisualUniforms, bank: &MorphBank, m: f32) {
    VisualMorphState::capture(bank, m).apply(uniforms);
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
    fn byte_pattern_quantizes_once_after_fractional_score_and_morph() {
        use leviathan_core::morph_compiled::CompiledMorph;
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Visual { parameter: 10 }, value: 0.0, depth: 1.0,
        };
        let mut cv = CvFrame { roll_v: 1.375, ..Default::default() };
        cv.bytebus_v[0] = 10.0;
        cv.controls.values[0] = control_value(10, 0.0, 0.6);
        for (amount, byte) in [(0.0, 1), (0.25, 0), (0.5, 0), (0.75, 0), (1.0, 0)] {
            let state = VisualMorphState::capture(&CompiledMorph::new(&bank), amount);
            for word in [None, Some(0), Some(1), Some(255)] {
                let actual = state.uniforms_from_cv(&cv, 19, 32, 18, word);
                let mut expected = VisualUniforms::from_cv(&cv, 19, 32, 18);
                expected.byte_mask = byte;
                assert_eq!(actual.as_bytes(), expected.as_bytes(), "amount={amount}, word={word:?}");
            }
        }
        // A fractional Return/ramp uses the original CV or live probe word as
        // its base, never the score's already-rounded uniform.
        cv.controls.values[0] = control_value(10, 0.5, 0.1);
        let state = VisualMorphState::capture(&bank, 0.5);
        for (word, expected) in [(None, 0), (Some(0), 0), (Some(1), 0), (Some(255), 64)] {
            assert_eq!(state.uniforms_from_cv(&cv, 0, 1, 1, word).byte_mask, expected);
        }
    }

    #[test]
    fn unassigned_byte_morph_keeps_existing_score_quantization_exact() {
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Visual { parameter: 1 }, value: 0.7, depth: 1.0,
        };
        for assigned_zoom in [false, true] {
            let state = if assigned_zoom { VisualMorphState::capture(&bank, 1.0) }
                else { VisualMorphState::default() };
            for offset in [0.49, 0.6, 127.6, 254.9] {
                let mut cv = CvFrame { roll_v: 1.375, ..Default::default() };
                cv.controls.values[0] = control_value(10, 0.0, offset);
                for word in [None, Some(0), Some(31), Some(255)] {
                    let mut expected = VisualUniforms::from_cv(&cv, 19, 32, 18);
                    if let Some(word) = word { expected.byte_mask = byte_mask(&cv.controls, u32::from(word)); }
                    if assigned_zoom { expected.z_norm = 0.7; }
                    let actual = state.uniforms_from_cv(&cv, 19, 32, 18, word);
                    assert_eq!(actual.as_bytes(), expected.as_bytes());
                }
            }
        }
    }

    #[test]
    fn assigning_one_visual_target_does_not_round_unassigned_rotation() {
        use leviathan_core::morph_compiled::CompiledMorph;
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        bank.snapshots[1].entries[0] = MorphEntry {
            target: ControlTarget::Visual { parameter: 1 }, value: 0.7, depth: 1.0,
        };
        let state = VisualMorphState::capture(&CompiledMorph::new(&bank), 1.0);
        for bits in (0x3c00_0000..0x4040_0000).step_by(127_001) {
            let mut uniforms = VisualUniforms::from_cv(&CvFrame::default(), 0, 640, 360);
            uniforms.roll_rad = f32::from_bits(bits);
            let mut expected = uniforms;
            expected.z_norm = 0.7;
            state.apply(&mut uniforms);
            assert_eq!(uniforms.as_bytes(), expected.as_bytes());
        }
    }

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

    #[test]
    fn visual_tick_capture_matches_compiled_lookup_and_survives_bank_replacement() {
        use leviathan_core::morph_compiled::CompiledMorph;
        let mut bank = MorphBank { active_a: 0, active_b: 1, ..Default::default() };
        for (index, descriptor) in VISUAL_PARAMETERS.iter().enumerate() {
            for side in 0..2 {
                bank.snapshots[side].entries[index] = MorphEntry {
                    target: ControlTarget::Visual { parameter: descriptor.id },
                    value: descriptor.min + (descriptor.max - descriptor.min) * if side == 0 { 0.2 } else { 0.8 },
                    depth: if side == 0 { 0.3 } else { 0.7 },
                };
            }
        }
        let mut compiled = CompiledMorph::new(&bank);
        for amount in [0.0, 0.2, 0.5, 1.0] {
            let direct = VisualMorphState::capture(&bank, amount);
            let retained = VisualMorphState::capture(&compiled, amount);
            assert_eq!(retained, direct);
            let mut original = VisualUniforms::from_cv(&CvFrame::default(), 19, 32, 18);
            let mut replayed = original;
            direct.apply(&mut original);
            compiled.rebuild(&MorphBank::default());
            retained.apply(&mut replayed);
            assert_eq!(original.as_bytes(), replayed.as_bytes());
            compiled.rebuild(&bank);
        }
    }

    fn control_value(id: u16, base_mix: f32, offset: f32) -> ControlValue {
        ControlValue { target: ControlTarget::Visual { parameter: id }, base_mix, offset, ..ControlValue::default() }
    }

    #[test]
    fn base_value_covers_every_documented_id() {
        let cv = CvFrame { z_v: 5.0, roll_v: 2.5, feedback_v: 4.0, gate_v: [10.0, 5.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0],
            pitch_v: [1.5, -2.5, 0.0, 3.0, 0.0, 0.0, 0.0, 0.0], bytebus_v: [5.1, 5.0, 10.0, 0.0, 7.5, 0.0, 0.0, 0.0, 0.0], ..CvFrame::default() };
        assert!((base_value(1, &cv).unwrap() - 0.5).abs() < 1e-6);
        assert!((base_value(2, &cv).unwrap() - 0.5).abs() < 1e-6);
        assert!((base_value(3, &cv).unwrap() - 0.4).abs() < 1e-6);
        assert!((base_value(4, &cv).unwrap() - 1.0).abs() < 1e-6);
        assert!((base_value(5, &cv).unwrap() - 0.5).abs() < 1e-6);
        assert!((base_value(6, &cv).unwrap() - 0.0).abs() < 1e-6);
        assert!((base_value(7, &cv).unwrap() - 0.1).abs() < 1e-6);
        assert!((base_value(8, &cv).unwrap() - 1.5).abs() < 1e-6);
        assert!((base_value(9, &cv).unwrap() - (-2.5)).abs() < 1e-6);
        // bits 0, 2, 4 set (5.1, 10.0, 7.5); bit 1 (5.0) not.
        assert_eq!(base_value(10, &cv), Some(0b0001_0101_u8 as f32));
    }

    #[test]
    fn base_value_unknown_id_returns_none() {
        let cv = CvFrame::default();
        for id in [0u16, 11, 12, 100, 255] {
            assert!(base_value(id, &cv).is_none(), "id {id} should be unknown");
        }
    }

    #[test]
    fn base_value_clamps_bounded_fields_but_not_roll_pitch() {
        let cv = CvFrame { z_v: 20.0, roll_v: 20.0, feedback_v: 20.0, gate_v: [20.0, -20.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
            pitch_v: [99.0, -99.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0], ..CvFrame::default() };
        assert!((base_value(1, &cv).unwrap() - 1.0).abs() < 1e-6);
        assert!((base_value(3, &cv).unwrap() - 0.98).abs() < 1e-6);
        assert!((base_value(4, &cv).unwrap() - 1.0).abs() < 1e-6);
        assert!((base_value(5, &cv).unwrap() - 0.0).abs() < 1e-6);
        assert!((base_value(2, &cv).unwrap() - 4.0).abs() < 1e-6);
        assert!((base_value(8, &cv).unwrap() - 99.0).abs() < 1e-6);
        assert!((base_value(9, &cv).unwrap() - (-99.0)).abs() < 1e-6);
    }

    #[test]
    fn base_value_byte_threshold_is_strictly_greater_than_five() {
        let cv = CvFrame { bytebus_v: [5.0; 9], ..CvFrame::default() };
        assert_eq!(base_value(10, &cv), Some(0.0));
        let cv = CvFrame { bytebus_v: [5.000_001; 9], ..CvFrame::default() };
        assert_eq!(base_value(10, &cv), Some(0xFF as f32));
    }

    #[test]
    fn apply_with_identity_control_leaves_uniforms_unchanged() {
        let mut u = VisualUniforms::from_cv(&CvFrame { z_v: 4.0, roll_v: 1.0, feedback_v: 2.0, ..CvFrame::default() }, 7, 1, 1);
        let snapshot = u;
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(1, 1.0, 0.0);
        apply(&mut u, &controls);
        assert_eq!(u.z_norm, snapshot.z_norm);
        assert_eq!(u.roll_rad, snapshot.roll_rad);
        assert_eq!(u.feedback_norm, snapshot.feedback_norm);
        assert_eq!(u.byte_mask, snapshot.byte_mask);
    }

    #[test]
    fn apply_with_unknown_id_leaves_uniforms_unchanged() {
        let mut u = VisualUniforms::from_cv(&CvFrame { z_v: 4.0, ..CvFrame::default() }, 0, 1, 1);
        let snapshot = u;
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(99, 0.0, 1.0);
        apply(&mut u, &controls);
        assert_eq!(u.z_norm, snapshot.z_norm);
        assert_eq!(u.roll_rad, snapshot.roll_rad);
    }

    #[test]
    fn apply_clamps_result_to_descriptor_range() {
        let mut u = VisualUniforms::from_cv(&CvFrame::default(), 0, 1, 1);
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(1, 0.0, 50.0);
        controls.values[1] = control_value(3, 0.0, -50.0);
        controls.values[2] = control_value(2, 0.0, 99.0);
        apply(&mut u, &controls);
        assert!((u.z_norm - 1.0).abs() < 1e-6);
        assert!((u.feedback_norm - 0.0).abs() < 1e-6);
        assert!((u.roll_rad - core::f32::consts::PI).abs() < 1e-6);
    }

    #[test]
    fn apply_nonfinite_result_leaves_field_unchanged() {
        let mut u = VisualUniforms::from_cv(&CvFrame { z_v: 4.0, ..CvFrame::default() }, 0, 1, 1);
        let z_before = u.z_norm;
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(1, 0.0, f32::NAN);
        controls.values[1] = control_value(2, 0.0, f32::INFINITY);
        apply(&mut u, &controls);
        assert_eq!(u.z_norm, z_before);
        assert_eq!(u.roll_rad, 0.0);
    }

    #[test]
    fn apply_roll_scales_by_pi_and_clamps() {
        let mut u = VisualUniforms::from_cv(&CvFrame { roll_v: 0.0, ..CvFrame::default() }, 0, 1, 1);
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(2, 0.5, 0.25);
        apply(&mut u, &controls);
        // base 0.0 * 0.5 + 0.25 = 0.25 -> * PI
        assert!((u.roll_rad - 0.25 * core::f32::consts::PI).abs() < 1e-6);
    }

    #[test]
    fn apply_gate_and_pitch_indices_cover_four_gates_two_pitches() {
        let mut u = VisualUniforms::from_cv(&CvFrame { gate_v: [1.0, 2.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0], pitch_v: [1.0, 2.0, 3.0, 4.0, 0.0, 0.0, 0.0, 0.0], ..CvFrame::default() }, 0, 1, 1);
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(4, 0.0, 1.0);
        controls.values[1] = control_value(7, 0.0, 0.5);
        controls.values[2] = control_value(8, 0.0, 1.0);
        controls.values[3] = control_value(9, 0.0, -1.5);
        apply(&mut u, &controls);
        assert!((u.gate_energy[0] - 1.0).abs() < 1e-6);
        assert!((u.gate_energy[3] - 0.5).abs() < 1e-6);
        assert!((u.pitch_norm[0] - 1.0).abs() < 1e-6);
        assert!((u.pitch_norm[1] - (-1.5)).abs() < 1e-6);
        assert_eq!(u.gate_energy[1], 0.2);
        assert_eq!(u.pitch_norm[2], 3.0);
    }

    #[test]
    fn byte_mask_returns_base_without_overlay() {
        let controls = ControlFrame::default();
        assert_eq!(byte_mask(&controls, 0xAB), 0xAB);
    }

    #[test]
    fn byte_mask_applies_overlay_and_rounds() {
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(10, 0.0, 127.6);
        assert_eq!(byte_mask(&controls, 0), 128);
        controls.values[0] = control_value(10, 0.0, 300.0);
        assert_eq!(byte_mask(&controls, 0), 255);
    }

    #[test]
    fn has_byte_overlay_detects_non_identity_overlay() {
        let mut controls = ControlFrame::default();
        assert!(!has_byte_overlay(&controls));
        controls.values[0] = control_value(10, 1.0, 0.0);
        assert!(!has_byte_overlay(&controls));
        controls.values[0] = control_value(10, 0.5, 1.0);
        assert!(has_byte_overlay(&controls));
        let mut controls = ControlFrame::default();
        controls.values[0] = control_value(1, 0.0, 1.0);
        assert!(!has_byte_overlay(&controls));
    }

    #[test]
    fn apply_is_deterministic_for_same_inputs() {
        let mut cv = CvFrame { z_v: 4.0, roll_v: 2.0, feedback_v: 3.0, ..CvFrame::default() };
        cv.controls.values[0] = control_value(1, 0.5, 0.25);
        cv.controls.values[1] = control_value(3, 0.25, 0.1);
        let a = VisualUniforms::from_cv(&cv, 3, 1, 1);
        let b = VisualUniforms::from_cv(&cv, 3, 1, 1);
        assert_eq!(a.z_norm, b.z_norm);
        assert_eq!(a.roll_rad, b.roll_rad);
        assert_eq!(a.feedback_norm, b.feedback_norm);
        assert_eq!(a.byte_mask, b.byte_mask);
        assert_eq!(a.beat, b.beat);
    }
}
