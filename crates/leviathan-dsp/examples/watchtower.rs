//! Stereo 48 kHz f32le. Dry control, four zero-offset towers, four at +11.
use leviathan_dsp::{
    bytebus_lab::{BusSignal, ClockSource, NamagiriNode, NamagiriParams},
    dream::Dream,
    oracle::{Kamea, Tone, Yarrow},
    watchtower::{lookup, Watchtower},
};
use std::{
    collections::HashMap,
    io::{self, Write},
};
const SR: f32 = 48000.;
const STEP: usize = 13500;
type Phrase = [u8; 16];
fn dream(notes: Phrase) -> Phrase {
    let mut d = Dream::default();
    let mut result = [0; 16];
    for j in 0..32 {
        d.step(0., [0.; 4], true);
        let pitch = d.step((notes[j % 16] as f32 - 60.) / 12., [10., 0., 0., 0.], true);
        assert_eq!(d.playing, j >= 16);
        if j >= 16 {
            result[j - 16] = (60. + 12. * pitch).round() as u8;
        }
    }
    result
}
fn nama(angle: f32, words: Phrase) -> Phrase {
    let p = NamagiriParams {
        radius: 0.964,
        angle_turns: angle,
        depth: 16,
        root_midi: 45,
        span_semi: 24,
        thresh: 0.,
        ..Default::default()
    };
    let mut n = NamagiriNode::default();
    words.map(|w| {
        let o = n.step(
            p,
            Some(BusSignal::clocked(w, true)),
            ClockSource::ClockJack,
            8.,
            SR,
            Some(0.),
            0.,
        );
        assert_eq!(o.step_1based, w % 16 + 1);
        (60. + 12. * o.v_oct).round() as u8
    })
}
fn main() -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut y = Yarrow::default();
    y.step(42, 0, false, 0., 0.);
    y.step(42, 0, false, 10., 0.);
    let a = 0.377;
    let seed = nama(a, std::array::from_fn(|j| j as u8));
    for (table, offset) in [
        (4, 0),
        (0, 0),
        (1, 0),
        (2, 0),
        (3, 0),
        (0, 11),
        (1, 11),
        (2, 11),
        (3, 11),
    ] {
        let mut tower = Watchtower::default();
        let mut notes = seed;
        let mut seen = HashMap::new();
        let mut osc = Kamea::default();
        let mut repeat = None;
        let count = if (table, offset) == (3, 11) { 40 } else { 6 };
        for g in 0..4096 {
            // Check the live bounded-memory implementation against explicit ByteBus addressing.
            if table != 4 {
                let live = seed.map(|n| {
                    tower.step(table, offset, 0., 0., 0.);
                    tower.step(table, offset, (n as f32 - 60.) / 12., 10., 0.);
                    (tower.pitch * 12. + 60.).round() as u8
                });
                assert_eq!(live, notes);
            }
            if g < count {
                eprintln!("{table} {offset} {g} {notes:?}");
                for (j, n) in notes.iter().enumerate() {
                    let tone = Tone {
                        order: 4,
                        columns: false,
                        pitch: (*n as f32 - 60.) / 12.,
                        present: y.present,
                        future: y.future,
                        scan: 0.18,
                        offset: 0.,
                        morph: 0.22,
                    };
                    for k in 0..STEP {
                        let t = k as f32 / SR;
                        let banks = osc.step(tone, SR);
                        let env = (1. - (-t * 470.).exp())
                            * (-t * 8.).exp()
                            * (1. - (t / 0.28125).powi(8)).max(0.);
                        for c in 0..2 {
                            let mut dry = 0.;
                            for (h, s) in banks.iter().enumerate() {
                                dry += s * if h % 2 == c { 1. } else { 0.67 };
                            }
                            let sample =
                                (dry * env * (if j % 4 == 0 { 1. } else { 0.81 }) * 0.52).tanh();
                            out.write_all(&sample.to_le_bytes())?;
                        }
                    }
                }
            }
            if repeat.is_none() {
                if let Some(first) = seen.insert(notes, g) {
                    repeat = Some((first, g - first));
                    eprintln!("cycle {table} {offset} {first} {}", g - first);
                }
            }
            if repeat.is_some() && g + 1 >= count {
                break;
            }
            let answer = dream(notes);
            let words = if table == 4 {
                answer
            } else {
                answer.map(|w| lookup(table, offset, w))
            };
            notes = nama(a, words);
        }
    }
    out.flush()
}
