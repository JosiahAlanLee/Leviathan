//! Clocked Watchtower lookup and phrase feedback. Grid provenance in docs/WATCHTOWER.md.
use crate::dream::Dream;
const TABLES: [[[u8; 12]; 13]; 4] = [
    [
        *b"RZILAFAYTLPA",
        *b"ARDZAIDPALAM",
        *b"CZONSAROYAVB",
        *b"TOITTZOPACOC",
        *b"SIGASOMRBZNH",
        *b"FMONDATDIARI",
        *b"OROIBAHAOZPI",
        *b"TNABRVIXGASD",
        *b"OIIITTPALOAI",
        *b"ABAMOOOACUCA",
        *b"NAOCOTTNPRNT",
        *b"OCANMAGOTROI",
        *b"SHIALRAPMZOX",
    ],
    [
        *b"TAOADVPTDNIM",
        *b"AABCOOROMEBB",
        *b"TOGCONXMALGM",
        *b"NHODDIALEAOC",
        *b"PATAXIOVSPSN",
        *b"SAAIXAARVROI",
        *b"MPHARSLGAIOL",
        *b"MAMGLOINLIRX",
        *b"OLAADNGATAPA",
        *b"PALCOIDXPACN",
        *b"NDAZNZIVAASA",
        *b"IIDPONSDASPI",
        *b"XRINHTARNDIL",
    ],
    [
        *b"BOAZAROPHARA",
        *b"UNNAXOPSONDN",
        *b"AIGRANOOMAGG",
        *b"ORPMNINGBEAL",
        *b"RSONIZIRLEMV",
        *b"IZINRCZIAMHL",
        *b"MORDIALHCTGA",
        *b"OCANCHIASOMT",
        *b"ARBIZMIILPIZ",
        *b"OPANALAMSMAP",
        *b"DOLOPINIANBA",
        *b"RXPAOCSIZIXP",
        *b"AXTIRVASTRIM",
    ],
    [
        *b"DONPATDANVAA",
        *b"OLOAGEOOBAUA",
        *b"OPAMNOVGMDNM",
        *b"APLSTEDECAOP",
        *b"SCMIOONAMLOX",
        *b"VARSGDLBRIAP",
        *b"OIPTEAAPDOCE",
        *b"PSUACNRZIRZA",
        *b"SIODAOINRZFM",
        *b"DALTTDNADIRE",
        *b"DIXOMONSIOSP",
        *b"OODPZIAPANLI",
        *b"RGOANNPACRAR",
    ],
];
/// Air, Water, Earth, Fire. Zero-based Latin ordinal, row-major.
pub fn lookup(table: u8, offset: u8, word: u8) -> u8 {
    let cell = (word as usize + offset as usize) % 156;
    TABLES[(table & 3) as usize][cell / 12][cell % 12] - b'A'
}
#[derive(Clone, Copy, Default)]
pub struct Watchtower {
    seed: [u8; 16],
    voices: [Dream; 2],
    write: usize,
    pos: usize,
    filled: bool,
    high: [bool; 2],
    pub pitch: f32,
    pub address: u8,
    pub start: bool,
}
pub(crate) enum Tick {
    Held,
    Reset,
    Advance,
}
impl Watchtower {
    pub fn clock_high(&self) -> bool {
        self.high[0]
    }
    fn tick(voice: &mut Dream, v: f32) -> f32 {
        voice.step(0., [0.; 4], true);
        voice.step(v, [10., 0., 0., 0.], true)
    }
    pub fn step(&mut self, table: u8, offset: u8, v: f32, clock: f32, reset: f32) {
        self.step_mapped(v, clock, reset, |word| lookup(table, offset, word));
    }
    /// Common clock and double buffer for Watchtower and the sigil reader.
    pub(crate) fn step_mapped(
        &mut self,
        v: f32,
        clock: f32,
        reset: f32,
        map: impl FnOnce(u8) -> u8,
    ) -> Tick {
        let mut edge = [false; 2];
        for (i, g) in [clock, reset].into_iter().enumerate() {
            let was = self.high[i];
            self.high[i] = g.is_finite() && (g >= 1. || (was && g > 0.1));
            edge[i] = self.high[i] && !was;
        }
        self.start = false;
        if edge[1] {
            *self = Self {
                high: self.high,
                ..Default::default()
            };
            return Tick::Reset;
        }
        if !edge[0] {
            return Tick::Held;
        }
        self.start = self.pos == 0;
        // Alternate memories so the answer is read while the new source is written.
        let note = if self.filled {
            let answer = Self::tick(&mut self.voices[1 - self.write], 0.);
            let word = (answer * 12. + 60.5) as u8;
            self.address = map(word);
            self.seed[(self.address & 15) as usize]
        } else {
            let x = if v.is_finite() {
                v.clamp(-5., 5.) * 12.
            } else {
                0.
            };
            let note = ((x + if x < 0. { -0.5 } else { 0.5 }) as i8 + 60) as u8;
            self.seed[self.pos] = note;
            self.address = self.pos as u8;
            note
        };
        self.pitch = Self::tick(&mut self.voices[self.write], (note as f32 - 60.) / 12.);
        self.pos = (self.pos + 1) % 16;
        if self.pos == 0 {
            self.filled = true;
            self.write = 1 - self.write;
            self.voices[self.write] = Dream::default();
        }
        Tick::Advance
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn all_words() {
        for (t, expected) in [2676755813u32, 979535057, 1936493899, 1055623693]
            .into_iter()
            .enumerate()
        {
            let mut h = 2166136261u32;
            for w in 0..=255u8 {
                let n = lookup(t as u8, 0, w);
                assert!(n < 26);
                h = (h ^ n as u32).wrapping_mul(16777619);
                assert_eq!(
                    lookup(t as u8, 155, w),
                    lookup(t as u8, 0, ((w as usize + 155) % 156) as u8)
                );
            }
            assert_eq!(h, expected);
        }
    }
    #[test]
    fn schmitt_clock_holds_between_thresholds() {
        let mut tower = Watchtower::default();
        for v in [10., 0.4, 1.] {
            tower.step(0, 0, 0., v, 0.);
            assert!(tower.clock_high());
            assert_eq!(tower.pos, 1);
        }
        tower.step(0, 0, 0., f32::INFINITY, 0.);
        assert!(!tower.clock_high());
    }
    #[test]
    fn capture_hold_replay() {
        let mut w = Watchtower::default();
        for j in 0..32 {
            w.step(0, 0, 0., 0., 0.);
            w.step(0, 0, (j % 4) as f32 / 12., 10., 0.);
            assert_eq!(w.start, j % 16 == 0);
            let pitch = w.pitch;
            w.step(0, 0, -2., 10., 0.);
            assert_eq!(w.pitch, pitch);
            assert!(!w.start);
            if j >= 16 {
                assert_eq!(w.pitch, (w.address % 4) as f32 / 12.);
            }
        }
        w.step(0, 0, 0., 10., 10.);
        assert!(!w.filled);
        assert_eq!(w.pitch, 0.);
    }
}
