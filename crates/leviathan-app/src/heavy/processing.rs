// SPDX-License-Identifier: BSD-3-Clause
//! Native mixer processing expressed with Heavy-compatible signal objects.
//!
//! Oversampling is expanded into polyphase streams at the host sample rate:
//! Heavy ignores Pd's block~ resampling settings. Each stream has explicit
//! one-sample delays, so the generated graph does not need a faster scheduler.

use super::{NodeId, PdPatch};
use leviathan_dsp::drive::{Mode, Oversampling, Params, HALF_BAND_ODD};
use leviathan_dsp::eq::{EqCoefficients, EqSettings};

struct Graph<'a> {
    patch: &'a mut PdPatch,
    x: i32,
    y: i32,
    count: usize,
}

impl<'a> Graph<'a> {
    fn new(patch: &'a mut PdPatch, x: i32, y: i32) -> Self {
        Self {
            patch,
            x,
            y,
            count: 0,
        }
    }

    fn object(&mut self, spec: &str) -> NodeId {
        let node = self.patch.obj(
            self.x + (self.count % 6) as i32 * 160,
            self.y + (self.count / 6) as i32 * 30,
            spec,
        );
        self.count += 1;
        node
    }

    fn unary(&mut self, input: NodeId, spec: &str) -> NodeId {
        let node = self.object(spec);
        self.patch.connect(input, 0, node, 0);
        node
    }

    fn binary(&mut self, left: NodeId, right: NodeId, spec: &str) -> NodeId {
        let node = self.unary(left, spec);
        self.patch.connect(right, 0, node, 1);
        if spec == "*~" {
            self.round_product(node)
        } else {
            node
        }
    }

    fn scale(&mut self, input: NodeId, amount: f32) -> NodeId {
        if amount == 0.0 {
            // hvcc 0.17.3 can remove a live sum's output when its other input
            // is an input-derived *~ 0. A literal signal preserves that sum.
            self.object("sig~ 0")
        } else if amount == 1.0 {
            input
        } else {
            let product = self.unary(input, &format!("*~ {amount:.9e}"));
            self.round_product(product)
        }
    }

    fn round_product(&mut self, input: NodeId) -> NodeId {
        // Identity for every finite f32. This prevents Heavy's graph optimizer
        // from replacing multiply/add pairs with explicit fmaf(), which would
        // change the native processor's separately rounded state updates.
        self.unary(input, "clip~ -3.402823466e38 3.402823466e38")
    }

    fn delay_bank(&mut self, input: NodeId, length: usize) -> Vec<NodeId> {
        let mut taps = Vec::with_capacity(length + 1);
        taps.push(input);
        if length > 0 {
            // rzero_rev~ computes x[n-1] - a*x[n]. Heavy requires a signal
            // coefficient; its creation argument/control inlet is ignored.
            let zero = self.object("sig~ 0");
            for _ in 0..length {
                let delayed = self.binary(*taps.last().unwrap(), zero, "rzero_rev~");
                taps.push(delayed);
            }
        }
        taps
    }

    fn state(&mut self, purpose: &str, rate: f32) -> (NodeId, String) {
        let name = self.patch.state_name(purpose);
        let milliseconds = 1.25 * 1000.0 / rate;
        let previous = self.object(&format!("delread~ {name} {milliseconds:.9e}"));
        (previous, name)
    }

    fn write_state(&mut self, value: NodeId, name: &str) {
        self.unary(value, &format!("delwrite~ {name} 10"));
    }

    fn one_pole(&mut self, input: NodeId, step: f32, rate: f32) -> NodeId {
        let (previous, name) = self.state("drive_low", rate);
        let difference = self.binary(input, previous, "-~");
        let difference = self.scale(difference, step);
        let next = self.binary(previous, difference, "+~");
        self.write_state(next, &name);
        next
    }

    fn dc_block(&mut self, input: NodeId, pole: f32, rate: f32) -> NodeId {
        let previous_input = self.delay_bank(input, 1)[1];
        let (previous_output, name) = self.state("drive_dc", rate);
        let difference = self.binary(input, previous_input, "-~");
        let feedback = self.scale(previous_output, pole);
        let next = self.binary(difference, feedback, "+~");
        self.write_state(next, &name);
        next
    }

