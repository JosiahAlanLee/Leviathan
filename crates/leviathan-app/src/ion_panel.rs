// SPDX-License-Identifier: BSD-3-Clause
// Pure-Rust egui right-pane Alesis Ion 30-knob control surface & 160x160 Graphic LCD widget
// for `leviathan-app`, shown in the Ion window (`ion_ui.rs`) from an Ion lane's inspector.
// Clean-room UI specification; zero proprietary bitmaps/ROMs; version-resilient egui Painter API.

use eframe::egui::{Align2, Color32, FontFamily, FontId, Painter, Pos2, Rect, Response, Sense, Shape, Stroke, Ui, Vec2};
use leviathan_dsp::ion::{
    eval_tracking_gen, fast_exp2, render_ion_wave, resolve_dual_filter_cutoffs, IonDriveType,
    IonEnvLoop, IonEnvSlope, IonFilterType, IonFmAlg, IonFx1Type, IonFx2Type, IonOscWave,
    IonPartState, IonProgram, IonSyncMode, IonTrackingGrid, IonUnfilteredSrc, ION_PARITY_NOTICE,
};

// ============================================================================
// 1. Self-Contained UI Math Helpers (Zero libm / Cross-Crate Safe)
// ============================================================================

#[inline]
fn clamp_ui(x: f32, lo: f32, hi: f32) -> f32 {
    if x < lo { lo } else if x > hi { hi } else { x }
}

#[inline]
fn log2_ui(x: f32) -> f32 {
    let xc = if x < 1.0e-12_f32 { 1.0e-12_f32 } else { x };
    let bits = xc.to_bits();
    let mut exp = ((bits >> 23) & 0xFF_u32) as i32 - 127;
    let mut m = f32::from_bits((bits & 0x007F_FFFF_u32) | 0x3F80_0000_u32);
    if m > 1.414_213_5_f32 {
        m *= 0.5_f32;
        exp += 1;
    }
    let u = (m - 1.0_f32) / (m + 1.0_f32);
    let u2 = u * u;
    (exp as f32) + u * (2.885_390_1_f32 + u2 * (0.961_796_7_f32 + u2 * 0.577_078_0_f32))
}

#[inline]
fn sin_turns_ui(turns: f32) -> f32 {
    let xi = (turns + 0.5_f32) as i32;
    let xf = xi as f32;
    let fl = if (turns + 0.5_f32) < xf { xf - 1.0_f32 } else { xf };
    let mut u = turns - fl;
    if u > 0.25_f32 {
        u = 0.5_f32 - u;
    } else if u < -0.25_f32 {
        u = -0.5_f32 - u;
    }
    let u2 = u * u;
    u * (6.283_185_3_f32
        + u2 * (-41.341_702_f32
            + u2 * (81.605_25_f32 + u2 * (-76.705_86_f32 + u2 * 42.058_693_f32))))
}

#[inline]
fn cos_turns_ui(turns: f32) -> f32 {
    sin_turns_ui(turns + 0.25_f32)
}

// ============================================================================
// 2. Panel State, 30 Hardware Knobs & 160x160 Graphic LCD Screen Modes
// ============================================================================

/// The 6 graphical telemetry pages of the Ion's `160x160` central LCD.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonLcdScreen {
    /// Live 3-oscillator continuous wave-morphing + Sync/FM carrier scope
    OscWaveforms = 0,
    /// Dual 20-mode VCF log-frequency response + Pre/Post F1-F2 routing bars
    FilterResponse = 1,
    /// 5-stage curved ADSSR plot (shows +Exp/-Exp/Lin geometry & bipolar negative sustain)
    EnvelopeAdssr = 2,
    /// 12-Slot Modulation Matrix editor (`Src -> Dst`, bipolar Level & Offset)
    ModMatrix12 = 3,
    /// Interactive mouse-drawable 33-vertex (`-16..0..+16`) Tracking Generator transfer curve
    TrackingGen33 = 4,
    /// Master Drive + FX1/FX2 + live 40-band Vocoder spectrum analyzer bars
    MasterFxVocoder = 5,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonActiveLfoTab {
    Lfo1 = 0,
    Lfo2 = 1,
    SampleHold = 2,
}

#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonPreAuxTab {
    RingMod = 0,
    Noise = 1,
    ExtIn = 2,
}

/// Exact roster of all 30 physical rotary potentiometers on the Alesis Ion front panel.
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IonKnobId {
    // Performance & Voice Strip (4 knobs; #0 is the red Master/Part Volume cap)
    ProgramLevel = 0,
    AnalogDrift = 1,
    PortaTime = 2,
    LfoOrShRate = 3,
    // Oscillators Section (7 knobs)
    Osc1Tune = 4,
    Osc1Shape = 5,
    Osc2Tune = 6,
    Osc2Shape = 7,
    Osc3Tune = 8,
    Osc3Shape = 9,
    FmAmount = 10,
    // Pre-Filter Mix Section (5 knobs)
    PreOsc1Level = 11,
    PreOsc2Level = 12,
    PreOsc3Level = 13,
    PreAuxLevel = 14,
    SeriesF1ToF2 = 15,
    // Dual 20-Mode Filters Section (6 knobs)
    Filter1Cutoff = 16,
    Filter1Res = 17,
    Filter1EnvAmt = 18,
    Filter2CutoffOrOffset = 19,
    Filter2Res = 20,
    Filter2EnvAmt = 21,
    // Post-Filter Mix Section (3 knobs)
    PostF1Level = 22,
    PostF2Level = 23,
    PostUnfilteredLevel = 24,
    // 5-Stage Curved ADSSR Envelopes Section (5 knobs)
    EnvAttack = 25,
    EnvDecay = 26,
    EnvSustainTime = 27,
    EnvSustainLevel = 28,
    EnvRelease = 29,
}

/// Outbound host actions returned to `leviathan-app` after rendering one UI frame.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IonPanelActions {
    /// True if any synthesis parameter on the active `IonPartState` was edited this frame.
    pub program_changed: bool,
    /// User clicked `[Import .syx]` to open a 434-byte Micron/Ion single-Program file dialog.
    pub request_import_syx: bool,
    /// User clicked `[Pull Micron Edit]` to send the 10-byte `F0 00 00 0E 22 41 04 00 00 F7` request.
    pub request_midi_pull_edit: bool,
    /// User clicked `[Init Patch]` to reset the active part to a clean default program.
    pub reset_init_patch: bool,
}

/// Persistent UI state for the right-pane Alesis Ion panel (`RightSplit` / `RightWindow`).
#[derive(Clone, Debug)]
pub struct IonPanelState {
    /// Active multitimbral part selected for panel editing (`0..8` = Parts `A..H`).
    pub active_part: usize,
    /// Current `160x160` Graphic LCD page.
    pub lcd_screen: IonLcdScreen,
    /// When true, touching any knob will NOT hijack the current `lcd_screen` (solves SOS review gripe!).
    pub pin_lcd_screen: bool,
    /// Selected envelope for the 5 shared ADSSR hardware knobs (`0=Amp, 1=Filter, 2=Pitch/Mod`).
    pub active_env: usize,
    /// Selected rate target for Knob #4 (`LFO 1`, `LFO 2`, or `S&H`).
    pub active_lfo_tab: IonActiveLfoTab,
    /// Selected auxiliary Pre-Filter Mix channel for Knob #15 (`Ring`, `Noise`, `Ext In`).
    pub pre_aux_tab: IonPreAuxTab,
    /// When true, Pre-Filter Mix knobs edit `F1..F2 Balance` instead of `Level`.
    pub pre_edit_balance: bool,
    /// When true, Post-Filter Mix knobs edit `Stereo Pan` instead of `Level`.
    pub post_edit_pan: bool,
    /// Selected Modulation Matrix slot (`0..12`) in `IonLcdScreen::ModMatrix12`.
    pub selected_mod_slot: usize,
    /// Selected sub-field inside `ModMatrix12` (`0=Src, 1=Dst, 2=Level, 3=Offset`) for the Data Dial.
    #[allow(dead_code)] // kept for the mod-matrix field the panel will select
    pub selected_mod_field: usize,
    /// Most recently touched knob (for instant numerical readout banner on the 160x160 LCD).
    pub last_touched_knob: IonKnobId,
    /// Latch toggle preventing the Pitch Wheel from springing back to center when bench-testing.
    pub latch_pitch_wheel: bool,
}

impl Default for IonPanelState {
    fn default() -> Self {
        Self {
            active_part: 0,
            lcd_screen: IonLcdScreen::OscWaveforms,
            pin_lcd_screen: false,
            active_env: 1, // Default to Filter Envelope on boot
            active_lfo_tab: IonActiveLfoTab::Lfo1,
            pre_aux_tab: IonPreAuxTab::Noise,
            pre_edit_balance: false,
            post_edit_pan: false,
            selected_mod_slot: 0,
            selected_mod_field: 2,
            last_touched_knob: IonKnobId::Filter1Cutoff,
            latch_pitch_wheel: false,
        }
    }
}

// ============================================================================
// 3. Hardware Palette & Label Formatters
// ============================================================================

struct IonTheme;
impl IonTheme {
    const PANEL_BORDER: Color32 = Color32::from_rgb(82, 88, 98);
    const ALESIS_CRIMSON: Color32 = Color32::from_rgb(198, 36, 46);
    const KNOB_BODY: Color32 = Color32::from_rgb(24, 26, 30);
    const KNOB_RING_BG: Color32 = Color32::from_rgb(66, 71, 80);
    const KNOB_POINTER: Color32 = Color32::from_rgb(238, 242, 246);
    const TEXT_MAIN: Color32 = Color32::from_rgb(228, 232, 238);
    // Monochrome backlit 160x160 Graphic LCD palette (cool electroluminescent cyan-green)
    const LCD_BG: Color32 = Color32::from_rgb(14, 30, 28);
    const LCD_GRID: Color32 = Color32::from_rgb(28, 62, 56);
    const LCD_INK_DIM: Color32 = Color32::from_rgb(76, 158, 140);
    const LCD_INK_BRIGHT: Color32 = Color32::from_rgb(152, 248, 220);
    const LCD_ACCENT: Color32 = Color32::from_rgb(255, 198, 92);
}

