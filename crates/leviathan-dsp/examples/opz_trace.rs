//! Native stereo trace runner used by tools/check_ym2414_parity.py.
use std::io::{self, BufRead, Write};
use leviathan_dsp::ym2414::{Ym2414Core,FixedFrequencyScale};

fn reference_chip() -> Ym2414Core {
    let mut chip=Ym2414Core::new();
    chip.set_fixed_frequency_scale(FixedFrequencyScale::PinnedYmfm);
    chip
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut chip = reference_chip();
    let mut out = io::BufWriter::new(io::stdout().lock());
    for line in io::stdin().lock().lines() {
        let line = line?;
        let mut fields = line.split_whitespace();
        match fields.next() {
            Some("W") => {
                let reg: u8 = fields.next().ok_or("missing register")?.parse()?;
                let data: u8 = fields.next().ok_or("missing data")?.parse()?;
                chip.write_reg(reg, data);
            }
            Some("S") => {
                let count: usize = fields.next().ok_or("missing count")?.parse()?;
                for _ in 0..count {
                    let [l, r] = chip.generate_sample();
                    writeln!(out, "{l} {r}")?;
                }
            }
            Some("R") => chip = reference_chip(),
            None => continue,
            _ => return Err("invalid trace command".into()),
        }
        if fields.next().is_some() { return Err("extra trace field".into()); }
    }
    out.flush()?;
    Ok(())
}
