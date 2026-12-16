// SPDX-License-Identifier: BSD-3-Clause
//! Read-only inspection of score targets. Never mix the edit cursor's locks
//! with the transport's control frame.
use crate::{perc_ui, ui_style, LeviathanApp};
use eframe::egui;
use leviathan_core::{
    control::{ControlFrame, ControlOp, ControlSource, ControlTarget},
    morph::MorphBank,
    MixerLock, SoundLock,
};
use leviathan_dsp::{control as dsp, LaneChannel, LanePatch, MachineKind};

const MIX: [(&str, u16); 4] = [
    ("Level", dsp::MIXER_LEVEL),
    ("Pan", dsp::MIXER_PAN),
    ("Delay send", dsp::MIXER_DELAY_SEND),
    ("FX send", dsp::MIXER_FX_SEND),
];

fn channel_values(c: LaneChannel) -> [f32; 4] {
    [c.level, c.pan, c.delay_send, c.fx_send]
}

struct Trace {
    target: ControlTarget,
    base: f32,
    controlled: f32,
    morphed: f32,
    kit_default: Option<f32>,
    locked: bool,
    result: f32,
}

struct Inputs<'a> {
    lane: usize,
    patch: LanePatch,
    channel: LaneChannel,
    sound: SoundLock,
    mix: MixerLock,
    frame: &'a ControlFrame,
    bank: Option<&'a MorphBank>,
    amount: f32,
}

impl Inputs<'_> {
    fn trace(&self, index: usize) -> Trace {
        let lane = self.lane as u8;
        let bank = self
            .bank
            .map(|b| b as &dyn leviathan_core::morph_compiled::MorphLookup);
        if index < 8 {
            let target = ControlTarget::Voice {
                lane,
                parameter: dsp::VOICE_MACRO_BASE + index as u16,
            };
            let base = self.patch.params[index];
            let patch =
                dsp::resolve_lane_patch(self.patch, self.lane, self.frame, bank, self.amount);
            let machine = MachineKind::from_patch_and_lock(&patch, &self.sound);
            Trace {
                target,
                base,
                controlled: self.frame.apply(target, base),
                morphed: patch.params[index],
                kit_default: (machine == MachineKind::OtisKit && machine != patch.machine)
                    .then(|| patch.step_base_params(machine)[index]),
                locked: self.sound.has_param(index),
                result: patch.resolve_lock(&self.sound).values[index],
            }
        } else {
            let slot = index - 8;
            let target = ControlTarget::Mixer {
                lane,
                parameter: MIX[slot].1,
            };
            let base = channel_values(self.channel)[slot];
            let channel =
                dsp::resolve_lane_channel(self.channel, self.lane, self.frame, bank, self.amount);
            Trace {
                target,
                base,
                controlled: self.frame.apply(target, base),
                morphed: channel_values(channel)[slot],
                kit_default: None,
                locked: [None, self.mix.pan, self.mix.delay_send, self.mix.fx_send][slot].is_some(),
                result: channel_values(channel.with_lock(self.mix))[slot],
            }
        }
    }
}

#[derive(Clone, Copy, Default)]
struct View {
    playback: bool,
    index: usize,
}