pub fn filter_short_name(kind: IonFilterType) -> &'static str {
    match kind {
        IonFilterType::Bypass => "byp  Bypass",
        IonFilterType::Mg4PoleLp => "mg   4-Pole LP",
        IonFilterType::Ob2PoleLp => "ob   2-Pole LP",
        IonFilterType::Ob2PoleBp => "ob   2-Pole BP",
        IonFilterType::Ob2PoleHp => "ob   2-Pole HP",
        IonFilterType::Rp4PoleLp => "rp   4-Pole LP",
        IonFilterType::Tb3PoleLp => "tb   3-Pole LP",
        IonFilterType::Jp4PoleLp => "jp   4-Pole LP",
        IonFilterType::EightPoleLp => "al   8-Pole LP",
        IonFilterType::Op4PoleHp => "op   4-Pole HP",
        IonFilterType::OctaveDualBp => "8ve  Dual BP",
        IonFilterType::SixPoleBp => "al   6-Pole BP",
        IonFilterType::PhaseWarp => "phz  Phase Warp",
        IonFilterType::Comb1 => "cmb1 Comb 1 +",
        IonFilterType::Comb2 => "cmb2 Comb 2 LP+",
        IonFilterType::Comb3 => "cmb3 Comb 3 -",
        IonFilterType::Comb4 => "cmb4 Comb 4 LP-",
        IonFilterType::VocalFormant1 => "fmt1 Ah <-> Oo",
        IonFilterType::VocalFormant2 => "fmt2 Oh <-> Ee",
        IonFilterType::VocalFormant3 => "fmt3 5-Band Vox",
        IonFilterType::BandLimit => "lim  Band Limit",
    }
}

pub(crate) fn drive_short_name(d: IonDriveType) -> &'static str {
    match d {
        IonDriveType::Bypass => "Bypass",
        IonDriveType::Compressor => "Compressor",
        IonDriveType::RmsLimiter => "RMS Limiter",
        IonDriveType::TubeOverdrive => "Tube Overdrive",
        IonDriveType::Distortion => "Distortion",
        IonDriveType::TubeAmp => "Tube Amp",
        IonDriveType::FuzzPedal => "Fuzz Pedal",
    }
}

fn fx1_short_name(f: IonFx1Type) -> &'static str {
    match f {
        IonFx1Type::Bypass => "Bypass",
        IonFx1Type::Chorus => "Chorus",
        IonFx1Type::ThetaFlanger => "Theta Flanger",
        IonFx1Type::ThruZeroFlanger => "Thru-0 Flanger",
        IonFx1Type::SuperPhaser => "Super Phaser",
        IonFx1Type::StringPhaser => "String Phaser",
        IonFx1Type::Slapback => "Slapback 80ms",
        IonFx1Type::Vocoder40 => "40-Band Vocoder",
    }
}

fn fx2_short_name(f: IonFx2Type) -> &'static str {
    match f {
        IonFx2Type::Bypass => "Bypass",
        IonFx2Type::MonoDelay => "Mono Delay",
        IonFx2Type::StereoDelay => "Stereo Delay",
        IonFx2Type::SplitLrDelay => "Split L/R Dly",
        IonFx2Type::HallReverb => "Hall Reverb",
        IonFx2Type::PlateReverb => "Plate Reverb",
        IonFx2Type::RoomReverb => "Room Reverb",
    }
}

pub(crate) fn slope_short(s: IonEnvSlope) -> &'static str {
    match s {
        IonEnvSlope::Linear => "Lin",
        IonEnvSlope::ExpPositive => "+Exp",
        IonEnvSlope::ExpNegative => "-Exp",
    }
}

// ============================================================================
// 4. Version-Resilient Low-Level egui Hardware Primitives
// ============================================================================

/// Draw a 1px crisp rectangular outline using 4 line segments (avoids `rect_stroke` `StrokeKind`
/// signature break introduced in `egui 0.31` so this compiles across `egui 0.22..0.31+`).
fn draw_box_outline(painter: &Painter, rect: Rect, stroke: Stroke) {
    let tl = rect.left_top();
    let tr = Pos2::new(rect.right(), rect.top());
    let br = rect.right_bottom();
    let bl = Pos2::new(rect.left(), rect.bottom());
    painter.line_segment([tl, tr], stroke);
    painter.line_segment([tr, br], stroke);
    painter.line_segment([br, bl], stroke);
    painter.line_segment([bl, tl], stroke);
}

/// Hardware LED button with variable-intensity crimson/amber illumination (`intensity in 0.0..=1.0`).
fn led_button(ui: &mut Ui, label: &str, active: bool, intensity: f32, width: f32) -> Response {
    let desired = Vec2::new(width, 20.0_f32);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click());
    let painter = ui.painter();

    let glow = if active { clamp_ui(intensity, 0.35_f32, 1.0_f32) } else { 0.0_f32 };
    let bg = if active {
        Color32::from_rgb(
            (46.0_f32 + 135.0_f32 * glow) as u8,
            (26.0_f32 + 18.0_f32 * glow) as u8,
            (32.0_f32 + 20.0_f32 * glow) as u8,
        )
    } else if resp.hovered() {
        Color32::from_rgb(64, 69, 78)
    } else {
        Color32::from_rgb(43, 47, 54)
    };

    painter.rect_filled(rect, 3.0_f32, bg);
    let border_c = if active { IonTheme::ALESIS_CRIMSON } else { IonTheme::PANEL_BORDER };
    draw_box_outline(painter, rect, Stroke::new(1.0_f32, border_c));

    // Tiny variable-brightness LED pip on left edge
    let led_center = Pos2::new(rect.left() + 6.5_f32, rect.center().y);
    let led_c = if active {
        Color32::from_rgb((115.0_f32 + 140.0_f32 * glow) as u8, (20.0_f32 + 45.0_f32 * glow) as u8, 32)
    } else {
        Color32::from_rgb(70, 32, 36)
    };
    painter.circle_filled(led_center, 2.5_f32, led_c);

    painter.text(
        Pos2::new(rect.left() + 13.0_f32, rect.center().y),
        Align2::LEFT_CENTER,
        label,
        FontId::new(10.5_f32, FontFamily::Monospace),
        if active { Color32::WHITE } else { IonTheme::TEXT_MAIN },
    );
    resp
}

/// Chunky 360-degree high-resolution Alesis Ion rotary potentiometer (`Shift` = 12-bit fine drag,
/// double-click = reset to default, touch = auto-focus `160x160` Graphic LCD unless pinned).
#[allow(clippy::too_many_arguments)]
fn ion_rotary_knob(
    ui: &mut Ui,
    label: &str,
    norm_val: &mut f32, // Normalized [0.0, 1.0]
    default_norm: f32,
    bipolar: bool,
    red_cap: bool,
    knob_id: IonKnobId,
    target_screen: IonLcdScreen,
    state: &mut IonPanelState,
) -> bool {
    let desired = Vec2::new(54.0_f32, 60.0_f32);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let mut changed = false;

    if resp.double_clicked() {
        *norm_val = default_norm;
        changed = true;
    } else if resp.dragged() {
        let fine = ui.input(|i| i.modifiers.shift);
        let speed = if fine { 0.000_8_f32 } else { 0.006_5_f32 };
        let delta = (-resp.drag_delta().y + resp.drag_delta().x * 0.35_f32) * speed;
        if delta.abs() > 1.0e-7_f32 {
            *norm_val = clamp_ui(*norm_val + delta, 0.0_f32, 1.0_f32);
            changed = true;
        }
    }

    if changed || resp.clicked() || resp.dragged() {
        state.last_touched_knob = knob_id;
        if !state.pin_lcd_screen {
            state.lcd_screen = target_screen;
        }
    }

    let painter = ui.painter();
    let center = Pos2::new(rect.center().x, rect.top() + 23.0_f32);
    let radius = 17.5_f32;

    // 270-degree sweep arc (-0.375 turns .. +0.375 turns from 12 o'clock)
    const SEGMENTS: usize = 20;
    let start_turn = -0.375_f32;
    let sweep_turns = 0.75_f32;

    let mut bg_pts = Vec::with_capacity(SEGMENTS + 1);
    for s in 0..=SEGMENTS {
        let t = start_turn + sweep_turns * (s as f32 / SEGMENTS as f32);
        bg_pts.push(Pos2::new(
            center.x + (radius + 3.0_f32) * sin_turns_ui(t),
            center.y - (radius + 3.0_f32) * cos_turns_ui(t),
        ));
    }
    painter.add(Shape::line(bg_pts, Stroke::new(2.2_f32, IonTheme::KNOB_RING_BG)));

    // Active illuminated value arc
    let anchor_norm = if bipolar { 0.5_f32 } else { 0.0_f32 };
    let a0 = if *norm_val >= anchor_norm { anchor_norm } else { *norm_val };
    let a1 = if *norm_val >= anchor_norm { *norm_val } else { anchor_norm };
    if (a1 - a0) > 0.005_f32 {
        let arc_steps = (((a1 - a0) * SEGMENTS as f32) as usize).max(2);
        let mut val_pts = Vec::with_capacity(arc_steps + 1);
        for s in 0..=arc_steps {
            let n = a0 + (a1 - a0) * (s as f32 / arc_steps as f32);
            let t = start_turn + sweep_turns * n;
            val_pts.push(Pos2::new(
                center.x + (radius + 3.0_f32) * sin_turns_ui(t),
                center.y - (radius + 3.0_f32) * cos_turns_ui(t),
            ));
        }
        let arc_c = if state.last_touched_knob == knob_id {
            IonTheme::LCD_INK_BRIGHT
        } else {
            IonTheme::ALESIS_CRIMSON
        };
        painter.add(Shape::line(val_pts, Stroke::new(2.6_f32, arc_c)));
    }

    // Rubberized dark cap (or crimson cap for Master/Program Volume knob #1)
    let cap_color = if red_cap { IonTheme::ALESIS_CRIMSON } else { IonTheme::KNOB_BODY };
    painter.circle_filled(center, radius, cap_color);
    painter.circle_stroke(
        center,
        radius,
        Stroke::new(
            1.2_f32,
            if resp.hovered() || state.last_touched_knob == knob_id {
                IonTheme::TEXT_MAIN
            } else {
                IonTheme::PANEL_BORDER
            },
        ),
    );

    // Indicator pointer tick
    let val_turn = start_turn + sweep_turns * clamp_ui(*norm_val, 0.0_f32, 1.0_f32);
    let p_in = Pos2::new(
        center.x + (radius * 0.32_f32) * sin_turns_ui(val_turn),
        center.y - (radius * 0.32_f32) * cos_turns_ui(val_turn),
    );
    let p_out = Pos2::new(
        center.x + (radius * 0.88_f32) * sin_turns_ui(val_turn),
        center.y - (radius * 0.88_f32) * cos_turns_ui(val_turn),
    );
    painter.line_segment([p_in, p_out], Stroke::new(2.0_f32, IonTheme::KNOB_POINTER));

    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 7.0_f32),
        Align2::CENTER_CENTER,
        label,
        FontId::new(9.5_f32, FontFamily::Proportional),
        IonTheme::TEXT_MAIN,
    );
    changed
}

