//! Saving, adding and editing the Ion's patch bay modules.

use eframe::egui;
use leviathan_dsp::ion::{IonAdssrParams, IonFilterType, IonOscParams};
use leviathan_dsp::ion_lane::{self, ALL_FILTERS, DRIVES, FMS, LOOPS, SLOPES, SYNCS, WAVES};
use leviathan_dsp::patchbay::PatchModule;
use serde::{Deserialize, Serialize};

fn index<T: PartialEq>(all: &[T], x: T) -> u8 {
    all.iter().position(|item| *item == x).unwrap_or(0) as u8
}

fn pick<T: Copy>(all: &[T], i: u8) -> T {
    all.get(usize::from(i)).copied().unwrap_or(all[0])
}

/// Stored by table index; an unknown filter index loads as Bypass, which the
/// patch check refuses, rather than as some other filter.
pub fn filter_index(kind: IonFilterType) -> u8 {
    index(&ALL_FILTERS, kind)
}

pub fn filter_from_index(i: u8) -> IonFilterType {
    ALL_FILTERS.get(usize::from(i)).copied().unwrap_or(IonFilterType::Bypass)
}

pub fn drive_index(kind: leviathan_dsp::ion::IonDriveType) -> u8 {
    index(&DRIVES, kind)
}

pub fn drive_from_index(i: u8) -> leviathan_dsp::ion::IonDriveType {
    pick(&DRIVES, i)
}

pub fn sync_index(mode: leviathan_dsp::ion::IonSyncMode) -> u8 {
    index(&SYNCS, mode)
}

pub fn sync_from_index(i: u8) -> leviathan_dsp::ion::IonSyncMode {
    pick(&SYNCS, i)
}

pub fn fm_index(alg: leviathan_dsp::ion::IonFmAlg) -> u8 {
    index(&FMS, alg)
}