impl LeviathanApp {
    pub(super) fn draw_provenance(&self, ui: &mut egui::Ui, lane: usize) {
        egui::CollapsingHeader::new("Parameter provenance").show(ui, |ui| {
            let id = ui.id().with("parameter_view");
            let mut view = ui.data(|d| d.get_temp::<View>(id)).unwrap_or_default();
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut view.playback, false, "Selected step");
                ui.selectable_value(&mut view.playback, true, "Playback");
            });
            self.provenance_body(ui, lane, &mut view);
            ui.data_mut(|d| d.insert_temp(id, view));
        });
    }

    fn provenance_body(&self, ui: &mut egui::Ui, lane: usize, view: &mut View) {
        let cv = &self.latest_cv;
        let live = view.playback;
        let (pattern, row, sound, mix) = if live {
            if !self.playing || cv.run_v <= 2.5 {
                ui.label("Start playback to follow score controls and held locks.");
                return;
            }
            (
                cv.score_pattern,
                cv.row,
                cv.locks[lane],
                cv.mixer_locks[lane],
            )
        } else {
            let c = &self.patterns[self.selected_pattern].lanes[lane][self.cursor.row];
            (self.selected_pattern, self.cursor.row, c.lock, c.mix)
        };
        let Some(pat) = self.patterns.get(pattern) else {
            return;
        };
        let patch = self.lane_patches[lane];
        let machine = MachineKind::from_patch_and_lock(&patch, &sound);
        let spec = perc_ui::macro_spec(machine, self.instruments.perc.lanes[lane].engine);
        ui.small(format!(
            "Lane {} · Pattern {pattern:02X} · Row {row:02X} · {}",
            lane + 1,
            machine.display_name()
        ));
        let label = |i: usize| {
            if i < 8 {
                format!("P{i} · {}", spec.params[i].name)
            } else {
                format!("Mixer · {}", MIX[i - 8].0)
            }
        };
        egui::ComboBox::from_id_salt("parameter_target")
            .width(ui.available_width())
            .truncate()
            .selected_text(label(view.index))
            .show_ui(ui, |ui| {
                for i in 0..8 + MIX.len() {
                    ui.selectable_value(&mut view.index, i, label(i));
                }
            });
        if view.index < 8 {
            if self
                .instruments
                .clip_lanes
                .as_ref()
                .is_some_and(|clips| clips.has_lane(lane))
            {
                ui.label("Clip lane bypasses the synth. Choose a mixer parameter.");
                return;
            }
            if sound.machine >= 0 {
                ui.small(format!(
                    "Engine override · {} → {}",
                    patch.machine.display_name(),
                    machine.display_name()
                ));
            }
        }
        let settings = &self.instruments.performance_morph;
        let mut bank = settings.to_bank();
        if live {
            if let Some(state) = self.gesture {
                [bank.active_a, bank.active_b] = state.pair;
            }
        }
        let empty = ControlFrame::default();
        let frame = if live { &cv.controls } else { &empty };
        let amount = if self.offline_player.is_some() {
            dsp::resolve_morph_value(self.gesture.map_or(settings.live_morph, |s| s.morph), frame)
        } else {
            self.effective_morph
        };
        let t = Inputs {
            lane,
            patch,
            channel: self.lane_mix.dsp_channels()[lane],
            sound,
            mix,
            frame,
            bank: live.then_some(&bank),
            amount,
        }
        .trace(view.index);
        let (a, b) = bank.entries(t.target);
        let control = pat
            .controls
            .lanes
            .iter()
            .enumerate()
            .find(|(_, c)| c.enabled && c.target == t.target);
        let applied = frame
            .values
            .iter()
            .enumerate()
            .find(|(_, v)| v.target == t.target && (v.base_mix != 1. || v.offset != 0.));
        let owner = if t.locked {
            if live {
                "Held lock"
            } else {
                "Step lock"
            }
        } else if t.kit_default.is_some() {
            "Kit default"
        } else if live && ((a.is_some() && amount < 1.) || (b.is_some() && amount > 0.)) {
            "A/B blend"
        } else if applied.is_some() {
            "Score control"
        } else {
            "Lane base"
        };
        // An engine override can give the same slot a different meaning.
        let suffix = |kind, value| {
            if view.index < 8 {
                crate::param_ui::macro_suffix(kind, view.index, value)
            } else {
                String::new()
            }
        };
        let title = if live { "Score target" } else { "Stored value" };
        ui.colored_label(
            if t.locked {
                ui_style::ACCENT_AMBER
            } else {
                ui_style::ACCENT_CYAN
            },
            format!("{title}  {:.3}  ·  {owner}{}", t.result, suffix(machine, t.result)),
        );
        ui.label(format!("Lane base  {:.3}{}", t.base, suffix(patch.machine, t.base)));
        if let Some((i, c)) = control {
            let clock = match c.source {
                ControlSource::Rows => "rows".into(),
                ControlSource::Notes(n) => format!("notes on lane {}", n + 1),
            };
            ui.label(format!(
                "C{} · {clock}{}",
                i + 1,
                if c.phrase.is_some() {
                    " · linked phrase"
                } else {
                    ""
                }
            ));
            if !live {
                let event = c.event_at(&self.patterns, row);
                ui.small(match event.op {
                    ControlOp::Set => format!("Set {:.3}", event.value),
                    ControlOp::Ramp => {
                        format!("Ramp to {:.3} over {} beats", event.value, event.beats)
                    }
                    ControlOp::Lfo => format!("{:?} LFO · {} beats", event.shape, event.beats),
                    ControlOp::Empty => "No event here. Earlier motion may continue.".into(),
                    op => format!("{op:?}"),
                });
            }
        }
        if let Some((i, _)) = applied {
            ui.label(format!("After C{}  {:.3}", i + 1, t.controlled));
        }
        if a.is_some() || b.is_some() {
            for (side, id, entry) in [("A", bank.active_a, a), ("B", bank.active_b, b)] {
                if let Some(e) = entry {
                    let name = settings.snapshot_label(usize::from(id));
                    ui.small(format!(
                        "{side} · {name} · {:.3} at {:.0}% depth",
                        e.value,
                        e.depth * 100.
                    ));
                } else {
                    ui.small(format!("{side} · unchanged"));
                }
            }
            if live {
                ui.label(format!(
                    "After morph ({:.1}%)  {:.3}",
                    amount * 100.,
                    t.morphed
                ));
            }
        } else if t.controlled != t.morphed {
            ui.label(format!("After range limit  {:.3}", t.morphed));
        }
        if let Some(v) = t.kit_default {
            ui.label(format!("Kit override defaults  {v:.3}"));
        }
        if t.locked {
            ui.label(format!(
                "{owner} overrides upstream values  →  {:.3}",
                t.result
            ));
        }
        if live {
            let clock = if self.offline_player.is_some() {
                "Offline clock"
            } else {
                "Score frame"
            };
            let gate = if cv.gate_v[lane] > 2.5 {
                "open"
            } else {
                "closed"
            };
            ui.small(format!("{clock} · gate {gate}. Locks can carry over. Target before smoothing and instrument processing."));
        } else {
            if row >= pat.length || !pat.lanes[lane][row].active {
                ui.small("Inactive step · settings stored only.");
            }
            ui.small("Stored values exclude automation and morph. Choose Playback to follow them.");
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use leviathan_core::{control::ControlValue, morph::MorphEntry};

    #[test]
    fn automation_then_partial_morph_then_lock() {
        let target = ControlTarget::Voice {
            lane: 2,
            parameter: dsp::VOICE_MACRO_BASE + 1,
        };
        let mut frame = ControlFrame::default();
        frame.values[1] = ControlValue {
            target,
            base_mix: 0.5,
            offset: 0.125,
            ..Default::default()
        };
        let mut bank = MorphBank {
            active_b: 1,
            ..Default::default()
        };
        bank.snapshots[0].entries[0] = MorphEntry {
            target,
            value: 1.,
            depth: 0.5,
        };
        let mut input = Inputs {
            lane: 2,
            patch: LanePatch::default(),
            channel: leviathan_dsp::DEFAULT_LANE_CHANNELS[2],
            sound: SoundLock::default(),
            mix: MixerLock::default(),
            frame: &frame,
            bank: Some(&bank),
            amount: 0.5,
        };
        input.patch.params[1] = 0.5;
        let t = input.trace(1);
        assert_eq!(
            (t.base, t.controlled, t.morphed, t.result),
            (0.5, 0.375, 0.53125, 0.53125)
        );
        input.amount = 1.;
        assert_eq!(input.trace(1).result, 0.375);
        input.sound.machine = MachineKind::OtisKit as i16;
        let kit = input.trace(1);
        assert_eq!(kit.kit_default, Some(kit.result));
        input.sound.mask = 2;
        input.sound.values[1] = 0.;
        assert_eq!(input.trace(1).result, 0.);
        assert!(input.trace(1).locked);
    }

    #[test]
    fn mixer_trace_preserves_signed_pan_and_zero_send_locks() {
        let mut frame = ControlFrame::default();
        frame.values[0] = ControlValue {
            target: ControlTarget::Mixer {
                lane: 0,
                parameter: dsp::MIXER_PAN,
            },
            base_mix: 0.,
            offset: -0.75,
            ..Default::default()
        };
        let mut input = Inputs {
            lane: 0,
            patch: LanePatch::default(),
            channel: leviathan_dsp::DEFAULT_LANE_CHANNELS[0],
            sound: SoundLock::default(),
            mix: MixerLock::default(),
            frame: &frame,
            bank: None,
            amount: 0.,
        };
        assert_eq!(input.trace(9).result, -0.75);
        input.mix.pan = Some(0.);
        input.mix.delay_send = Some(0.);
        input.mix.fx_send = Some(0.75);
        for (slot, result) in [(9, 0.), (10, 0.), (11, 0.75)] {
            let t = input.trace(slot);
            assert!(t.locked);
            assert_eq!(t.result, result);
        }
        assert!(!input.trace(8).locked);
    }

    #[test]
    fn playback_reads_held_locks_without_editing_selected_step() {
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let mut app = LeviathanApp::with_audio(&cc, |_, _, _, _, _| Err("UI test".into()));
        let c = &mut app.patterns[app.selected_pattern].lanes[0][app.cursor.row];
        c.active = true;
        c.lock.mask = 1;
        c.lock.values[0] = 0.875;
        let before = *c;
        let render = |app: &LeviathanApp, playback| {
            let out = ctx.run(
                egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(
                        egui::Pos2::ZERO,
                        egui::vec2(305., 630.),
                    )),
                    ..Default::default()
                },
                |ctx| {
                    egui::CentralPanel::default().show(ctx, |ui| {
                        app.provenance_body(ui, 0, &mut View { playback, index: 0 })
                    });
                },
            );
            out.shapes
                .into_iter()
                .filter_map(|s| match s.shape {
                    egui::Shape::Text(t) => Some(t.galley.text().to_owned()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n")
        };
        assert!(render(&app, true).contains("Start playback"));
        app.playing = true;
        app.latest_cv.run_v = 10.;
        app.latest_cv.row = 12;
        app.latest_cv.locks[0].mask = 1;
        app.latest_cv.locks[0].values[0] = 0.125;
        app.latest_cv.controls.values[1] = ControlValue {
            target: ControlTarget::Voice {
                lane: 0,
                parameter: dsp::VOICE_MACRO_BASE,
            },
            base_mix: 0.,
            offset: 0.25,
            ..Default::default()
        };
        let live = render(&app, true);
        assert!(
            live.contains("Score target  0.125  ·  Held lock")
                && live.contains("Held lock · 146 ms")
                && live.contains("After C2  0.250")
                && live.contains("Row 0C"),
            "{live}"
        );
        let selected = render(&app, false);
        assert!(
            selected.contains("Stored value  0.875  ·  Step lock")
                && selected.contains("Step lock · 784 ms")
                && !selected.contains("After C2"),
            "{selected}"
        );
        assert_eq!(
            before,
            app.patterns[app.selected_pattern].lanes[0][app.cursor.row]
        );
    }
}
