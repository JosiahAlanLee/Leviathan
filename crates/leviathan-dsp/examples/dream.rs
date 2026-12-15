//! Print the actual clocked pitches to stderr. Stereo 48 kHz f32le on stdout.
use leviathan_dsp::{
    bytebus_lab::{ClockSource, NamagiriNode, NamagiriParams},
    dream::Dream,
    oracle::{Kamea, Tone, Yarrow},
};
use std::io::{self, Write};
fn main() -> io::Result<()> {
    let mut out = io::BufWriter::new(io::stdout().lock());
    let mut dream = Dream::default();
    let mut osc = Kamea::default();
    let mut y = Yarrow::default();
    let mut n = NamagiriNode::default();
    const STEP: usize = 13500;
    const SR: f32 = 48000.;
    let mut echo = vec![[0f32; 2]; 5 * STEP / 2];
    let mut lp = [0.; 2];
    for (pair, angle) in [0.377, 0.433, 0.377, 0.469, 0.391, 0.433, 0.287, 0.377]
        .into_iter()
        .enumerate()
    {
        let p = NamagiriParams {
            radius: 0.964,
            angle_turns: angle,
            depth: 16,
            root_midi: 45,
            span_semi: 24,
            thresh: 0.,
            ..Default::default()
        };
        y.step(42, 0, false, 0., 0.);
        y.step(42, 0, false, 10., 0.);
        for j in 0..32 {
            n.step(p, None, ClockSource::ClockJack, 8., SR, Some(0.), 0.);
            let no = n.step(
                p,
                None,
                ClockSource::ClockJack,
                8.,
                SR,
                Some(10.),
                if j == 0 { 10. } else { 0. },
            );
            dream.step(0., [0.; 4], true);
            let pitch = dream.step(no.v_oct, [10., 0., 0., 0.], true);
            assert_eq!(dream.playing, j >= 16);
            eprint!("{} ", (60. + 12. * pitch).round() as i32);
            if j % 16 == 15 {
                eprintln!();
            }
            let tone = Tone {
                order: 4,
                columns: false,
                pitch,
                present: y.present,
                future: y.future,
                scan: 0.18,
                offset: 0.,
                morph: 0.22,
            };
            for k in 0..STEP {
                let t = k as f32 / SR;
                let i = (pair * 32 + j) * STEP + k;
                let banks = osc.step(tone, SR);
                let env = (1. - (-t * 470.).exp())
                    * (-t * 8.).exp()
                    * (1. - (t / 0.28125).powi(8)).max(0.);
                let a = env * if j % 4 == 0 { 1. } else { 0.81 };
                let read = [echo[(i + STEP) % echo.len()][0], echo[i % echo.len()][1]];
                let slot = i % echo.len();
                for c in 0..2 {
                    let mut dry = 0.;
                    for (h, s) in banks.iter().enumerate() {
                        dry += s * (if h % 2 == c { 1. } else { 0.67 });
                    }
                    dry *= a * 0.52;
                    lp[c] += 0.31 * (read[1 - c] - lp[c]);
                    echo[slot][c] = if pair < 2 { 0. } else { dry + 0.57 * lp[c] };
                    let sample = (dry + 0.45 * read[c]).tanh();
                    out.write_all(&sample.to_le_bytes())?;
                }
            }
        }
    }
    out.flush()
}
