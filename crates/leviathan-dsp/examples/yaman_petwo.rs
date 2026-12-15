//! Stereo 48 kHz f32le. 20 generations each of CZNS, XCZ, TOTT and ATO.
use leviathan_dsp::{
    bytebus_lab::{BusSignal, ClockSource, NamagiriNode, NamagiriParams},
    dream::Dream,
    oracle::{Kamea, Tone, Yarrow},
    sigil::{Reader, NAMES},
};
use std::{
    collections::HashMap,
    io::{self, Write},
};
const SR: f32 = 48000.;
fn frame(n: usize) -> usize {
    ((n as u64 * 14400000 + 666) / 1333) as usize
}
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
#[test]
fn eighths_land_on_the_sample_clock() {
    assert_eq!(frame(768), 8296474);
    assert_eq!(frame(384) * 2, frame(768));
    assert!((0..768).all(|i| (10802..=10803).contains(&(frame(i + 1) - frame(i)))));
}
fn main() -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut y = Yarrow::default();
    y.step(42, 0, false, 0., 0.);
    y.step(42, 0, false, 10., 0.);
    let a = 0.377;
    let seed = nama(a, std::array::from_fn(|j| j as u8));
    for (index, name) in NAMES.iter().take(4).enumerate() {
        let mut reader = Reader::default();
        let mut notes = seed;
        let mut seen = HashMap::new();
        let mut osc = Kamea::default();
        let mut step = 0usize;
        let skip = [4, 4, 49, 129][index];
        let mut repeat = None;
        let mut last = 0f32;
        for g in 0..4096usize {
            // Verify the grid walk against literal names and real Namagiri bus addressing.
            let live = seed.map(|n| {
                reader.step(index as u8, false, 0., 0., 0., 0);
                reader.step(index as u8, false, (n as f32 - 60.) / 12., 10., 0., 0);
                (reader.tower.pitch * 12. + 60.).round() as u8
            });
            assert_eq!(live, notes);
            if g < 4 || (skip..skip + 16).contains(&g) {
                let cells: [[i8; 4]; 12] = [
                    [-1, 2, 4, 4],
                    [4, 6, 4, 2],
                    [7, 6, 4, 2],
                    [0, -1, 2, 0],
                    [4, 6, 9, 11],
                    [12, 11, 9, 7],
                    [6, 9, 11, 11],
                    [7, 2, -1, 2],
                    [-1, 2, 4, 2],
                    [4, 2, 0, -1],
                    [11, 9, 7, 6],
                    [4, 4, 2, 0],
                ];
                let mut melody = [0u8; 16];
                for b in 0..4 {
                    let chord = &notes[b * 4..b * 4 + 4];
                    let h = (chord[0] as usize
                        + 2 * chord[1] as usize
                        + 3 * chord[2] as usize
                        + 5 * chord[3] as usize
                        + index)
                        % 4;
                    let mut id = match b {
                        0 => [0, 8, 4, 0][h],
                        1 => [1, 6, 4, 7][h],
                        2 => [5, 10, 2, 7][h],
                        _ => [3, 11, 9, 0][h],
                    };
                    if g == 0 && index % 2 == 0 {
                        id = [8, 4, 2, 3][b];
                    }
                    if g == skip + 15 && b == 3 {
                        id = 11;
                    }
                    for k in 0..4 {
                        melody[4 * b + k] =
                            ((if index % 2 == 0 { 45 } else { 57 }) + cells[id][k] as i16) as u8;
                    }
                }
                eprintln!("{name} {g} {melody:?} {notes:?}");
                for (j, n) in melody.iter().enumerate() {
                    let target = *n as f32;
                    let distance = target - last;
                    let glide = if distance.abs() <= 5.
                        && distance != 0.
                        && (j % 4 == 1 || j % 4 == 2 || *n % 12 == 1)
                    {
                        0.065
                    } else {
                        0.0015
                    };
                    if last == 0. {
                        last = target;
                    }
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
                    let frames = frame(step + 1) - frame(step);
                    step += 1;
                    for k in 0..frames {
                        let x = (k as f32 / (SR * glide * 3200. / 3999.)).min(1.);
                        let p = last + (target - last) * x * x * (3. - 2. * x);
                        let tone = Tone {
                            pitch: (p - 60.) / 12.,
                            ..tone
                        };
                        if k == frames - 1 {
                            last = target;
                        }
                        let banks = osc.step(tone, SR);
                        for c in 0..2 {
                            let mut dry = 0.;
                            for (h, s) in banks.iter().enumerate() {
                                dry += s * if h % 2 == c { 1. } else { 0.67 };
                            }
                            let sample = dry * 0.52;
                            out.write_all(&sample.to_le_bytes())?;
                        }
                    }
                }
            }

            if repeat.is_none() {
                if let Some(first) = seen.insert((notes, g * 16 % name.len()), g) {
                    repeat = Some((first, g - first));
                    eprintln!("cycle {name} {first} {}", g - first);
                }
            }
            if g >= skip + 15 && repeat.is_some() {
                break;
            }
            let answer = dream(notes);
            let words = std::array::from_fn(|j| {
                let phase = ((g + 1) * 16 + j) % name.len();
                answer[j].wrapping_add(name.as_bytes()[phase] - b'A')
            });
            notes = nama(a, words);
        }
    }
    out.flush()
}