/// Backlit performance wheel (`Pitch`, `M1`, `M2`) whose crimson backlight glows brighter with throw!
fn ion_backlit_wheel(
    ui: &mut Ui,
    label: &str,
    val: &mut f32,
    bipolar_spring: bool,
    latched: bool,
) -> bool {
    let desired = Vec2::new(34.0_f32, 108.0_f32);
    let (rect, resp) = ui.allocate_exact_size(desired, Sense::click_and_drag());
    let mut changed = false;

    let track = Rect::from_min_max(
        Pos2::new(rect.left() + 6.0_f32, rect.top() + 4.0_f32),
        Pos2::new(rect.right() - 6.0_f32, rect.bottom() - 18.0_f32),
    );

    if resp.dragged() {
        let dy = -resp.drag_delta().y / track.height().max(1.0_f32);
        let span = if bipolar_spring { 2.0_f32 } else { 1.0_f32 };
        let lo = if bipolar_spring { -1.0_f32 } else { 0.0_f32 };
        *val = clamp_ui(*val + dy * span, lo, 1.0_f32);
        changed = true;
    } else if bipolar_spring && !latched && *val != 0.0_f32 {
        *val = 0.0_f32;
        changed = true;
    }

    let glow = if bipolar_spring { val.abs() } else { clamp_ui(*val, 0.0_f32, 1.0_f32) };
    let wheel_bg = Color32::from_rgb(
        (38.0_f32 + 175.0_f32 * glow) as u8,
        (22.0_f32 + 26.0_f32 * glow) as u8,
        (28.0_f32 + 22.0_f32 * glow) as u8,
    );
    let painter = ui.painter();
    painter.rect_filled(track, 5.0_f32, wheel_bg);
    draw_box_outline(painter, track, Stroke::new(1.2_f32, IonTheme::ALESIS_CRIMSON));

    let norm = if bipolar_spring { (*val + 1.0_f32) * 0.5_f32 } else { *val };
    let thumb_y = track.bottom() - clamp_ui(norm, 0.0_f32, 1.0_f32) * track.height();
    painter.line_segment(
        [Pos2::new(track.left() + 2.0_f32, thumb_y), Pos2::new(track.right() - 2.0_f32, thumb_y)],
        Stroke::new(3.2_f32, Color32::WHITE),
    );
    painter.text(
        Pos2::new(rect.center().x, rect.bottom() - 7.0_f32),
        Align2::CENTER_CENTER,
        label,
        FontId::new(9.5_f32, FontFamily::Monospace),
        IonTheme::TEXT_MAIN,
    );
    changed
}

// ============================================================================
// 5. Central 160x160 Graphic LCD Vector Renderer (2x Scaled 320x320 Canvas)
// ============================================================================

/// Map logical Ion LCD coordinates `(lx, ly)` in `[0..160, 0..160]` onto physical `Rect`.
#[inline]
fn lcd_pt(rect: Rect, lx: f32, ly: f32) -> Pos2 {
    Pos2::new(
        rect.left() + (lx * (1.0_f32 / 160.0_f32)) * rect.width(),
        rect.top() + (ly * (1.0_f32 / 160.0_f32)) * rect.height(),
    )
}

fn format_knob_banner(knob: IonKnobId, state: &IonPanelState, prog: &IonProgram) -> String {
    match knob {
        IonKnobId::ProgramLevel => format!("PRGRM LVL: {:>3.0}%", prog.program_level * 100.0_f32),
        IonKnobId::AnalogDrift => format!("DRIFT: {:>3.0}%", prog.analog_drift * 100.0_f32),
        IonKnobId::PortaTime => format!("PORTA: {:.3} s", prog.porta_time_s),
        IonKnobId::LfoOrShRate => match state.active_lfo_tab {
            IonActiveLfoTab::Lfo1 => format!("LFO1 RATE: {:.2} Hz", prog.lfos[0].rate_hz),
            IonActiveLfoTab::Lfo2 => format!("LFO2 RATE: {:.2} Hz", prog.lfos[1].rate_hz),
            IonActiveLfoTab::SampleHold => format!("S&H RATE: {:.2} Hz", prog.sh_rate_hz),
        },
        IonKnobId::Osc1Tune => format!("O1 TUNE: {:+}st {:+.1}c", prog.oscs[0].semitone, prog.oscs[0].fine_cents),
        IonKnobId::Osc1Shape => format!("O1 SHAPE: {:+.0}%", prog.oscs[0].shape * 100.0_f32),
        IonKnobId::Osc2Tune => format!("O2 TUNE: {:+}st {:+.1}c", prog.oscs[1].semitone, prog.oscs[1].fine_cents),
        IonKnobId::Osc2Shape => format!("O2 SHAPE: {:+.0}%", prog.oscs[1].shape * 100.0_f32),
        IonKnobId::Osc3Tune => format!("O3 TUNE: {:+}st {:+.1}c", prog.oscs[2].semitone, prog.oscs[2].fine_cents),
        IonKnobId::Osc3Shape => format!("O3 SHAPE: {:+.0}%", prog.oscs[2].shape * 100.0_f32),
        IonKnobId::FmAmount => format!("FM AMT: {:>4.1}%", prog.fm_amt * 100.0_f32),
        IonKnobId::PreOsc1Level => format!("PRE O1: {:>3.0}% (B {:+.0})", prog.pre_level[0] * 100.0_f32, prog.pre_f1_f2_bal[0] * 50.0_f32),
        IonKnobId::PreOsc2Level => format!("PRE O2: {:>3.0}% (B {:+.0})", prog.pre_level[1] * 100.0_f32, prog.pre_f1_f2_bal[1] * 50.0_f32),
        IonKnobId::PreOsc3Level => format!("PRE O3: {:>3.0}% (B {:+.0})", prog.pre_level[2] * 100.0_f32, prog.pre_f1_f2_bal[2] * 50.0_f32),
        IonKnobId::PreAuxLevel => format!("PRE AUX: {:>3.0}%", prog.pre_level[3 + state.pre_aux_tab as usize] * 100.0_f32),
        IonKnobId::SeriesF1ToF2 => format!("F1->F2 SER: {:>3.0}%", prog.series_routing * 100.0_f32),
        IonKnobId::Filter1Cutoff => format!("F1 FREQ: {:>5.0} Hz", prog.filters[0].cutoff_hz),
        IonKnobId::Filter1Res => format!("F1 RES: {:>3.0}%", prog.filters[0].resonance * 100.0_f32),
        IonKnobId::Filter1EnvAmt => format!("F1 ENV: {:+4.0}%", prog.filters[0].env_amt * 100.0_f32),
        IonKnobId::Filter2CutoffOrOffset => {
            if prog.filters[1].offset_link {
                format!("F2 OFFS: {:+.2} oct", prog.filters[1].cutoff_hz)
            } else {
                format!("F2 FREQ: {:>5.0} Hz", prog.filters[1].cutoff_hz)
            }
        }
        IonKnobId::Filter2Res => format!("F2 RES: {:>3.0}%", prog.filters[1].resonance * 100.0_f32),
        IonKnobId::Filter2EnvAmt => format!("F2 ENV: {:+4.0}%", prog.filters[1].env_amt * 100.0_f32),
        IonKnobId::PostF1Level => format!("POST F1: {:>3.0}%", prog.post_level[0] * 100.0_f32),
        IonKnobId::PostF2Level => format!("POST F2: {:>3.0}%", prog.post_level[1] * 100.0_f32),
        IonKnobId::PostUnfilteredLevel => format!("UNFLT TAP: {:>3.0}%", prog.post_level[2] * 100.0_f32),
        IonKnobId::EnvAttack => format!("E{} ATK: {:.3} s", state.active_env + 1, prog.envs[state.active_env].attack_s),
        IonKnobId::EnvDecay => format!("E{} DEC: {:.3} s", state.active_env + 1, prog.envs[state.active_env].decay_s),
        IonKnobId::EnvSustainTime => {
            let st = prog.envs[state.active_env].sustain_time_s;
            if st > 30.0_f32 {
                format!("E{} SUS T: HOLD", state.active_env + 1)
            } else {
                format!("E{} SUS T: {:.3} s", state.active_env + 1, st)
            }
        }
        IonKnobId::EnvSustainLevel => format!("E{} SUS L: {:+.0}%", state.active_env + 1, prog.envs[state.active_env].sustain_lvl * 100.0_f32),
        IonKnobId::EnvRelease => format!("E{} REL: {:.3} s", state.active_env + 1, prog.envs[state.active_env].release_s),
    }
}

