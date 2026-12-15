// SPDX-License-Identifier: BSD-3-Clause
//! Offline stereo performance. stdout is interleaved 48 kHz f32le.
use leviathan_dsp::{
    bytebus_lab::{ClockSource, NamagiriNode, NamagiriParams},
    oracle::{Kamea, Tone, Yarrow},
};
use std::io::{self, Write};
fn main() -> io::Result<()> {
    let mut dest = io::BufWriter::new(io::stdout().lock());
    const SR: f32 = 48000.;
    const STEP: usize = 5625; // 128 BPM
    let mut nama = NamagiriNode::default();
    let mut y = Yarrow::default();
    let mut lead = Kamea::default();
    let mut bass = Kamea::default();
    let mut echo = vec![[0f32; 2]; STEP * 5];
    let mut low = [0f32; 2];
    let mut tail = [0f32; 2];
    let mut cycles = 0;
    for i in 0..STEP * 16 * 34 {
        let step = i / STEP;
        let bar = step / 16;
        let beat = step % 16;
        let t = (i % STEP) as f32 / SR;
        let section = (bar / 4).min(7);
        let angle = [0.37, 0.37, 0.43, 0.31, 0.475, 0.38, 0.43, 0.37][section];
        let root = [33, 33, 29, 31, 33, 26, 31, 33][section];
        let params = NamagiriParams {
            radius: if section == 0 { 0.88 } else { 0.958 },
            angle_turns: angle,
            depth: 16,
            root_midi: root,
            span_semi: 19,
            thresh: 0.,
            settle_v: 0.12,
        };
        let clock = if i > 0 && i % STEP == 0 { 10. } else { 0. };
        let no = nama.step(
            params,
            None,
            ClockSource::ClockJack,
            6.,
            SR,
            Some(clock),
            0.,
        );
        if no.eoc {
            cycles += 1;
        }
        y.step(
            42,
            if (4..6).contains(&section) {
                1
            } else if section == 6 {
                2
            } else {
                0
            },
            false,
            if no.eoc { 10. } else { 0. },
            0.,
        );
        let morph = (1. - no.delta_v / 5.).clamp(0., 1.);
        let time = i as f32 / SR;
        let tone = Tone {
            order: [4, 4, 5, 5, 6, 7, 4, 4][section],
            columns: section == 3 || section == 6,
            scan: if section == 0 {
                0.
            } else {
                0.5 - 0.49 * (time * 0.81).cos()
            },
            offset: if section == 4 { 0.125 } else { 0. },
            present: y.present,
            future: y.future,
            pitch: no.v_oct,
            morph,
        };
        let banks = lead.step(tone, SR);
        let low_banks = bass.step(
            Tone {
                order: 3,
                pitch: (root as f32 - 72.) / 12.,
                scan: 0.,
                columns: false,
                offset: 0.,
                ..tone
            },
            SR,
        );
        let fade = if bar < 32 { 1. } else { 0. };
        let move_bit = y.change() >> (beat % 6) & 1;
        let flick = if move_bit != 0 { 1. } else { 0.35 };
        let env = (1. - (-t * 950.).exp()) * (-t * (22. + flick * 10.)).exp();
        let body = if bar < 4 {
            1.
        } else {
            0.12 + env * (0.65 + no.vel_v * 0.08 + flick * 0.7)
        };
        let pump = if (8..28).contains(&bar) {
            let tick = (i % (STEP * 4)) as f32 / SR;
            let drum = ((tick * 49. + 1.65 * (1. - (-tick * 45.).exp())) * std::f32::consts::TAU)
                .sin()
                * (-tick * 13.).exp()
                * 0.19;
            let low_env = if matches!(beat % 4, 0 | 3) { 1. } else { 0.18 };
            drum + low_banks.iter().sum::<f32>() * 0.32 * env * low_env
        } else {
            0.
        };
        let mut dry = [pump; 2];
        for (j, v) in banks.iter().enumerate() {
            let pan = if bar < 4 {
                0.
            } else {
                [-0.52, 0.36, 0.52, -0.36, 0.21, -0.21][j]
            };
            dry[0] += v * body * (1. - pan) / 3.;
            dry[1] += v * body * (1. + pan) / 3.;
        }
        let read = [
            echo[(i + 2 * STEP) % echo.len()][0],
            echo[i % echo.len()][1],
        ];
        let slot = i % echo.len();
        for ch in 0..2 {
            let signal = dry[ch] * fade;
            low[ch] += 0.29 * (read[1 - ch] - low[ch]);
            echo[slot][ch] = if bar < 4 { 0. } else { signal + 0.55 * low[ch] };
            let sample = signal + 0.46 * read[ch];
            tail[ch] += 0.0009 * (sample - tail[ch]);
            let out = ((sample - tail[ch]) * 1.45).tanh()
                * (time * 50.).min(1.)
                * ((63.75 - time) * 0.7).clamp(0., 1.);
            assert!(out.is_finite());
            dest.write_all(&out.to_le_bytes())?;
        }
    }
    assert_eq!(cycles, 33);
    dest.flush()
}