pub fn fm_from_index(i: u8) -> leviathan_dsp::ion::IonFmAlg {
    pick(&FMS, i)
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredIonOsc {
    wave: u8,
    octave: i8,
    semitone: i8,
    fine_cents: f32,
    shape: f32,
}

impl From<IonOscParams> for StoredIonOsc {
    fn from(osc: IonOscParams) -> Self {
        Self { wave: index(&WAVES, osc.wave), octave: osc.octave, semitone: osc.semitone, fine_cents: osc.fine_cents, shape: osc.shape }
    }
}

impl From<StoredIonOsc> for IonOscParams {
    fn from(osc: StoredIonOsc) -> Self {
        let mut params = ion_lane::init_program().oscs[0];
        params.wave = pick(&WAVES, osc.wave);
        params.octave = osc.octave;
        params.semitone = osc.semitone;
        params.pitch_wheel_enable = false;
        params.fine_cents = osc.fine_cents;
        params.shape = osc.shape;
        params
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct StoredIonEnv {
    attack_s: f32,
    decay_s: f32,
    sustain_lvl: f32,
    sustain_time_s: f32,
    release_s: f32,
    velocity_amt: f32,
    rel_vel_amt: f32,
    /// Attack, decay and release curves.
    slopes: [u8; 3],
    loop_mode: u8,
    free_run: bool,
    legato_reset: bool,
}

impl From<IonAdssrParams> for StoredIonEnv {
    fn from(env: IonAdssrParams) -> Self {
        Self {
            attack_s: env.attack_s,
            decay_s: env.decay_s,
            sustain_lvl: env.sustain_lvl,
            sustain_time_s: env.sustain_time_s,
            release_s: env.release_s,
            velocity_amt: env.velocity_amt,
            rel_vel_amt: env.rel_vel_amt,
            slopes: [env.atk_slope, env.dec_slope, env.rel_slope].map(|slope| index(&SLOPES, slope)),
            loop_mode: index(&LOOPS, env.loop_mode),
            free_run: env.free_run,
            legato_reset: env.legato_reset,
        }
    }
}

impl From<StoredIonEnv> for IonAdssrParams {
    fn from(env: StoredIonEnv) -> Self {
        let mut params = ion_lane::init_program().envs[0];
        params.attack_s = env.attack_s;
        params.decay_s = env.decay_s;
        params.sustain_lvl = env.sustain_lvl;
        params.sustain_time_s = env.sustain_time_s;
        params.release_s = env.release_s;
        params.velocity_amt = env.velocity_amt;
        params.rel_vel_amt = env.rel_vel_amt;
        [params.atk_slope, params.dec_slope, params.rel_slope] = env.slopes.map(|slope| pick(&SLOPES, slope));
        params.loop_mode = pick(&LOOPS, env.loop_mode);
        params.free_run = env.free_run;
        params.legato_reset = env.legato_reset;
        params
    }
}

/// The five modules as Patch Studio adds them, from the Ion's init program.
pub fn new_modules() -> [(&'static str, PatchModule); 5] {
    let mut init = ion_lane::init_program();
    // A patch has no pitch wheel; V/Oct carries pitch.
    init.oscs.iter_mut().for_each(|osc| osc.pitch_wheel_enable = false);
    [
        ("Ion Filter · 20 types", PatchModule::IonFilter { kind: IonFilterType::Mg4PoleLp, cutoff_hz: 950.0, resonance: 0.35 }),
        (
            "Ion Oscillators · sync and FM",
            PatchModule::IonOsc {
                oscs: init.oscs,
                sync: init.sync_mode,
                fm: init.fm_alg,
                fm_amt: init.fm_amt,
                drift: init.analog_drift,
            },
        ),
        (
            "Ion Drive",
            PatchModule::IonDrive { kind: leviathan_dsp::ion::IonDriveType::TubeOverdrive, level: 0.2, output: init.program_level },
        ),
        ("Ion Envelope", PatchModule::IonEnvelope { env: init.envs[0] }),
        ("Ion LFO", PatchModule::IonLfo { rate_hz: init.lfos[0].rate_hz }),
    ]
}

/// One line on the module's ports, for the module help.
pub fn help(module: &PatchModule) -> Option<&'static str> {
    Some(match module {
        PatchModule::IonFilter { .. } => {
            "One Ion filter per channel. Cutoff CV is 1 V/oct; Resonance CV adds V/10. Up to four Ion filters per patch, including bypassed ones."
        }
        PatchModule::IonOsc { .. } => {
            "V/Oct: 0 V = C4. FM CV adds V/10 to the FM amount; Shape CV adds V/5 to every oscillator's shape. Outputs are mono on both channels."
        }
        PatchModule::IonDrive { .. } => "Stereo in and out. Drive CV adds V/10 to the drive level.",
        PatchModule::IonEnvelope { .. } => {
            "Gate opens the envelope; its falling edge starts the release. Output is 0–10 V. Velocity CV is 0–10 V; unpatched plays full velocity."
        }
        PatchModule::IonLfo { .. } => "Eight shapes at ±5 V, in quadrature pairs. Rate CV is 1 V/oct; Reset restarts the cycle.",
        _ => return None,
    })
}

fn slider<'a>(ui: &mut egui::Ui, value: &'a mut f32, range: core::ops::RangeInclusive<f32>, text: &str) -> bool {
    ui.add(egui::Slider::new(value, range).clamping(egui::SliderClamping::Edits).text(text)).changed()
}

fn log_slider(ui: &mut egui::Ui, value: &mut f32, range: core::ops::RangeInclusive<f32>, text: &str) -> bool {
    ui.add(egui::Slider::new(value, range).logarithmic(true).clamping(egui::SliderClamping::Edits).text(text)).changed()
}

fn combo<T: Copy + PartialEq>(ui: &mut egui::Ui, id: (&str, u16), value: &mut T, all: &[T], label: fn(T) -> &'static str) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id).selected_text(label(*value)).show_ui(ui, |ui| {
        for item in all {
            changed |= ui.selectable_value(value, *item, label(*item)).changed();
        }
    });
    changed
}

fn sync_label(mode: leviathan_dsp::ion::IonSyncMode) -> &'static str {
    use leviathan_dsp::ion::IonSyncMode::*;
    match mode {
        Off => "Sync off",
        Hard2To1 => "Hard sync 2→1",
        Hard2And3To1 => "Hard sync 2+3→1",
        Soft2To1 => "Soft sync 2→1",
        Soft2And3To1 => "Soft sync 2+3→1",
    }
}

fn fm_label(alg: leviathan_dsp::ion::IonFmAlg) -> &'static str {
    use leviathan_dsp::ion::IonFmAlg::*;
    match alg {
        Off => "FM off",
        Lin2To1 => "Linear 2→1",
        Lin2And3To1 => "Linear 2+3→1",
        Lin3To2To1 => "Linear 3→2→1",
        Exp2To1 => "Exponential 2→1",
        Exp3To2To1 => "Exponential 3→2→1",
    }
}

