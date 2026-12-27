// SPDX-License-Identifier: BSD-3-Clause
use super::{amplitude_db, db_gain, flush_tail, spec, Frame};
use serde::Serialize;

const FACTOR: usize = 16;
const ZERO: Frame = [0.0; 2];

#[derive(Default)]
struct ShaperActivity {
    working: u64,
    minimum_gain: Option<f32>,
}

#[derive(Serialize)]
pub(super) struct ShaperStats {
    working_fraction: f64,
    peak_reduction_db: f32,
}

impl ShaperActivity {
    fn record(&mut self, reference: Frame, shaped: Frame) {
        // Ignore very low levels and report compression relative to the linear
        // reference, before dry/wet mixing and decimation.
        let ratio = reference
            .into_iter()
            .zip(shaped)
            .filter_map(|(dry, wet)| (dry.abs() > 1e-6).then(|| wet.abs() / dry.abs()))
            .fold(1.0_f32, f32::min);
        if ratio < 0.988_553_1 {
            // 0.1 dB of reduction
            self.working += 1;
        }
        self.minimum_gain = Some(self.minimum_gain.unwrap_or(1.0).min(ratio));
    }

    fn stats(&self, frames: u32) -> ShaperStats {
        ShaperStats {
            working_fraction: self.working as f64 / (f64::from(frames) * FACTOR as f64),
            peak_reduction_db: -amplitude_db(self.minimum_gain.unwrap_or(1.0)),
        }
    }
}

struct Saturator {
    drive: f32,
    bias: f32,
    origin: f32,
    compensation: f32,
    mix: f32,
    dc: Frame,
    dc_coefficient: f32,
}

impl Saturator {
    fn new(settings: spec::Saturation, rate: u32) -> Self {
        let drive = db_gain(settings.drive_db);
        let bias = settings.bias * 0.65;
        let origin = bias.tanh();
        let compensation = (drive * (1.0 - origin * origin)).recip();
        Self {
            drive,
            bias,
            origin,
            compensation,
            mix: settings.mix,
            dc: ZERO,
            dc_coefficient: 1.0
                - (-std::f32::consts::TAU * 5.0 / (rate as f32 * FACTOR as f32)).exp(),
        }
    }

    fn process(&mut self, frame: Frame, activity: Option<&mut ShaperActivity>) -> Frame {
        let wet =
            frame.map(|x| ((x * self.drive + self.bias).tanh() - self.origin) * self.compensation);
        if let Some(activity) = activity {
            activity.record(frame, wet);
        }
        std::array::from_fn(|ch| {
            let mut shaped = wet[ch];
            if self.bias != 0.0 {
                self.dc[ch] =
                    flush_tail(self.dc[ch] + self.dc_coefficient * (shaped - self.dc[ch]));
                shaped -= self.dc[ch];
            }
            frame[ch] * (1.0 - self.mix) + shaped * self.mix
        })
    }
}

struct SoftClipper {
    threshold: f32,
    softness: f32,
}

impl SoftClipper {
    fn process(&self, frame: Frame, activity: Option<&mut ShaperActivity>) -> Frame {
        let wet = frame.map(|sample| {
            let x = (sample / self.threshold).clamp(-1e10, 1e10);
            let round = x / (1.0 + x * x).sqrt();
            (x.tanh() * (1.0 - self.softness) + round * self.softness) * self.threshold
        });
        if let Some(activity) = activity {
            activity.record(frame, wet);
        }
        wet
    }
}

struct Shapers {
    saturation: Option<Saturator>,
    clipper: Option<SoftClipper>,
    saturator_activity: ShaperActivity,
    clipper_activity: ShaperActivity,
}

impl Shapers {
    fn process(&mut self, mut frame: Frame, measure: bool) -> Frame {
        if let Some(stage) = &mut self.saturation {
            frame = stage.process(frame, measure.then_some(&mut self.saturator_activity));
        }
        if let Some(stage) = &self.clipper {
            frame = stage.process(frame, measure.then_some(&mut self.clipper_activity));
        }
        frame
    }
}

struct History {
    frames: Vec<Frame>,
    head: usize,
    length: usize,
}

impl History {
    fn new(length: usize) -> Self {
        Self {
            frames: vec![ZERO; 2 * length],
            head: 0,
            length,
        }
    }

    fn push(&mut self, frame: Frame) -> &[Frame] {
        self.head = self.head.checked_sub(1).unwrap_or(self.length - 1);
        self.frames[self.head] = frame;
        self.frames[self.head + self.length] = frame;
        &self.frames[self.head..self.head + self.length]
    }
}