    fn soft(&mut self, input: NodeId) -> NodeId {
        let square = self.binary(input, input, "*~");
        let positive = self.unary(square, "+~ 1");
        let root = self.portable_sqrt(positive);
        self.binary(input, root, "/~")
    }

    fn portable_sqrt(&mut self, input: NodeId) -> NodeId {
        // The native shaper retains a four-iteration Newton estimate, which
        // can differ from hardware sqrt by one ULP. Starting just above the
        // hardware root reaches the same rounded fixed point for positive
        // normal inputs without requiring bit-casts in the signal graph.
        let hardware = self.unary(input, "sqrt~");
        let mut root = self.scale(hardware, 1.000_000_2);
        for _ in 0..4 {
            let quotient = self.binary(input, root, "/~");
            let sum = self.binary(root, quotient, "+~");
            root = self.scale(sum, 0.5);
        }
        root
    }

    fn shape(&mut self, input: NodeId, params: Params, gain: f32) -> NodeId {
        let input = self.scale(input, gain);
        match params.mode {
            Mode::Tape => {
                let scaled = self.scale(input, 0.8);
                let soft = self.soft(scaled);
                self.scale(soft, 1.25)
            }
            Mode::Tube => {
                let (bias, offset) = params.tube_bias();
                let biased = self.unary(input, &format!("+~ {bias:.9e}"));
                let soft = self.soft(biased);
                self.unary(soft, &format!("-~ {offset:.9e}"))
            }
            Mode::Diode => {
                let magnitude = self.unary(input, "abs~");
                let excess = self.unary(magnitude, "-~ 0.75");
                let doubled = self.scale(excess, 2.0);
                let knee = self.unary(doubled, "clip~ 0 1");
                let negative = self.scale(knee, -1.0);
                let complement = self.unary(negative, "+~ 2");
                let curve = self.binary(knee, complement, "*~");
                let curve = self.scale(curve, 0.25);
                let base = self.unary(magnitude, "min~ 0.75");
                let shaped = self.binary(base, curve, "+~");
                let nonzero = self.unary(magnitude, "max~ 1e-20");
                let sign = self.binary(input, nonzero, "/~");
                self.binary(sign, shaped, "*~")
            }
            Mode::Fold => {
                let shifted = self.unary(input, "+~ 1");
                let turns = self.scale(shifted, 0.25);
                let wrapped = self.unary(turns, "wrap~");
                let centred = self.unary(wrapped, "-~ 0.5");
                let distance = self.unary(centred, "abs~");
                let inverted = self.scale(distance, -4.0);
                self.unary(inverted, "+~ 1")
            }
            Mode::Crush => unreachable!("Crush uses its own quantizer and sample clock"),
        }
    }

    fn oversampled(&mut self, input: NodeId, params: Params, gain: f32) -> (NodeId, NodeId) {
        let factor = match params.oversampling {
            Oversampling::X1 => return (self.shape(input, params, gain), input),
            Oversampling::X2 => 2,
            Oversampling::X4 => 4,
        };
        let up = self.interpolate(&[input]);
        let up = if factor == 4 {
            self.interpolate(&up)
        } else {
            up
        };
        let shaped: Vec<_> = up
            .into_iter()
            .map(|sample| self.shape(sample, params, gain))
            .collect();
        let down = self.decimate(&shaped);
        let down = if factor == 4 {
            self.decimate(&down)
        } else {
            down
        };
        let latency = if factor == 4 { 24 } else { 16 };
        (down[0], self.delay_bank(input, latency)[latency])
    }

    fn half_band_sum(&mut self, history: &[Vec<NodeId>], phase: usize, up: bool) -> NodeId {
        let mut sum = None;
        for (index, weight) in HALF_BAND_ODD.into_iter().enumerate() {
            let first = history_at(history, phase, if up { 7 - index } else { 8 - index });
            let second = history_at(history, phase, if up { 8 + index } else { 9 + index });
            let pair = self.binary(first, second, "+~");
            let term = self.scale(pair, weight);
            sum = Some(match sum {
                Some(sum) => self.binary(sum, term, "+~"),
                None => term,
            });
        }
        sum.unwrap()
    }

    fn interpolate(&mut self, input: &[NodeId]) -> Vec<NodeId> {
        let phases = input.len();
        let history: Vec<_> = input
            .iter()
            .map(|&sample| self.delay_bank(sample, 16_usize.div_ceil(phases)))
            .collect();
        let mut output = Vec::with_capacity(phases * 2);
        for phase in 0..phases {
            output.push(history_at(&history, phase, 8));
            let odd = self.half_band_sum(&history, phase, true);
            output.push(self.scale(odd, 2.0));
        }
        output
    }

