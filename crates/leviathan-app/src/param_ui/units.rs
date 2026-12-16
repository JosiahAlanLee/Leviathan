//! Interpret a stored macro target, never a measurement of the audio output.
use leviathan_dsp::{
    droid_graph::{Filter, Shaper},
    macro_units as dsp, MachineKind,
};

pub(super) struct Reading {
    pub compact: String,
    pub detail: String,
}

fn simple(compact: String) -> Reading {
    Reading {
        detail: compact.clone(),
        compact,
    }
}

fn time(seconds: f32) -> String {
    let ms = seconds * 1000.;
    if ms < 100. {
        format!("{ms:.1} ms")
    } else {
        format!("{ms:.0} ms")
    }
}

fn decay(seconds: f32, scope: &str) -> Reading {
    let compact = time(seconds);
    Reading {
        detail: format!("{scope} time constant · {compact}"),
        compact,
    }
}

pub(super) fn read(machine: MachineKind, slot: usize, p: f32) -> Option<Reading> {
    use MachineKind::*;
    if !p.is_finite() || !(0.0..=1.0).contains(&p) {
        return None;
    }
    let percent = || format!("{:.1}%", p * 100.);
    let gain = |x: f32| format!("{x:.2}×");
    Some(match (machine, slot) {
        (KickDrum | SubBass | NoiseWash | AcidLead | ChordStab, 0) => {
            decay(dsp::legacy_decay(p), "Held amplitude")
        }
        (KickDrum, 1) => simple(gain(1.8 + 2.2 * p)),
        (KickDrum, 4) => {
            let hz = dsp::kick_sweep_hz(p);
            Reading {
                compact: format!("+{hz:.0} Hz"),
                detail: format!("Pitch envelope depth · +{hz:.1} Hz above 48 Hz"),
            }
        }
        (SubBass, 1) => simple(gain(1.6 + (p - 0.5) * 2.)),
        (NoiseWash, 1) => simple(gain(0.55 + (p - 0.5) * 0.70)),
        (AcidLead, 1) if (p - 0.5).abs() < 1e-6 => simple("Bypass".into()),
        (AcidLead, 1) => simple(gain(1. + 2.4 * p)),
        (ChordStab, 1) => simple(format!("{:.4}×", 1.498307 + (p - 0.5) * 0.04)),
        (PrismHarp, 0) => simple(format!("{:.1}% length", dsp::prism_pick(p) * 100.)),
        (PrismHarp, 1) => decay(dsp::prism_life(p), "Root fundamental decay"),
        (PrismHarp, 3) => simple(format!("{:.1}% transfer", 54. * p)),
        (PrismHarp, 5) => {
            simple(["Low · D2", "Mid · D3", "High · D4"][dsp::prism_register(p)].into())
        }
        (PrismHarp, 6) if p == 0. => simple("Off".into()),
        (PrismHarp, 6) => simple(format!("{:.1} /s", 90. * p)),
        (PrismHarp, 7) => simple(percent()),
        (Fs77FormantFm, 0) => {
            let compact = time(dsp::fs77_decay(p, true));
            Reading {
                detail: format!(
                    "Amplitude time constants · held {compact}, released {}",
                    time(dsp::fs77_decay(p, false))
                ),
                compact,
            }
        }
        (Fs77FormantFm, 3) => {
            let (f1, f2) = dsp::vowel_formant_pair_hz(p);
            let vowels = ["u", "o", "a", "e", "i"];
            let pos = p * 4.;
            let i = pos as usize;
            let compact = if pos.fract() == 0. {
                format!("/{}/", vowels[i])
            } else {
                format!("/{}/ → /{}/", vowels[i], vowels[i + 1])
            };
            Reading {
                detail: format!("{compact} · F1 {f1:.0} Hz · F2 {f2:.0} Hz"),
                compact: format!("{compact}  {f1:.0}/{f2:.0} Hz"),
            }
        }
        (Fs77FormantFm, 5) => {
            use dsp::Fs77Algorithm::*;
            let (alg, ratio) = dsp::fs77_algorithm(p);
            let name = match alg {
                Cascade => "Cascade",
                DualFormant => "Dual",
                RcmStack => "RCM",
                Vowel => "Vowel",
            };
            simple(format!("{name} {ratio}×"))
        }
        (DroidFm | DroidFoldedPhase | DroidInharmonic | DroidPhaseFeedback, _) => {
            simple(match slot {
                0 => match machine {
                    DroidFm => format!("{:.2} rad", 0.1 + 7. * p),
                    DroidFoldedPhase => format!("{:.1}%", 12. + 76. * p),
                    DroidInharmonic => format!("{:.3}×", 2.01 + 1.5 * p),
                    _ => format!("{:.2} rad", 3. * p),
                },
                1 => match machine {
                    DroidFm => gain(1. + 5. * p),
                    DroidFoldedPhase => format!("{:.2} rad", 1.57 + 5. * p),
                    DroidInharmonic => format!("{:.3}×", 3.79 + 2. * p),
                    _ => gain(0.5 + 3. * p),
                },
                2 => time(dsp::droid_attack(p)),
                3 => time(dsp::droid_release(p)),
                4 => format!("{:+.2} st", 4. * p - 2.),
                5 => format!("{:+.1}°", 180. * p - 90.),
                6 => gain(0.5 + p),
                7 => percent(),
                _ => return None,
            })
        }
        (
            DroidResonator | DroidCoupledPhase | DroidNeural | DroidRecurrent | DroidGranular
            | DroidImprint,
            _,
        ) => {
            let index = (3. * p + 0.5) as usize;
            simple(match slot {
                4 => Shaper::from_index(index).label().into(),
                5 => Filter::from_index(index).label().into(),
                6 => match machine {
                    DroidGranular | DroidImprint => format!(
                        "Bank {}",
                        (p * (leviathan_dsp::droid_memory_bank::BANKS - 1) as f32 + 0.5) as usize
                            + 1
                    ),
                    DroidRecurrent | DroidNeural => percent(),
                    _ => time(dsp::droid_attack(p)),
                },
                7 => match machine {
                    DroidGranular => if p >= 0.5 { "Reverse" } else { "Forward" }.into(),
                    DroidRecurrent => percent(),
                    _ => time(dsp::droid_release(p)),
                },
                _ => return None,
            })
        }
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use MachineKind::*;

    fn short(machine: MachineKind, slot: usize, p: f32) -> String {
        read(machine, slot, p).unwrap().compact
    }

    #[test]
    fn fs77_interpolates_both_centres_and_handles_last_zone() {
        let show = |p| read(Fs77FormantFm, 3, p).unwrap().detail;
        assert_eq!(show(0.), "/u/ · F1 310 Hz · F2 870 Hz");
        assert_eq!(show(0.625), "/a/ → /e/ · F1 630 Hz · F2 1495 Hz");
        assert_eq!(show(1.), "/i/ · F1 290 Hz · F2 2290 Hz");
        assert_eq!(short(Fs77FormantFm, 5, 0.25), "Dual 0.5×");
        assert_eq!(short(Fs77FormantFm, 5, 1.), "Vowel 7×");
    }

    #[test]
    fn macro_slots_follow_the_engine_and_its_limits() {
        assert_eq!(short(KickDrum, 0, 0.), "65.5 ms");
        assert_eq!(short(KickDrum, 0, 1.), "873 ms");
        assert_eq!(short(AcidLead, 1, 0.5), "Bypass");
        assert_eq!(short(PrismHarp, 1, 0.5), "940 ms");
        assert_eq!(short(PrismHarp, 5, 1. / 3.), "Mid · D3");
        assert_eq!(short(PrismHarp, 5, 1.), "High · D4");
        assert_eq!(short(DroidFm, 2, 0.5), "76.0 ms");
        assert_eq!(short(DroidFm, 4, 0.), "-2.00 st");
        assert_eq!(short(DroidGranular, 4, 0.5), "Ring");
        assert_eq!(short(DroidGranular, 6, 1.), "Bank 8");
        assert_eq!(short(DroidGranular, 7, 0.5), "Reverse");
        assert_eq!(short(DroidRecurrent, 7, 0.5), "50.0%");
        assert_eq!(short(DroidImprint, 7, 0.5), "505 ms");
    }

    #[test]
    fn unmapped_and_invalid_values_never_get_invented_units() {
        assert_eq!(super::super::describe_macro(KickDrum, 2, 0.437), "0.437");
        assert!(read(FourOpFm, 0, 0.5).is_none());
        for v in [f32::NAN, f32::INFINITY, -0.1, 1.1] {
            assert!(read(Fs77FormantFm, 3, v).is_none());
        }
    }

    #[test]
    fn drawing_both_editors_keeps_the_original_precision() {
        let ctx = eframe::egui::Context::default();
        let mut value = 0.437123_f32;
        let before = value.to_bits();
        let _ = ctx.run(Default::default(), |ctx| {
            eframe::egui::CentralPanel::default().show(ctx, |ui| {
                for base in [None, Some(0.5)] {
                    assert!(!super::super::draw_macro_styled(
                        ui,
                        Fs77FormantFm.spec(),
                        3,
                        &mut value,
                        base,
                        base.is_some()
                    ));
                    assert_eq!(before, value.to_bits());
                }
            });
        });
    }
}