/// Render the iconic `160x160` Alesis Ion Graphic LCD (scaled to a crisp `300x300` vector viewport)
/// with interactive mouse curve-drawing when on `TrackingGen33`!
pub fn draw_ion_160x160_lcd(
    ui: &mut Ui,
    state: &mut IonPanelState,
    prog: &mut IonProgram,
    vocoder_env: Option<&[f32; 40]>,
) -> bool {
    let lcd_size = Vec2::new(288.0_f32, 288.0_f32); // 1.8x exact integer-clean multiple of 160x160
    let (rect, resp) = ui.allocate_exact_size(lcd_size, Sense::click_and_drag());
    let mut changed = false;

    let painter = ui.painter();
    painter.rect_filled(rect, 4.0_f32, IonTheme::LCD_BG);
    draw_box_outline(painter, rect, Stroke::new(2.0_f32, IonTheme::PANEL_BORDER));

    // Top 18-pixel status bar inside 160x160 logical screen
    let hdr_sep_l = lcd_pt(rect, 0.0_f32, 18.0_f32);
    let hdr_sep_r = lcd_pt(rect, 160.0_f32, 18.0_f32);
    painter.line_segment([hdr_sep_l, hdr_sep_r], Stroke::new(1.0_f32, IonTheme::LCD_INK_DIM));

    let part_char = (b'A' + (state.active_part as u8 & 7)) as char;
    let banner = format!("PT {} | {}", part_char, format_knob_banner(state.last_touched_knob, state, prog));
    painter.text(
        lcd_pt(rect, 4.0_f32, 9.0_f32),
        Align2::LEFT_CENTER,
        banner,
        FontId::new(11.0_f32, FontFamily::Monospace),
        IonTheme::LCD_INK_BRIGHT,
    );

    // Subtle 160x160 retro pixel grid lines (every 32 logical pixels)
    for g in 1..5 {
        let gx = (g * 32) as f32;
        painter.line_segment([lcd_pt(rect, gx, 18.0_f32), lcd_pt(rect, gx, 144.0_f32)], Stroke::new(0.6_f32, IonTheme::LCD_GRID));
    }
    for g in 1..4 {
        let gy = 18.0_f32 + (g * 32) as f32;
        painter.line_segment([lcd_pt(rect, 0.0_f32, gy), lcd_pt(rect, 160.0_f32, gy)], Stroke::new(0.6_f32, IonTheme::LCD_GRID));
    }

    match state.lcd_screen {
        IonLcdScreen::OscWaveforms => {
            // Plot all 3 morphing oscillators stacked in 3 swimlanes across y = 20..142
            for o in 0..3 {
                let y_mid = 38.0_f32 + (o as f32) * 38.0_f32;
                painter.line_segment([lcd_pt(rect, 6.0_f32, y_mid), lcd_pt(rect, 154.0_f32, y_mid)], Stroke::new(0.7_f32, IonTheme::LCD_GRID));
                let mut pts = Vec::with_capacity(75);
                for x_i in 0..=74 {
                    let phi = ((x_i as f32 / 74.0_f32) * 2.0_f32) % 1.0_f32;
                    let y = render_ion_wave(prog.oscs[o].wave, phi, 0.01_f32, prog.oscs[o].shape);
                    let lx = 6.0_f32 + (x_i as f32 / 74.0_f32) * 148.0_f32;
                    let ly = y_mid - clamp_ui(y, -1.05_f32, 1.05_f32) * 14.5_f32;
                    pts.push(lcd_pt(rect, lx, ly));
                }
                let col = if o == 0 { IonTheme::LCD_INK_BRIGHT } else { IonTheme::LCD_INK_DIM };
                painter.add(Shape::line(pts, Stroke::new(1.6_f32, col)));
                let w_tag = match prog.oscs[o].wave {
                    IonOscWave::Sine => "SIN",
                    IonOscWave::TriSaw => "T/S",
                    IonOscWave::Pulse => "PLS",
                };
                painter.text(
                    lcd_pt(rect, 8.0_f32, y_mid - 13.0_f32),
                    Align2::LEFT_CENTER,
                    format!("O{} {} {:+}o", o + 1, w_tag, prog.oscs[o].octave),
                    FontId::new(9.5_f32, FontFamily::Monospace),
                    IonTheme::LCD_ACCENT,
                );
            }
        }

        IonLcdScreen::FilterResponse => {
            // Analytic visual Bode curves for Filter 1 (bright) & Filter 2 (amber) + series badge
            let (fc1, fc2) = resolve_dual_filter_cutoffs(&prog.filters, 0.0_f32, 0.5_f32, &[0.0_f32; 2], 48_000.0_f32);
            let f_pair = [(fc1, prog.filters[0].resonance, prog.filters[0].kind, IonTheme::LCD_INK_BRIGHT),
                          (fc2, prog.filters[1].resonance, prog.filters[1].kind, IonTheme::LCD_ACCENT)];

            for &(fc, res, kind, stroke_c) in &f_pair {
                if kind == IonFilterType::Bypass {
                    continue;
                }
                let mut pts = Vec::with_capacity(65);
                let log_fc = log2_ui(fc);
                for k in 0..=64 {
                    let t = k as f32 / 64.0_f32;
                    // 20 Hz (log2=4.322) .. 20 kHz (log2=14.288) -> 9.966 octaves
                    let log_f = 4.321_9_f32 + t * 9.965_8_f32;
                    let d_oct = log_f - log_fc;
                    let db = match kind {
                        IonFilterType::Ob2PoleHp | IonFilterType::Op4PoleHp => {
                            let slope = if kind == IonFilterType::Op4PoleHp { 24.0_f32 } else { 12.0_f32 };
                            let skirt = if d_oct < 0.0_f32 { d_oct * slope } else { 0.0_f32 };
                            let peak = 14.0_f32 * res / (1.0_f32 + 16.0_f32 * d_oct * d_oct);
                            skirt + peak
                        }
                        IonFilterType::Ob2PoleBp | IonFilterType::SixPoleBp | IonFilterType::OctaveDualBp | IonFilterType::BandLimit => {
                            let steep = if kind == IonFilterType::SixPoleBp { 18.0_f32 } else { 9.0_f32 };
                            -steep * d_oct.abs() + 10.0_f32 * res / (1.0_f32 + 12.0_f32 * d_oct * d_oct)
                        }
                        IonFilterType::Comb1 | IonFilterType::Comb2 | IonFilterType::Comb3 | IonFilterType::Comb4 | IonFilterType::PhaseWarp => {
                            11.0_f32 * res * sin_turns_ui(d_oct * 1.65_f32)
                        }
                        IonFilterType::VocalFormant1 | IonFilterType::VocalFormant2 | IonFilterType::VocalFormant3 => {
                            let p1 = 10.0_f32 / (1.0_f32 + 20.0_f32 * (log_f - 9.2_f32) * (log_f - 9.2_f32));
                            let p2 = 8.0_f32 / (1.0_f32 + 24.0_f32 * (log_f - 10.4_f32) * (log_f - 10.4_f32));
                            let p3 = 6.0_f32 / (1.0_f32 + 28.0_f32 * (log_f - 11.3_f32) * (log_f - 11.3_f32));
                            -14.0_f32 + (1.0_f32 + res) * (p1 + p2 + p3)
                        }
                        _ => {
                            let slope = match kind {
                                IonFilterType::Ob2PoleLp => 12.0_f32,
                                IonFilterType::Tb3PoleLp => 18.0_f32,
                                IonFilterType::EightPoleLp => 48.0_f32,
                                _ => 24.0_f32,
                            };
                            let skirt = if d_oct > 0.0_f32 { -d_oct * slope } else { 0.0_f32 };
                            let peak = 15.0_f32 * res / (1.0_f32 + 18.0_f32 * d_oct * d_oct);
                            skirt + peak
                        }
                    };
                    let lx = 6.0_f32 + t * 148.0_f32;
                    let ly = clamp_ui(62.0_f32 - db * 1.45_f32, 22.0_f32, 138.0_f32);
                    pts.push(lcd_pt(rect, lx, ly));
                }
                painter.add(Shape::line(pts, Stroke::new(1.8_f32, stroke_c)));
            }
            painter.text(
                lcd_pt(rect, 6.0_f32, 134.0_f32),
                Align2::LEFT_CENTER,
                format!("F1:{} | F2:{}", filter_short_name(prog.filters[0].kind), filter_short_name(prog.filters[1].kind)),
                FontId::new(9.0_f32, FontFamily::Monospace),
                IonTheme::LCD_INK_BRIGHT,
            );
        }

        IonLcdScreen::EnvelopeAdssr => {
            // True 5-stage curved ADSSR plot with bipolar zero-line (`y = 88`)
            let env = &prog.envs[state.active_env];
            let y_zero = if state.active_env == 0 { 132.0_f32 } else { 92.0_f32 };
            let y_scale = if state.active_env == 0 { 104.0_f32 } else { 62.0_f32 };
            painter.line_segment([lcd_pt(rect, 6.0_f32, y_zero), lcd_pt(rect, 154.0_f32, y_zero)], Stroke::new(1.0_f32, IonTheme::LCD_INK_DIM));

            let shape_w = |t: f32, slope: IonEnvSlope, rising: bool| -> f32 {
                match slope {
                    IonEnvSlope::Linear => t,
                    IonEnvSlope::ExpPositive => if rising { (5.0_f32 * t) / (1.0_f32 + 4.0_f32 * t) } else { t / (5.0_f32 - 4.0_f32 * t) },
                    IonEnvSlope::ExpNegative => if rising { t / (5.0_f32 - 4.0_f32 * t) } else { (5.0_f32 * t) / (1.0_f32 + 4.0_f32 * t) },
                }
            };

            let mut pts = Vec::with_capacity(64);
            // 4 visual segments across x = 8..152: Attack (8..44), Decay (44..80), SusTime/Hold (80..116), Release (116..152)
            for s in 0..=16 {
                let t = s as f32 / 16.0_f32;
                let y = shape_w(t, env.atk_slope, true);
                pts.push(lcd_pt(rect, 8.0_f32 + t * 36.0_f32, y_zero - y * y_scale));
            }
            let sus = env.sustain_lvl;
            for s in 1..=16 {
                let t = s as f32 / 16.0_f32;
                let w = shape_w(t, env.dec_slope, sus >= 1.0_f32);
                let y = 1.0_f32 + w * (sus - 1.0_f32);
                pts.push(lcd_pt(rect, 44.0_f32 + t * 36.0_f32, y_zero - y * y_scale));
            }
            let sus_end = if env.sustain_time_s > 30.0_f32 { sus } else { 0.0_f32 };
            for s in 1..=16 {
                let t = s as f32 / 16.0_f32;
                let w = shape_w(t, env.rel_slope, sus_end >= sus);
                let y = sus + w * (sus_end - sus);
                pts.push(lcd_pt(rect, 80.0_f32 + t * 36.0_f32, y_zero - y * y_scale));
            }
            for s in 1..=16 {
                let t = s as f32 / 16.0_f32;
                let w = shape_w(t, env.rel_slope, 0.0_f32 >= sus_end);
                let y = sus_end * (1.0_f32 - w);
                pts.push(lcd_pt(rect, 116.0_f32 + t * 36.0_f32, y_zero - y * y_scale));
            }
            painter.add(Shape::line(pts, Stroke::new(2.0_f32, IonTheme::LCD_INK_BRIGHT)));
            let env_title = ["AMP ENV 1", "FILTER ENV 2 (BIPOLAR)", "PITCH/MOD ENV 3 (BIPOLAR)"][state.active_env & 3];
            painter.text(
                lcd_pt(rect, 8.0_f32, 26.0_f32),
                Align2::LEFT_CENTER,
                format!("{} [{}/{}/{}]", env_title, slope_short(env.atk_slope), slope_short(env.dec_slope), slope_short(env.rel_slope)),
                FontId::new(9.5_f32, FontFamily::Monospace),
                IonTheme::LCD_ACCENT,
            );
        }

        IonLcdScreen::ModMatrix12 => {
            // Show 6 visible rows around `selected_mod_slot` out of the 12 Modulation Matrix slots
            let start_row = if state.selected_mod_slot >= 5 { state.selected_mod_slot - 4 } else { 0 };
            for vis in 0..6 {
                let idx = start_row + vis;
                if idx >= 12 {
                    break;
                }
                let slot = &prog.mod_matrix[idx];
                let ly = 30.0_f32 + (vis as f32) * 18.5_f32;
                let is_sel = idx == state.selected_mod_slot;
                if is_sel {
                    let hi = Rect::from_min_max(lcd_pt(rect, 3.0_f32, ly - 7.5_f32), lcd_pt(rect, 157.0_f32, ly + 7.5_f32));
                    painter.rect_filled(hi, 2.0_f32, IonTheme::LCD_GRID);
                }
                let line = format!(
                    "#{:02} S:{:02} -> D:{:02} {:+5.1}% O:{:+.0}%",
                    idx + 1,
                    slot.src,
                    slot.dst,
                    slot.level * 100.0_f32,
                    slot.offset * 100.0_f32
                );
                painter.text(
                    lcd_pt(rect, 6.0_f32, ly),
                    Align2::LEFT_CENTER,
                    line,
                    FontId::new(10.0_f32, FontFamily::Monospace),
                    if is_sel { IonTheme::LCD_ACCENT } else { IonTheme::LCD_INK_BRIGHT },
                );
            }
        }

        IonLcdScreen::TrackingGen33 => {
            // Direct mouse-drawable 33-point (-16..0..+16) non-linear Tracking Generator curve!
            if resp.dragged() || resp.clicked() {
                if let Some(pointer) = resp.interact_pointer_pos() {
                    let norm_x = clamp_ui((pointer.x - rect.left()) / rect.width(), 0.04_f32, 0.96_f32);
                    let norm_y = clamp_ui((pointer.y - rect.top()) / rect.height(), 0.14_f32, 0.88_f32);
                    let pt_idx = clamp_ui(((norm_x - 0.04_f32) / 0.92_f32) * 32.0_f32 + 0.5_f32, 0.0_f32, 32.0_f32) as usize;
                    let val = clamp_ui(1.0_f32 - ((norm_y - 0.14_f32) / 0.74_f32) * 2.0_f32, -1.0_f32, 1.0_f32);
                    prog.tracking.points[pt_idx] = val;
                    changed = true;
                }
            }
            painter.line_segment([lcd_pt(rect, 6.0_f32, 81.0_f32), lcd_pt(rect, 154.0_f32, 81.0_f32)], Stroke::new(0.8_f32, IonTheme::LCD_INK_DIM));
            painter.line_segment([lcd_pt(rect, 80.0_f32, 22.0_f32), lcd_pt(rect, 80.0_f32, 140.0_f32)], Stroke::new(0.8_f32, IonTheme::LCD_INK_DIM));

            let mut pts = Vec::with_capacity(65);
            for k in 0..=64 {
                let x = -1.0_f32 + (k as f32 / 32.0_f32);
                let y = eval_tracking_gen(&prog.tracking, x);
                pts.push(lcd_pt(rect, 6.4_f32 + (k as f32 / 64.0_f32) * 147.2_f32, 81.0_f32 - y * 57.0_f32));
            }
            painter.add(Shape::line(pts, Stroke::new(1.9_f32, IonTheme::LCD_INK_BRIGHT)));
            painter.text(
                lcd_pt(rect, 6.0_f32, 25.0_f32),
                Align2::LEFT_CENTER,
                format!("TRACK GEN ({:?} - DRAG TO DRAW)", prog.tracking.grid),
                FontId::new(9.0_f32, FontFamily::Monospace),
                IonTheme::LCD_ACCENT,
            );
        }

        IonLcdScreen::MasterFxVocoder => {
            // 40-band real-time Vocoder spectrum analyzer + Drive / FX1 / FX2 summary
            painter.text(
                lcd_pt(rect, 6.0_f32, 27.0_f32),
                Align2::LEFT_CENTER,
                format!("DRV: {} ({:.0}%)", drive_short_name(prog.drive_type), prog.drive_level * 100.0_f32),
                FontId::new(9.5_f32, FontFamily::Monospace),
                IonTheme::LCD_INK_BRIGHT,
            );
            painter.text(
                lcd_pt(rect, 6.0_f32, 40.0_f32),
                Align2::LEFT_CENTER,
                format!("FX1: {} ({:.0}%) | FX2: {}", fx1_short_name(prog.fx1_type), prog.fx1_mix * 100.0_f32, fx2_short_name(prog.fx2_type)),
                FontId::new(9.0_f32, FontFamily::Monospace),
                IonTheme::LCD_ACCENT,
            );
            for b in 0..40 {
                let e = match vocoder_env {
                    Some(arr) => clamp_ui(arr[b] * 4.0_f32, 0.03_f32, 1.0_f32),
                    None => 0.12_f32 + 0.08_f32 * sin_turns_ui(b as f32 * 0.05_f32),
                };
                let lx0 = 6.0_f32 + (b as f32) * 3.7_f32;
                let bar = Rect::from_min_max(
                    lcd_pt(rect, lx0, 138.0_f32 - e * 84.0_f32),
                    lcd_pt(rect, lx0 + 2.6_f32, 138.0_f32),
                );
                painter.rect_filled(bar, 0.5_f32, IonTheme::LCD_INK_BRIGHT);
            }
        }
    }

    // Bottom 15-pixel clean-room parity notice bar inside the 160x160 LCD
    painter.line_segment([lcd_pt(rect, 0.0_f32, 145.0_f32), lcd_pt(rect, 160.0_f32, 145.0_f32)], Stroke::new(1.0_f32, IonTheme::LCD_INK_DIM));
    painter.text(
        lcd_pt(rect, 80.0_f32, 152.5_f32),
        Align2::CENTER_CENTER,
        ION_PARITY_NOTICE,
        FontId::new(8.5_f32, FontFamily::Monospace),
        IonTheme::LCD_INK_DIM,
    );

    changed
}