    fn decimate(&mut self, input: &[NodeId]) -> Vec<NodeId> {
        let phases = input.len() / 2;
        let even: Vec<_> = input
            .chunks_exact(2)
            .map(|pair| self.delay_bank(pair[0], 8_usize.div_ceil(phases)))
            .collect();
        let odd: Vec<_> = input
            .chunks_exact(2)
            .map(|pair| self.delay_bank(pair[1], 16_usize.div_ceil(phases)))
            .collect();
        (0..phases)
            .map(|phase| {
                let low = self.half_band_sum(&odd, phase, false);
                let centre = history_at(&even, phase, 8);
                let centre = self.scale(centre, 0.5);
                self.binary(low, centre, "+~")
            })
            .collect()
    }

    fn crush(&mut self, input: [NodeId; 2], params: Params, rate: f32) -> [NodeId; 2] {
        let (steps, period) = params.crush_resolution();
        let clock = if period > 1 {
            let clock = self.object(&format!("phasor~ {:.9e}", rate / period as f32));
            let load = self.object("loadbang");
            let phase = self
                .patch
                .msg(self.x, self.y, &format!("{:.9e}", 0.5 / period as f32));
            // A free-running fixed-point phasor eventually drifts by a sample
            // for non-power-of-two periods. Re-anchor after an integer number
            // of cycles; Heavy schedules these control events in sample units.
            // The quarter-sample margin survives float conversion before the
            // compiler runtime truncates milliseconds to whole samples.
            let interval_ms = (period as f32 * 256.0 + 0.25) * 1000.0 / rate;
            let anchor = self.object(&format!("metro {interval_ms:.9e}"));
            self.patch.connect(load, 0, anchor, 0);
            self.patch.connect(anchor, 0, phase, 0);
            self.patch.connect(phase, 0, clock, 1);
            // Heavy's samphold~ does not implement Pd's reset message. A
            // single negative initial clock sample captures frame zero before
            // the first phasor wrap, matching the native integer hold counter.
            let one = self.object("sig~ 1");
            let first_sample = self.binary(one, one, "rzero~");
            Some(self.binary(clock, first_sample, "-~"))
        } else {
            None
        };
        input.map(|input| {
            let clipped = self.unary(input, "clip~ -1 1");
            let scaled = self.scale(clipped, steps);
            let nearest = self.unary(scaled, "+~ 0.5");
            let fraction = self.unary(nearest, "wrap~");
            let integral = self.binary(nearest, fraction, "-~");
            let quantized = self.scale(integral, 1.0 / steps);
            if let Some(clock) = clock {
                self.binary(quantized, clock, "samphold~")
            } else {
                quantized
            }
        })
    }

    fn stereo_power(&mut self, input: [NodeId; 2], step: f32, rate: f32) -> NodeId {
        let left = self.binary(input[0], input[0], "*~");
        let right = self.binary(input[1], input[1], "*~");
        let sum = self.binary(left, right, "+~");
        self.one_pole(sum, step, rate)
    }

    fn eq_section(&mut self, input: NodeId, section: EqCoefficients, rate: f32) -> NodeId {
        // Heavy's biquad~ uses direct form I, while the native EQ uses
        // transposed direct form II. At low frequencies their float rounding
        // differs enough to fail a sample comparison. Preserve the
        // native state equations with explicit one-sample read/write buffers.
        // A feedback loop wired through rzero_rev~ is not supported by Heavy's
        // signal scheduler, even though the compiler accepts that graph.
        let (z1, first_name) = self.state("eq_z1", rate);
        let (z2, second_name) = self.state("eq_z2", rate);
        let current = self.scale(input, section.b[0]);
        let output = self.binary(current, z1, "+~");

        let first_input = self.scale(input, section.b[1]);
        let first_feedback = self.scale(output, section.a[0]);
        let first = self.binary(first_input, first_feedback, "-~");
        let first = self.binary(first, z2, "+~");
        self.write_state(first, &first_name);

        let second_input = self.scale(input, section.b[2]);
        let second_feedback = self.scale(output, section.a[1]);
        let second = self.binary(second_input, second_feedback, "-~");
        self.write_state(second, &second_name);
        output
    }
}