struct Halfband {
    odd_taps: Vec<f32>,
    from_center: usize,
    up: History,
    down_even: History,
    down_odd: History,
    last_odd: Frame,
}

impl Halfband {
    fn new(center: usize) -> Self {
        // Blackman-windowed half-band FIR. Even taps are zero except at the
        // center. Normalize the odd taps to 0.5 for unity gain at DC.
        let mut odd_taps: Vec<f32> = (1..2 * center)
            .step_by(2)
            .map(|i| {
                let offset = i as f64 - center as f64;
                let angle = std::f64::consts::PI * offset;
                let window = 0.42
                    + 0.5 * (angle / center as f64).cos()
                    + 0.08 * (2.0 * angle / center as f64).cos();
                ((0.5 * angle).sin() * window / angle) as f32
            })
            .collect();
        let scale = 0.5 / odd_taps.iter().sum::<f32>();
        for tap in &mut odd_taps {
            *tap *= scale;
        }
        Self {
            odd_taps,
            from_center: center / 2,
            up: History::new(center),
            down_even: History::new(center / 2 + 1),
            down_odd: History::new(center),
            last_odd: ZERO,
        }
    }

    fn convolve(taps: &[f32], frames: &[Frame]) -> Frame {
        let mut output = ZERO;
        for (&tap, &[l, r]) in taps.iter().zip(frames) {
            output[0] += l * tap;
            output[1] += r * tap;
        }
        output
    }

    fn up(&mut self, frame: Frame) -> [Frame; 2] {
        let history = self.up.push(frame);
        let odd = Self::convolve(&self.odd_taps, history);
        [history[self.from_center], odd.map(|x| 2.0 * x)]
    }

    fn down(&mut self, [even, odd]: [Frame; 2]) -> Frame {
        let even = self.down_even.push(even)[self.from_center];
        let history = self.down_odd.push(self.last_odd);
        self.last_odd = odd;
        let side = Self::convolve(&self.odd_taps, history);
        [0.5 * even[0] + side[0], 0.5 * even[1] + side[1]]
    }
}

fn oversample(
    filters: &mut [Halfband],
    input: Frame,
    shapers: &mut Shapers,
    measure: bool,
) -> Frame {
    if let Some((stage, faster)) = filters.split_first_mut() {
        let pair = stage
            .up(input)
            .map(|frame| oversample(faster, frame, shapers, measure));
        stage.down(pair)
    } else {
        shapers.process(input, measure)
    }
}

pub(super) struct Nonlinear {
    filters: Option<[Halfband; 4]>,
    shapers: Shapers,
}

impl Nonlinear {
    pub fn new(saturation: spec::Saturation, clipper: spec::Clipper, rate: u32) -> Self {
        let saturation =
            (saturation.enabled && saturation.mix > 0.0).then(|| Saturator::new(saturation, rate));
        let clipper = clipper.enabled.then(|| SoftClipper {
            threshold: db_gain(clipper.threshold_dbfs),
            softness: clipper.softness,
        });
        let filters = (saturation.is_some() || clipper.is_some())
            .then(|| [64, 32, 16, 16].map(Halfband::new));
        Self {
            filters,
            shapers: Shapers {
                saturation,
                clipper,
                saturator_activity: ShaperActivity::default(),
                clipper_activity: ShaperActivity::default(),
            },
        }
    }

    pub fn delay(&self) -> usize {
        // Round-trip latency: 2 * (64/2 + 32/4 + 16/8 + 16/16).
        if self.filters.is_some() {
            86
        } else {
            0
        }
    }

    pub fn process(&mut self, frame: Frame, measure: bool) -> Frame {
        match &mut self.filters {
            Some(filters) => oversample(filters, frame, &mut self.shapers, measure),
            None => frame,
        }
    }

    pub fn stats(&self, frames: u32) -> (ShaperStats, ShaperStats) {
        (
            self.shapers.saturator_activity.stats(frames),
            self.shapers.clipper_activity.stats(frames),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn biased_saturation_flushes_dc_filter_tails() {
        let mut saturator = Saturator::new(
            spec::Saturation {
                enabled: true,
                bias: 0.5,
                ..Default::default()
            },
            48_000,
        );
        let tiny = f32::from_bits(17);
        saturator.dc = [tiny, -tiny];
        assert_eq!(saturator.process([0.0; 2], None), [0.0; 2]);
        assert_eq!(saturator.dc, [0.0; 2]);
    }
}