// ============================================================================
// 6. Top-Level Right-Pane Alesis Ion 30-Knob Control Surface (`F8` / `Shift+F8`)
// ============================================================================

/// Render the complete Alesis Ion / Micron superset control surface in Leviathan's right pane.
pub fn show_ion_right_pane(
    ui: &mut Ui,
    state: &mut IonPanelState,
    parts: &mut [IonPartState; 8],
    vocoder_env: Option<&[f32; 40]>,
) -> IonPanelActions {
    let mut actions = IonPanelActions::default();
    let p_idx = state.active_part & 7;

    // Top Header Strip: Alesis Ion nameplate + 8-Part Multitimbral Selector (A..H) + SysEx Actions
    ui.horizontal(|ui| {
        for pt in 0..8 {
            let lbl = ["A", "B", "C", "D", "E", "F", "G", "H"][pt];
            let glow = if parts[pt].enabled { 1.0_f32 } else { 0.4_f32 };
            if led_button(ui, lbl, state.active_part == pt, glow, 28.0_f32).clicked() {
                state.active_part = pt;
                parts[pt].enabled = true;
            }
        }
        if led_button(ui, "PIN LCD", state.pin_lcd_screen, 0.9_f32, 66.0_f32).clicked() {
            state.pin_lcd_screen = !state.pin_lcd_screen;
        }
        if led_button(ui, "LOAD .SYX", false, 0.0_f32, 74.0_f32).clicked() {
            actions.request_import_syx = true;
        }
        if led_button(ui, "MICRON PULL", false, 0.0_f32, 86.0_f32).clicked() {
            actions.request_midi_pull_edit = true;
        }
        if led_button(ui, "INIT", false, 0.0_f32, 46.0_f32).clicked() {
            parts[p_idx].program.init_default();
            actions.reset_init_patch = true;
            actions.program_changed = true;
        }
    });

    let part = &mut parts[p_idx];

    // Main 3-Column Hardware Console: [Left Wing (16 Knobs + 3 Wheels)] | [160x160 LCD + Soft Keys] | [Right Wing (14 Knobs)]
    ui.horizontal(|ui| {
        // ==================== LEFT WING (16 Knobs + 3 Backlit Wheels) ====================
        ui.vertical(|ui| {
            // Strip 1: Performance & LFO (Knobs 1..4: Red Program Level, Drift, Porta, LFO/S&H Rate)
            ui.horizontal(|ui| {
                let mut prg_n = part.program.program_level;
                if ion_rotary_knob(ui, "VOLUME", &mut prg_n, 0.85_f32, false, true, IonKnobId::ProgramLevel, IonLcdScreen::MasterFxVocoder, state) {
                    part.program.program_level = prg_n;
                    actions.program_changed = true;
                }
                let mut drf_n = part.program.analog_drift;
                if ion_rotary_knob(ui, "DRIFT", &mut drf_n, 0.25_f32, false, false, IonKnobId::AnalogDrift, IonLcdScreen::OscWaveforms, state) {
                    part.program.analog_drift = drf_n;
                    actions.program_changed = true;
                }
                let mut prt_n = clamp_ui((part.program.porta_time_s / 10.0_f32).sqrt(), 0.0_f32, 1.0_f32);
                if ion_rotary_knob(ui, "PORTA", &mut prt_n, 0.0_f32, false, false, IonKnobId::PortaTime, IonLcdScreen::OscWaveforms, state) {
                    part.program.porta_time_s = prt_n * prt_n * 10.0_f32;
                    actions.program_changed = true;
                }
                let cur_rate = match state.active_lfo_tab {
                    IonActiveLfoTab::Lfo1 => part.program.lfos[0].rate_hz,
                    IonActiveLfoTab::Lfo2 => part.program.lfos[1].rate_hz,
                    IonActiveLfoTab::SampleHold => part.program.sh_rate_hz,
                };
                // Log mapping across 0.01 Hz .. 1000 Hz (5 decades = 16.6096 octaves)
                let mut rate_n = clamp_ui((log2_ui(cur_rate * 100.0_f32)) / 16.609_64_f32, 0.0_f32, 1.0_f32);
                if ion_rotary_knob(ui, "LFO/SH", &mut rate_n, 0.35_f32, false, false, IonKnobId::LfoOrShRate, IonLcdScreen::ModMatrix12, state) {
                    let hz = clamp_ui(0.01_f32 * fast_exp2(rate_n * 16.609_64_f32), 0.01_f32, 1000.0_f32);
                    match state.active_lfo_tab {
                        IonActiveLfoTab::Lfo1 => part.program.lfos[0].rate_hz = hz,
                        IonActiveLfoTab::Lfo2 => part.program.lfos[1].rate_hz = hz,
                        IonActiveLfoTab::SampleHold => part.program.sh_rate_hz = hz,
                    }
                    actions.program_changed = true;
                }
            });

            ui.horizontal(|ui| {
                if led_button(ui, "LFO1", state.active_lfo_tab == IonActiveLfoTab::Lfo1, 0.9_f32, 50.0_f32).clicked() {
                    state.active_lfo_tab = IonActiveLfoTab::Lfo1;
                }
                if led_button(ui, "LFO2", state.active_lfo_tab == IonActiveLfoTab::Lfo2, 0.9_f32, 50.0_f32).clicked() {
                    state.active_lfo_tab = IonActiveLfoTab::Lfo2;
                }
                if led_button(ui, "S&H", state.active_lfo_tab == IonActiveLfoTab::SampleHold, 0.9_f32, 46.0_f32).clicked() {
                    state.active_lfo_tab = IonActiveLfoTab::SampleHold;
                }
                let sync_lbl = match part.program.sync_mode {
                    IonSyncMode::Off => "SYNC:OFF",
                    IonSyncMode::Hard2To1 => "HARD 2>1",
                    IonSyncMode::Hard2And3To1 => "HRD 23>1",
                    IonSyncMode::Soft2To1 => "SOFT 2>1",
                    IonSyncMode::Soft2And3To1 => "SFT 23>1",
                };
                if led_button(ui, sync_lbl, part.program.sync_mode != IonSyncMode::Off, 0.95_f32, 72.0_f32).clicked() {
                    part.program.sync_mode = match part.program.sync_mode {
                        IonSyncMode::Off => IonSyncMode::Hard2To1,
                        IonSyncMode::Hard2To1 => IonSyncMode::Hard2And3To1,
                        IonSyncMode::Hard2And3To1 => IonSyncMode::Soft2To1,
                        IonSyncMode::Soft2To1 => IonSyncMode::Soft2And3To1,
                        IonSyncMode::Soft2And3To1 => IonSyncMode::Off,
                    };
                    actions.program_changed = true;
                }
            });

            // Strip 2: 3 Morphing Oscillators + FM Amount (Knobs 5..11 = 7 knobs)
            for o in 0..3 {
                let (tune_id, shape_id) = match o {
                    0 => (IonKnobId::Osc1Tune, IonKnobId::Osc1Shape),
                    1 => (IonKnobId::Osc2Tune, IonKnobId::Osc2Shape),
                    _ => (IonKnobId::Osc3Tune, IonKnobId::Osc3Shape),
                };
                ui.horizontal(|ui| {
                    let mut tune_n = clamp_ui((part.program.oscs[o].fine_cents + 100.0_f32) * 0.005_f32, 0.0_f32, 1.0_f32);
                    if ion_rotary_knob(ui, &format!("O{} FINE", o + 1), &mut tune_n, 0.5_f32, true, false, tune_id, IonLcdScreen::OscWaveforms, state) {
                        part.program.oscs[o].fine_cents = -100.0_f32 + tune_n * 200.0_f32;
                        actions.program_changed = true;
                    }
                    let mut shp_n = clamp_ui((part.program.oscs[o].shape + 1.0_f32) * 0.5_f32, 0.0_f32, 1.0_f32);
                    if ion_rotary_knob(ui, &format!("O{} SHP", o + 1), &mut shp_n, 0.5_f32, true, false, shape_id, IonLcdScreen::OscWaveforms, state) {
                        part.program.oscs[o].shape = -1.0_f32 + shp_n * 2.0_f32;
                        actions.program_changed = true;
                    }
                    let w_lbl = match part.program.oscs[o].wave {
                        IonOscWave::Sine => "SIN",
                        IonOscWave::TriSaw => "T/S",
                        IonOscWave::Pulse => "PLS",
                    };
                    if led_button(ui, w_lbl, true, 0.7_f32, 42.0_f32).clicked() {
                        part.program.oscs[o].wave = match part.program.oscs[o].wave {
                            IonOscWave::Sine => IonOscWave::TriSaw,
                            IonOscWave::TriSaw => IonOscWave::Pulse,
                            IonOscWave::Pulse => IonOscWave::Sine,
                        };
                        state.lcd_screen = IonLcdScreen::OscWaveforms;
                        actions.program_changed = true;
                    }
                    // Variable-intensity octave transpose button (glows brighter at +/-3 oct per SOS review!)
                    let oct = part.program.oscs[o].octave;
                    let oct_glow = (oct.unsigned_abs() as f32) * (1.0_f32 / 3.0_f32);
                    if led_button(ui, &format!("{:+}o", oct), oct != 0, oct_glow, 40.0_f32).clicked() {
                        part.program.oscs[o].octave = if oct >= 3 { -3 } else { oct + 1 };
                        actions.program_changed = true;
                    }
                });
            }

            // FM Amount Knob (#11) + Pre-Filter Mix (Knobs 12..16 = 5 knobs)
            ui.horizontal(|ui| {
                let mut fm_n = part.program.fm_amt;
                if ion_rotary_knob(ui, "FM AMT", &mut fm_n, 0.0_f32, false, false, IonKnobId::FmAmount, IonLcdScreen::OscWaveforms, state) {
                    part.program.fm_amt = fm_n;
                    if fm_n > 0.001_f32 && part.program.fm_alg == IonFmAlg::Off {
                        part.program.fm_alg = IonFmAlg::Lin2To1;
                    }
                    actions.program_changed = true;
                }
                let fm_lbl = match part.program.fm_alg {
                    IonFmAlg::Off => "FM:OFF",
                    IonFmAlg::Lin2To1 => "LIN 2>1",
                    IonFmAlg::Lin2And3To1 => "LIN23>1",
                    IonFmAlg::Lin3To2To1 => "LIN321",
                    IonFmAlg::Exp2To1 => "EXP 2>1",
                    IonFmAlg::Exp3To2To1 => "EXP321",
                };
                if led_button(ui, fm_lbl, part.program.fm_alg != IonFmAlg::Off, 0.9_f32, 68.0_f32).clicked() {
                    part.program.fm_alg = match part.program.fm_alg {
                        IonFmAlg::Off => IonFmAlg::Lin2To1,
                        IonFmAlg::Lin2To1 => IonFmAlg::Lin2And3To1,
                        IonFmAlg::Lin2And3To1 => IonFmAlg::Lin3To2To1,
                        IonFmAlg::Lin3To2To1 => IonFmAlg::Exp2To1,
                        IonFmAlg::Exp2To1 => IonFmAlg::Exp3To2To1,
                        IonFmAlg::Exp3To2To1 => IonFmAlg::Off,
                    };
                    actions.program_changed = true;
                }
                if led_button(ui, if state.pre_edit_balance { "PRE:BAL" } else { "PRE:LVL" }, state.pre_edit_balance, 0.85_f32, 68.0_f32).clicked() {
                    state.pre_edit_balance = !state.pre_edit_balance;
                }
            });

            // Pre-Filter Mix Row (Knobs 12..16)
            ui.horizontal(|ui| {
                let pre_ids = [IonKnobId::PreOsc1Level, IonKnobId::PreOsc2Level, IonKnobId::PreOsc3Level];
                for i in 0..3 {
                    if !state.pre_edit_balance {
                        let mut v = part.program.pre_level[i];
                        if ion_rotary_knob(ui, &format!("MIX {}", i + 1), &mut v, 0.75_f32, false, false, pre_ids[i], IonLcdScreen::FilterResponse, state) {
                            part.program.pre_level[i] = v;
                            actions.program_changed = true;
                        }
                    } else {
                        let mut b = (part.program.pre_f1_f2_bal[i] + 1.0_f32) * 0.5_f32;
                        if ion_rotary_knob(ui, &format!("BAL {}", i + 1), &mut b, 0.0_f32, true, false, pre_ids[i], IonLcdScreen::FilterResponse, state) {
                            part.program.pre_f1_f2_bal[i] = -1.0_f32 + b * 2.0_f32;
                            actions.program_changed = true;
                        }
                    }
                }
                let aux_i = 3 + state.pre_aux_tab as usize;
                let mut aux_v = part.program.pre_level[aux_i];
                if ion_rotary_knob(ui, "AUX LVL", &mut aux_v, 0.0_f32, false, false, IonKnobId::PreAuxLevel, IonLcdScreen::FilterResponse, state) {
                    part.program.pre_level[aux_i] = aux_v;
                    actions.program_changed = true;
                }
                let mut ser_v = part.program.series_routing;
                if ion_rotary_knob(ui, "F1->F2", &mut ser_v, 0.0_f32, false, false, IonKnobId::SeriesF1ToF2, IonLcdScreen::FilterResponse, state) {
                    part.program.series_routing = ser_v;
                    actions.program_changed = true;
                }
            });
        });

        // ==================== CENTER CONSOLE (160x160 LCD + 3 Wheels) ====================
        ui.vertical(|ui| {
            // 6 Direct LCD Mode Soft-Buttons
            ui.horizontal(|ui| {
                let tabs = [
                    ("OSC", IonLcdScreen::OscWaveforms),
                    ("VCF", IonLcdScreen::FilterResponse),
                    ("ENV", IonLcdScreen::EnvelopeAdssr),
                    ("MOD", IonLcdScreen::ModMatrix12),
                    ("TRK", IonLcdScreen::TrackingGen33),
                    ("V/FX", IonLcdScreen::MasterFxVocoder),
                ];
                for &(lbl, scr) in &tabs {
                    if led_button(ui, lbl, state.lcd_screen == scr, 0.95_f32, 45.0_f32).clicked() {
                        state.lcd_screen = scr;
                    }
                }
            });

            if draw_ion_160x160_lcd(ui, state, &mut part.program, vocoder_env) {
                actions.program_changed = true;
            }

            // Contextual Soft-Row beneath 160x160 LCD + 3 Backlit Wheels
            ui.horizontal(|ui| {
                let _ = ion_backlit_wheel(ui, "PTCH", &mut part.wheels[0], true, state.latch_pitch_wheel);
                let _ = ion_backlit_wheel(ui, "M1", &mut part.wheels[1], false, true);
                let _ = ion_backlit_wheel(ui, "M2", &mut part.wheels[2], false, true);

                ui.vertical(|ui| {
                    if led_button(ui, "LATCH PB", state.latch_pitch_wheel, 0.8_f32, 82.0_f32).clicked() {
                        state.latch_pitch_wheel = !state.latch_pitch_wheel;
                    }
                    let aux_lbl = match state.pre_aux_tab {
                        IonPreAuxTab::RingMod => "AUX:RING",
                        IonPreAuxTab::Noise => if part.program.noise_pink { "AUX:PINK" } else { "AUX:WHTE" },
                        IonPreAuxTab::ExtIn => "AUX:EXT",
                    };
                    if led_button(ui, aux_lbl, true, 0.75_f32, 82.0_f32).clicked() {
                        state.pre_aux_tab = match state.pre_aux_tab {
                            IonPreAuxTab::RingMod => IonPreAuxTab::Noise,
                            IonPreAuxTab::Noise => {
                                if part.program.noise_pink {
                                    part.program.noise_pink = false;
                                    actions.program_changed = true;
                                    IonPreAuxTab::Noise
                                } else {
                                    part.program.noise_pink = true;
                                    IonPreAuxTab::ExtIn
                                }
                            }
                            IonPreAuxTab::ExtIn => IonPreAuxTab::RingMod,
                        };
                    }
                    // Quick Drive / FX1 / FX2 cyclers for MasterFxVocoder workflow
                    if led_button(ui, drive_short_name(part.program.drive_type), part.program.drive_type != IonDriveType::Bypass, 0.85_f32, 106.0_f32).clicked() {
                        part.program.drive_type = IonDriveType::from_u8(((part.program.drive_type as u8) + 1) % 7);
                        state.lcd_screen = IonLcdScreen::MasterFxVocoder;
                        actions.program_changed = true;
                    }
                    if led_button(ui, fx1_short_name(part.program.fx1_type), part.program.fx1_type != IonFx1Type::Bypass, 0.85_f32, 106.0_f32).clicked() {
                        let next = ((part.program.fx1_type as u8) + 1) % 8;
                        part.program.fx1_type = match next {
                            1 => IonFx1Type::Chorus,
                            2 => IonFx1Type::ThetaFlanger,
                            3 => IonFx1Type::ThruZeroFlanger,
                            4 => IonFx1Type::SuperPhaser,
                            5 => IonFx1Type::StringPhaser,
                            6 => IonFx1Type::Slapback,
                            7 => IonFx1Type::Vocoder40,
                            _ => IonFx1Type::Bypass,
                        };
                        if part.program.fx1_type != IonFx1Type::Bypass && part.program.fx1_mix < 0.05_f32 {
                            part.program.fx1_mix = 0.50_f32;
                        }
                        state.lcd_screen = IonLcdScreen::MasterFxVocoder;
                        actions.program_changed = true;
                    }
                    if led_button(ui, fx2_short_name(part.program.fx2_type), part.program.fx2_type != IonFx2Type::Bypass, 0.85_f32, 106.0_f32).clicked() {
                        part.program.fx2_type = IonFx2Type::from_sysex_u8(((part.program.fx2_type as u8) + 1) % 7);
                        state.lcd_screen = IonLcdScreen::MasterFxVocoder;
                        actions.program_changed = true;
                    }
                });
            });
        });

        // ==================== RIGHT WING (14 Knobs: Dual 20-Mode VCF + Post-Mix + 5-Stage ADSSR) ====================
        ui.vertical(|ui| {
            // Filter 1 (Knobs 17..19) + 20-Mode Cycler
            ui.horizontal(|ui| {
                if led_button(ui, filter_short_name(part.program.filters[0].kind), part.program.filters[0].kind != IonFilterType::Bypass, 0.9_f32, 132.0_f32).clicked() {
                    part.program.filters[0].kind = IonFilterType::from_sysex_u8(((part.program.filters[0].kind as u8) + 1) % 21);
                    state.lcd_screen = IonLcdScreen::FilterResponse;
                    actions.program_changed = true;
                }
            });
            ui.horizontal(|ui| {
                let mut f1_n = clamp_ui((log2_ui(part.program.filters[0].cutoff_hz) - 4.321_928_f32) / 9.965_784_f32, 0.0_f32, 1.0_f32);
                if ion_rotary_knob(ui, "F1 FREQ", &mut f1_n, 0.65_f32, false, false, IonKnobId::Filter1Cutoff, IonLcdScreen::FilterResponse, state) {
                    part.program.filters[0].cutoff_hz = clamp_ui(20.0_f32 * fast_exp2(f1_n * 9.965_784_f32), 20.0_f32, 20_000.0_f32);
                    actions.program_changed = true;
                }
                let mut r1_n = part.program.filters[0].resonance;
                if ion_rotary_knob(ui, "F1 RES", &mut r1_n, 0.35_f32, false, false, IonKnobId::Filter1Res, IonLcdScreen::FilterResponse, state) {
                    part.program.filters[0].resonance = r1_n;
                    actions.program_changed = true;
                }
                let mut e1_n = (part.program.filters[0].env_amt + 1.0_f32) * 0.5_f32;
                if ion_rotary_knob(ui, "F1 ENV", &mut e1_n, 0.5_f32, true, false, IonKnobId::Filter1EnvAmt, IonLcdScreen::FilterResponse, state) {
                    part.program.filters[0].env_amt = -1.0_f32 + e1_n * 2.0_f32;
                    actions.program_changed = true;
                }
            });

            // Filter 2 (Knobs 20..22) + 20-Mode Cycler + [OFFSET] Link Toggle
            ui.horizontal(|ui| {
                if led_button(ui, filter_short_name(part.program.filters[1].kind), part.program.filters[1].kind != IonFilterType::Bypass, 0.9_f32, 132.0_f32).clicked() {
                    part.program.filters[1].kind = IonFilterType::from_sysex_u8(((part.program.filters[1].kind as u8) + 1) % 21);
                    state.lcd_screen = IonLcdScreen::FilterResponse;
                    actions.program_changed = true;
                }
                if led_button(ui, "OFFSET", part.program.filters[1].offset_link, 1.0_f32, 62.0_f32).clicked() {
                    part.program.filters[1].offset_link = !part.program.filters[1].offset_link;
                    part.program.filters[1].cutoff_hz = if part.program.filters[1].offset_link { 1.0_f32 } else { 1200.0_f32 };
                    actions.program_changed = true;
                }
            });
            ui.horizontal(|ui| {
                if part.program.filters[1].offset_link {
                    let mut off_n = clamp_ui((part.program.filters[1].cutoff_hz + 4.0_f32) * 0.125_f32, 0.0_f32, 1.0_f32);
                    if ion_rotary_knob(ui, "F2 OFFS", &mut off_n, 0.5_f32, true, false, IonKnobId::Filter2CutoffOrOffset, IonLcdScreen::FilterResponse, state) {
                        part.program.filters[1].cutoff_hz = -4.0_f32 + off_n * 8.0_f32;
                        actions.program_changed = true;
                    }
                } else {
                    let mut f2_n = clamp_ui((log2_ui(part.program.filters[1].cutoff_hz) - 4.321_928_f32) / 9.965_784_f32, 0.0_f32, 1.0_f32);
                    if ion_rotary_knob(ui, "F2 FREQ", &mut f2_n, 0.65_f32, false, false, IonKnobId::Filter2CutoffOrOffset, IonLcdScreen::FilterResponse, state) {
                        part.program.filters[1].cutoff_hz = clamp_ui(20.0_f32 * fast_exp2(f2_n * 9.965_784_f32), 20.0_f32, 20_000.0_f32);
                        actions.program_changed = true;
                    }
                }
                let mut r2_n = part.program.filters[1].resonance;
                if ion_rotary_knob(ui, "F2 RES", &mut r2_n, 0.35_f32, false, false, IonKnobId::Filter2Res, IonLcdScreen::FilterResponse, state) {
                    part.program.filters[1].resonance = r2_n;
                    actions.program_changed = true;
                }
                let mut e2_n = (part.program.filters[1].env_amt + 1.0_f32) * 0.5_f32;
                if ion_rotary_knob(ui, "F2 ENV", &mut e2_n, 0.5_f32, true, false, IonKnobId::Filter2EnvAmt, IonLcdScreen::FilterResponse, state) {
                    part.program.filters[1].env_amt = -1.0_f32 + e2_n * 2.0_f32;
                    actions.program_changed = true;
                }
            });

            // Post-Filter Mix (Knobs 23..25) + Polarity / Pan toggles
            ui.horizontal(|ui| {
                let post_ids = [IonKnobId::PostF1Level, IonKnobId::PostF2Level, IonKnobId::PostUnfilteredLevel];
                let post_lbls = ["POST F1", "POST F2", "UNFLT"];
                for c in 0..3 {
                    if !state.post_edit_pan {
                        let mut lv = part.program.post_level[c];
                        if ion_rotary_knob(ui, post_lbls[c], &mut lv, if c == 0 { 1.0_f32 } else { 0.0_f32 }, false, false, post_ids[c], IonLcdScreen::FilterResponse, state) {
                            part.program.post_level[c] = lv;
                            actions.program_changed = true;
                        }
                    } else {
                        let mut pn = (part.program.post_pan[c] + 1.0_f32) * 0.5_f32;
                        if ion_rotary_knob(ui, post_lbls[c], &mut pn, 0.5_f32, true, false, post_ids[c], IonLcdScreen::FilterResponse, state) {
                            part.program.post_pan[c] = -1.0_f32 + pn * 2.0_f32;
                            actions.program_changed = true;
                        }
                    }
                }
                ui.vertical(|ui| {
                    if led_button(ui, if state.post_edit_pan { "PAN" } else { "LVL" }, state.post_edit_pan, 0.85_f32, 48.0_f32).clicked() {
                        state.post_edit_pan = !state.post_edit_pan;
                    }
                    if led_button(ui, "F1 -", part.program.post_polarity_inv[0], 0.9_f32, 48.0_f32).clicked() {
                        part.program.post_polarity_inv[0] = !part.program.post_polarity_inv[0];
                        actions.program_changed = true;
                    }
                    if led_button(ui, "F2 -", part.program.post_polarity_inv[1], 0.9_f32, 48.0_f32).clicked() {
                        part.program.post_polarity_inv[1] = !part.program.post_polarity_inv[1];
                        actions.program_changed = true;
                    }
                });
            });

            // 5-Stage Curved ADSSR Envelopes (Knobs 26..30 = 5 knobs + [AMP / FLT / MOD] selectors)
            ui.horizontal(|ui| {
                for (ei, name) in [(0usize, "AMP E1"), (1, "FLT E2"), (2, "MOD E3")] {
                    if led_button(ui, name, state.active_env == ei, 0.95_f32, 62.0_f32).clicked() {
                        state.active_env = ei;
                        state.lcd_screen = IonLcdScreen::EnvelopeAdssr;
                    }
                }
                let env_s = &mut part.program.envs[state.active_env];
                if led_button(ui, slope_short(env_s.dec_slope), env_s.dec_slope != IonEnvSlope::Linear, 0.8_f32, 50.0_f32).clicked() {
                    let next = match env_s.dec_slope {
                        IonEnvSlope::Linear => IonEnvSlope::ExpPositive,
                        IonEnvSlope::ExpPositive => IonEnvSlope::ExpNegative,
                        IonEnvSlope::ExpNegative => IonEnvSlope::Linear,
                    };
                    env_s.dec_slope = next;
                    env_s.rel_slope = next;
                    actions.program_changed = true;
                }
            });

            ui.horizontal(|ui| {
                let env = &mut part.program.envs[state.active_env];
                // Log time mapping: 0.0005 s .. 30.0 s (15.87267 octaves)
                let t_to_n = |s: f32| clamp_ui(log2_ui(s * 2000.0_f32) / 15.872_675_f32, 0.0_f32, 1.0_f32);
                let n_to_t = |n: f32| clamp_ui(0.000_5_f32 * fast_exp2(n * 15.872_675_f32), 0.000_5_f32, 30.0_f32);

                let mut atk_n = t_to_n(env.attack_s);
                if ion_rotary_knob(ui, "ATTACK", &mut atk_n, 0.20_f32, false, false, IonKnobId::EnvAttack, IonLcdScreen::EnvelopeAdssr, state) {
                    env.attack_s = n_to_t(atk_n);
                    actions.program_changed = true;
                }
                let mut dec_n = t_to_n(env.decay_s);
                if ion_rotary_knob(ui, "DECAY", &mut dec_n, 0.55_f32, false, false, IonKnobId::EnvDecay, IonLcdScreen::EnvelopeAdssr, state) {
                    env.decay_s = n_to_t(dec_n);
                    actions.program_changed = true;
                }
                let mut st_n = if env.sustain_time_s > 30.0_f32 { 1.0_f32 } else { t_to_n(env.sustain_time_s) * 0.96_f32 };
                if ion_rotary_knob(ui, "SUS T", &mut st_n, 1.0_f32, false, false, IonKnobId::EnvSustainTime, IonLcdScreen::EnvelopeAdssr, state) {
                    env.sustain_time_s = if st_n > 0.97_f32 { 100.0_f32 } else { n_to_t(st_n / 0.96_f32) };
                    actions.program_changed = true;
                }
                let is_bip = state.active_env > 0;
                let mut sl_n = if is_bip { (env.sustain_lvl + 1.0_f32) * 0.5_f32 } else { env.sustain_lvl };
                if ion_rotary_knob(ui, "SUS L", &mut sl_n, if is_bip { 0.825_f32 } else { 0.65_f32 }, is_bip, false, IonKnobId::EnvSustainLevel, IonLcdScreen::EnvelopeAdssr, state) {
                    env.sustain_lvl = if is_bip { -1.0_f32 + sl_n * 2.0_f32 } else { sl_n };
                    actions.program_changed = true;
                }
                let mut rel_n = t_to_n(env.release_s);
                if ion_rotary_knob(ui, "RELEASE", &mut rel_n, 0.50_f32, false, false, IonKnobId::EnvRelease, IonLcdScreen::EnvelopeAdssr, state) {
                    env.release_s = n_to_t(rel_n);
                    actions.program_changed = true;
                }
            });
        });
    });

    //Unused warning guard for loop mode enum re-export parity
    let _ = IonEnvLoop::Off;
    let _ = IonTrackingGrid::Points16;
    let _ = IonUnfilteredSrc::Osc1;

    actions
}

