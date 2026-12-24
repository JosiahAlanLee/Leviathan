//! Stored on all platforms, including machines without the Linux audio bridge.
use leviathan_core::NUM_LANES;
use std::io;
#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Snapshot {
    pub(crate) active: bool,
    pub(crate) lane: String,
    pub(crate) double: bool,
    pub(crate) replace: bool,
    pub(crate) color: f32,
    pub(crate) decay: f32,
    pub(crate) air: f32,
    pub(crate) gain: f32,
    pub(crate) depth: f32,
    pub(crate) rate: f32,
    pub(crate) def: String,
    #[serde(default)]
    pub(crate) play_motion: bool,
    // Beat, colour, decay, spread, gain, LFO depth and frequency.
    #[serde(default)]
    pub(crate) motion: Vec<[f64; 7]>,
}
pub(crate) fn bad(s: impl Into<String>) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, s.into())
}
impl Snapshot {
    pub(crate) fn mask(&self) -> io::Result<u8> {
        let mut previous = -1.;
        for &[beat, color, decay, air, gain, depth, rate] in &self.motion {
            if !beat.is_finite()
                || beat < 0.
                || beat <= previous
                || [color, decay, air, depth]
                    .iter()
                    .any(|v| !(0.0..=100.).contains(v))
                || !(0.0..=12.).contains(&gain)
                || !(0.0..=4.).contains(&rate)
            {
                return Err(bad("Invalid Canvas automation point"));
            }
            previous = beat;
        }
        let lane = self
            .lane
            .parse::<u8>()
            .map_err(|_| bad("Invalid SC lane"))?;
        if (self.active && !(1..=NUM_LANES as u8).contains(&lane))
            || self.def.is_empty()
            || !self
                .def
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_')
            || [self.color, self.decay, self.air, self.depth]
                .iter()
                .any(|v| !(0.0..=100.).contains(v))
            || !(0.0..=12.).contains(&self.gain)
            || !(0.0..=4.).contains(&self.rate)
        {
            return Err(bad("Invalid SuperCollider export snapshot"));
        }
        if !self.active {
            return Ok(0);
        }
        Ok((1 << (lane - 1)) | if self.double { 64 } else { 0 })
    }
}