fn wave_label(wave: leviathan_dsp::ion::IonOscWave) -> &'static str {
    use leviathan_dsp::ion::IonOscWave::*;
    match wave {
        Sine => "Sine",
        TriSaw => "Tri/Saw",
        Pulse => "Pulse",
    }
}

fn loop_label(mode: leviathan_dsp::ion::IonEnvLoop) -> &'static str {
    use leviathan_dsp::ion::IonEnvLoop::*;
    match mode {
        Off => "No loop",
        DecayHold => "Loop to decay",
        FreeRun => "Free run",
    }
}

/// Edits an Ion module's parameters; false for any other module.
pub fn editor(ui: &mut egui::Ui, id: u16, module: &mut PatchModule) -> bool {
    let mut changed = false;
    match module {
        PatchModule::IonFilter { kind, cutoff_hz, resonance } => {
            changed |= combo(ui, ("ion_filter", id), kind, &ALL_FILTERS[1..], crate::ion_panel::filter_short_name);
            changed |= log_slider(ui, cutoff_hz, 20.0..=20_000.0, "Cutoff Hz");
            changed |= slider(ui, resonance, 0.0..=1.0, "Resonance");
        }
        PatchModule::IonOsc { oscs, sync, fm, fm_amt, drift } => {
            ui.horizontal_wrapped(|ui| {
                changed |= combo(ui, ("ion_sync", id), sync, &SYNCS, sync_label);
                changed |= combo(ui, ("ion_fm", id), fm, &FMS, fm_label);
            });
            changed |= slider(ui, fm_amt, 0.0..=1.0, "FM amount");
            changed |= slider(ui, drift, 0.0..=1.0, "Analog drift");
            for (i, osc) in oscs.iter_mut().enumerate() {
                ui.push_id(("ion_osc", id, i), |ui| {
                    ui.collapsing(format!("Oscillator {}", i + 1), |ui| {
                        changed |= combo(ui, ("ion_wave", id), &mut osc.wave, &WAVES, wave_label);
                        changed |= ui.add(egui::Slider::new(&mut osc.octave, -3..=3).text("Octave")).changed();
                        changed |= ui.add(egui::Slider::new(&mut osc.semitone, -12..=12).text("Semitone")).changed();
                        changed |= slider(ui, &mut osc.fine_cents, -100.0..=100.0, "Fine cents");
                        changed |= slider(ui, &mut osc.shape, -1.0..=1.0, "Shape");
                    });
                });
            }
        }
        PatchModule::IonDrive { kind, level, output } => {
            changed |= combo(ui, ("ion_drive", id), kind, &DRIVES, crate::ion_panel::drive_short_name);
            changed |= slider(ui, level, 0.0..=1.0, "Drive");
            changed |= slider(ui, output, 0.0..=1.0, "Output");
        }
        PatchModule::IonEnvelope { env } => {
            changed |= log_slider(ui, &mut env.attack_s, 0.0..=60.0, "Attack s");
            changed |= log_slider(ui, &mut env.decay_s, 0.0..=60.0, "Decay s");
            changed |= slider(ui, &mut env.sustain_lvl, 0.0..=1.0, "Sustain");
            changed |= log_slider(ui, &mut env.sustain_time_s, 0.0..=100.0, "Sustain time s (above 30 holds)");
            changed |= log_slider(ui, &mut env.release_s, 0.0..=60.0, "Release s");
            changed |= slider(ui, &mut env.velocity_amt, 0.0..=1.0, "Velocity");
            ui.horizontal_wrapped(|ui| {
                for (slope, name) in [(&mut env.atk_slope, "atk"), (&mut env.dec_slope, "dec"), (&mut env.rel_slope, "rel")] {
                    ui.label(name);
                    changed |= combo(ui, (name, id), slope, &SLOPES, crate::ion_panel::slope_short);
                }
            });
            ui.horizontal_wrapped(|ui| {
                changed |= combo(ui, ("ion_loop", id), &mut env.loop_mode, &LOOPS, loop_label);
                changed |= ui.checkbox(&mut env.free_run, "Free run").changed();
            });
        }
        PatchModule::IonLfo { rate_hz } => {
            changed |= log_slider(ui, rate_hz, 0.01..=1000.0, "Rate Hz");
        }
        _ => {}
    }
    changed
}