// ============================================================================
// 7. Cargo Workspace Unit Tests (`cargo test -p leviathan-app`)
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_dsp::ion::IonSynth;

    #[test]
    fn verify_all_30_knob_banners_and_20_filter_labels() {
        let synth: Box<IonSynth> = unsafe {
            let layout = std::alloc::Layout::new::<IonSynth>();
            let ptr = std::alloc::alloc_zeroed(layout) as *mut IonSynth;
            IonSynth::init_in_place(ptr, 48_000.0_f32);
            Box::from_raw(ptr)
        };
        let state = IonPanelState::default();
        let all_knobs = [
            IonKnobId::ProgramLevel, IonKnobId::AnalogDrift, IonKnobId::PortaTime, IonKnobId::LfoOrShRate,
            IonKnobId::Osc1Tune, IonKnobId::Osc1Shape, IonKnobId::Osc2Tune, IonKnobId::Osc2Shape,
            IonKnobId::Osc3Tune, IonKnobId::Osc3Shape, IonKnobId::FmAmount,
            IonKnobId::PreOsc1Level, IonKnobId::PreOsc2Level, IonKnobId::PreOsc3Level,
            IonKnobId::PreAuxLevel, IonKnobId::SeriesF1ToF2,
            IonKnobId::Filter1Cutoff, IonKnobId::Filter1Res, IonKnobId::Filter1EnvAmt,
            IonKnobId::Filter2CutoffOrOffset, IonKnobId::Filter2Res, IonKnobId::Filter2EnvAmt,
            IonKnobId::PostF1Level, IonKnobId::PostF2Level, IonKnobId::PostUnfilteredLevel,
            IonKnobId::EnvAttack, IonKnobId::EnvDecay, IonKnobId::EnvSustainTime,
            IonKnobId::EnvSustainLevel, IonKnobId::EnvRelease,
        ];
        assert_eq!(all_knobs.len(), 30);
        for &k in &all_knobs {
            let banner = format_knob_banner(k, &state, &synth.parts[0].program);
            assert!(!banner.is_empty());
        }
        for code in 0..=20_u8 {
            let lbl = filter_short_name(IonFilterType::from_sysex_u8(code));
            assert!(!lbl.is_empty());
        }
    }
}