/// A virtual high-rate history lookup in deinterleaved host-rate streams.
fn history_at(history: &[Vec<NodeId>], phase: usize, back: usize) -> NodeId {
    let phases = history.len();
    let stream = (phase + phases - back % phases) % phases;
    let previous = (back + phases - 1 - phase) / phases;
    history[stream][previous]
}

pub(super) fn build_eq(
    patch: &mut PdPatch,
    x: i32,
    y: i32,
    input: [NodeId; 2],
    settings: EqSettings,
    rate: f32,
) -> [NodeId; 2] {
    let sections = settings.coefficients(rate);
    if sections.iter().all(Option::is_none) {
        return input;
    }
    processing_subpatch(patch, x, y, "mixer_eq", input, |patch, mut input| {
        let mut graph = Graph::new(patch, 20, 80);
        for section in sections.into_iter().flatten() {
            input = input.map(|input| graph.eq_section(input, section, rate));
        }
        input
    })
}

pub(super) fn build_drive(
    patch: &mut PdPatch,
    x: i32,
    y: i32,
    input: [NodeId; 2],
    params: Params,
    rate: f32,
) -> [NodeId; 2] {
    if params.mix == 0.0 {
        return input;
    }
    processing_subpatch(patch, x, y, "mixer_drive", input, |patch, input| {
        build_drive_inner(patch, input, params, rate)
    })
}

fn processing_subpatch(
    patch: &mut PdPatch,
    x: i32,
    y: i32,
    name: &str,
    input: [NodeId; 2],
    build: impl FnOnce(&mut PdPatch, [NodeId; 2]) -> [NodeId; 2],
) -> [NodeId; 2] {
    let mut child = patch.child();
    child.obj(360, 20, "block~ 1");
    let signals = [child.obj(20, 20, "inlet~"), child.obj(160, 20, "inlet~")];
    let output = build(&mut child, signals);
    for (channel, signal) in output.into_iter().enumerate() {
        let outlet = child.obj(20 + channel as i32 * 140, 1100, "outlet~");
        child.connect(signal, 0, outlet, 0);
    }
    let processor = patch.subpatch(x, y, name, child);
    std::array::from_fn(|channel| {
        patch.connect(input[channel], 0, processor, channel);
        let output = patch.obj(x + channel as i32 * 140, y + 30, "+~ 0");
        patch.connect(processor, channel, output, 0);
        output
    })
}

fn build_drive_inner(
    patch: &mut PdPatch,
    input: [NodeId; 2],
    params: Params,
    rate: f32,
) -> [NodeId; 2] {
    let coefficients = params.coefficients(rate);
    let mut graph = Graph::new(patch, 20, 80);
    let (mut wet, dry) = if params.mode == Mode::Crush {
        (graph.crush(input, params, rate), input)
    } else {
        let pairs = input.map(|input| graph.oversampled(input, params, coefficients.gain));
        ([pairs[0].0, pairs[1].0], [pairs[0].1, pairs[1].1])
    };
    if params.mode == Mode::Tube {
        wet = wet.map(|input| graph.dc_block(input, coefficients.dc_pole, rate));
    }
    if params.tone < 1.0 {
        wet = wet.map(|input| graph.one_pole(input, coefficients.tone, rate));
    }
    let makeup = if params.auto_gain {
        let input_power = graph.stereo_power(dry, coefficients.power_step, rate);
        let wet_power = graph.stereo_power(wet, coefficients.power_step, rate);
        let input_power = graph.unary(input_power, "+~ 1e-12");
        let wet_power = graph.unary(wet_power, "+~ 1e-12");
        let ratio = graph.binary(input_power, wet_power, "/~");
        let root = graph.portable_sqrt(ratio);
        let bounded = graph.unary(root, "clip~ 0.025 4");
        Some(graph.scale(bounded, coefficients.trim))
    } else {
        None
    };
    std::array::from_fn(|channel| {
        let scaled = match makeup {
            Some(makeup) => graph.binary(wet[channel], makeup, "*~"),
            None => graph.scale(wet[channel], coefficients.trim),
        };
        let difference = graph.binary(scaled, dry[channel], "-~");
        let mixed = graph.scale(difference, params.mix);
        graph.binary(dry[channel], mixed, "+~")
    })
}
