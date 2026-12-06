// SPDX-License-Identifier: BSD-3-Clause
//! Heavy graphs for the native floating-point BEND tank and echo path.
//!
//! Coefficients, delay geometry and processing order follow leviathan-dsp.
//! The exported host contract is 48 kHz, HV_SIMD_NONE, with static authored
//! parameters. Differential tests render the generated C, including feedback.

use super::{NodeId, PdPatch};
use leviathan_dsp::{drive, echo, BenderParams};

fn unary(p: &mut PdPatch, input: NodeId, op: &str) -> NodeId {
    let output = p.obj(40, 40 + p.nodes.len() as i32 * 22, op);
    p.connect(input, 0, output, 0);
    output
}

fn binary(p: &mut PdPatch, a: NodeId, b: NodeId, op: &str) -> NodeId {
    let output = unary(p, a, op);
    p.connect(b, 0, output, 1);
    if op == "*~" {
        rounded_product(p, output)
    } else {
        output
    }
}

fn scale(p: &mut PdPatch, input: NodeId, value: f32) -> NodeId {
    if value == 0.0 {
        return constant(p, 0.0);
    }
    if value == 1.0 {
        return input;
    }
    let product = unary(p, input, &format!("*~ {value:.9e}"));
    rounded_product(p, product)
}

fn rounded_product(p: &mut PdPatch, product: NodeId) -> NodeId {
    // hvcc otherwise contracts multiply/add pairs into explicit fmaf(). The
    // native processors round the multiply first. This is identity for every
    // finite f32 and prevents contraction without changing the audio range.
    unary(p, product, "min~ 3.402823466e38")
}

fn constant(p: &mut PdPatch, value: f32) -> NodeId {
    p.obj(
        260,
        40 + p.nodes.len() as i32 * 22,
        &format!("sig~ {value:.9e}"),
    )
}

fn accumulator(p: &mut PdPatch, input: NodeId) -> NodeId {
    let coefficient = constant(p, 1.0);
    binary(p, input, coefficient, "rpole~")
}

fn lowpass(p: &mut PdPatch, input: NodeId, step: f32, rate: f32) -> NodeId {
    let name = p.state_name("low");
    let previous = delay_reader(p, &name, 1, rate);
    let difference = binary(p, input, previous, "-~");
    let difference = scale(p, difference, step);
    let output = binary(p, previous, difference, "+~");
    delay_writer(p, output, &name, 1.0);
    output
}

fn unit_delay(p: &mut PdPatch, input: NodeId) -> NodeId {
    let zero = constant(p, 0.0);
    binary(p, input, zero, "rzero_rev~")
}

fn delay_reader(p: &mut PdPatch, name: &str, frames: usize, rate: f32) -> NodeId {
    // hvcc truncates the milliseconds-to-samples conversion. A fraction well
    // below one sample avoids a decimal round trip turning N into N-1.
    let ms = (frames as f64 + 0.125) * 1000.0 / f64::from(rate);
    p.obj(
        440,
        40 + p.nodes.len() as i32 * 22,
        &format!("delread~ {name} {ms:.9}"),
    )
}

fn delay_writer(p: &mut PdPatch, input: NodeId, name: &str, ms: f32) {
    unary(p, input, &format!("delwrite~ {name} {ms:.6}"));
}

fn sine(p: &mut PdPatch, phase: NodeId) -> NodeId {
    // Fold the cycle into [-pi/2, pi/2], then use the same seventh-order
    // polynomial as leviathan_core::modulation::sine_cycle.
    let centre = unary(p, phase, "-~ 0.25");
    let magnitude = unary(p, centre, "abs~");
    let fold = unary(p, magnitude, "-~ 0.5");
    let magnitude = unary(p, fold, "abs~");
    let turns = unary(p, magnitude, "-~ 0.25");
    let angle = scale(p, turns, core::f32::consts::TAU);
    let square = binary(p, angle, angle, "*~");
    let tail = scale(p, square, -1.0 / 5040.0);
    let tail = unary(p, tail, &format!("+~ {:.9e}", 1.0_f32 / 120.0));
    let tail = binary(p, square, tail, "*~");
    let tail = unary(p, tail, &format!("+~ {:.9e}", -1.0_f32 / 6.0));
    let tail = binary(p, square, tail, "*~");
    let tail = unary(p, tail, "+~ 1");
    binary(p, angle, tail, "*~")
}

fn shifter(
    p: &mut PdPatch,
    input: [NodeId; 2],
    hz: f32,
    rate: f32,
    active: Option<NodeId>,
) -> [NodeId; 2] {
    // Native phase is accumulated in f32 with a wrap on every sample. Heavy's
    // uint32 phasor has different long-run rounding; a one-sample state table
    // preserves the native operation order, including negative shifts.
    let prefix = p.state_name("shift");
    let previous = delay_reader(p, &format!("{prefix}_phase"), 1, rate);
    let incremented = unary(p, previous, &format!("+~ {:.9e}", hz / rate));
    let wrapped = unary(p, incremented, "wrap~");
    let phase = active.map_or(wrapped, |active| binary(p, wrapped, active, "*~"));
    delay_writer(p, phase, &format!("{prefix}_phase"), 1.0);
    let sin = sine(p, phase);
    let quarter = unary(p, phase, "+~ 0.25");
    let quarter = unary(p, quarter, "wrap~");
    let cos = sine(p, quarter);
    core::array::from_fn(|ch| {
        let paths = core::array::from_fn::<_, 2, _>(|branch| {
            let coefficients = [
                [0.189_643_43_f32, 0.780_599_73, 0.963_998_9],
                [0.533_753_48_f32, 0.906_971_55, 0.990_716_76],
            ][branch];
            coefficients
                .into_iter()
                .enumerate()
                .fold(input[ch], |signal, (stage, a)| {
                    let name = format!("{prefix}_{ch}_{branch}_{stage}");
                    let history = delay_reader(p, &name, 2, rate);
                    let forward = scale(p, signal, a);
                    let output = binary(p, history, forward, "-~");
                    let feedback = scale(p, output, a);
                    let next = binary(p, signal, feedback, "+~");
                    let next = active.map_or(next, |active| binary(p, next, active, "*~"));
                    delay_writer(p, next, &name, 1.0);
                    active.map_or(output, |active| binary(p, output, active, "*~"))
                })
        });
        let delayed_q = unit_delay(p, paths[1]);
        let real = binary(p, paths[0], cos, "*~");
        let imaginary = binary(p, delayed_q, sin, "*~");
        binary(p, real, imaginary, "-~")
    })
}

fn diffuser(p: &mut PdPatch, input: NodeId, frames: usize, rate: f32, name: &str) -> NodeId {
    let delayed = delay_reader(p, name, frames, rate);
    let feed = scale(p, input, 0.55);
    let output = binary(p, delayed, feed, "-~");
    let feedback = scale(p, output, 0.55);
    let write = binary(p, input, feedback, "+~");
    delay_writer(p, write, name, 10.0);
    output
}

fn hadamard(p: &mut PdPatch, input: [NodeId; 4]) -> [NodeId; 4] {
    let sum = binary(p, input[0], input[1], "+~");
    let difference = binary(p, input[0], input[1], "-~");
    let sum2 = binary(p, input[2], input[3], "+~");
    let difference2 = binary(p, input[2], input[3], "-~");
    let outputs = [
        binary(p, sum, sum2, "+~"),
        binary(p, difference, difference2, "+~"),
        binary(p, sum, sum2, "-~"),
        binary(p, difference, difference2, "-~"),
    ];
    outputs.map(|signal| scale(p, signal, 0.5))
}

fn sample_block(
    p: &mut PdPatch,
    input: [NodeId; 2],
    name: &str,
    build: impl FnOnce(&mut PdPatch, [NodeId; 2]) -> [NodeId; 2],
) -> [NodeId; 2] {
    let mut child = p.child();
    child.obj(20, 20, "block~ 1");
    let inlet = [child.obj(20, 50, "inlet~"), child.obj(120, 50, "inlet~")];
    let output = build(&mut child, inlet);
    for ch in 0..2 {
        let outlet = child.obj(20 + ch as i32 * 100, 1150, "outlet~");
        child.connect(output[ch], 0, outlet, 0);
    }
    let node = p.subpatch(400, 1400, name, child);
    for (ch, source) in input.into_iter().enumerate() {
        p.connect(source, 0, node, ch);
    }
    core::array::from_fn(|ch| {
        let output = p.obj(400 + ch as i32 * 100, 1430, "+~ 0");
        p.connect(node, ch, output, 0);
        output
    })
}

pub(super) fn build_space(
    p: &mut PdPatch,
    input: [NodeId; 2],
    params: BenderParams,
    rate: f32,
    prefix: &str,
) -> [NodeId; 2] {
    let prefix = p.state_name(prefix);
    sample_block(p, input, "native_space", |p, input| {
        build_space_inner(p, input, params, rate, &prefix)
    })
}

fn build_space_inner(
    p: &mut PdPatch,
    input: [NodeId; 2],
    params: BenderParams,
    rate: f32,
    prefix: &str,
) -> [NodeId; 2] {
    p.text(
        40,
        20,
        "Native BEND: quadrature shift, stereo diffusion, four-line Hadamard tank",
    );
    let read = [0.019, 0.027, 0.036, 0.045].map(|seconds| {
        let index = p.nodes.len();
        let frames = ((rate.min(96000.0) * seconds + 0.5) as usize) | 1;
        (
            delay_reader(p, &format!("{prefix}_tank{index}"), frames, rate),
            index,
        )
    });
    let even = binary(p, read[0].0, read[2].0, "+~");
    let odd = binary(p, read[1].0, read[3].0, "+~");
    let raw_output = [binary(p, even, odd, "+~"), binary(p, even, odd, "-~")]
        .map(|signal| scale(p, signal, 0.5));
    let abs_l = unary(p, input[0], "abs~");
    let abs_r = unary(p, input[1], "abs~");
    let energy = binary(p, abs_l, abs_r, "+~");
    let integrated = accumulator(p, energy);
    let scaled = scale(p, integrated, 1e20);
    let started = unary(p, scaled, "clip~ 0 1");
    let active = if params.freeze {
        started
    } else {
        let excitation = scale(p, energy, 1e20);
        let excitation = unary(p, excitation, "clip~ 0 1");
        let one = constant(p, 1.0);
        let no_input = binary(p, one, excitation, "-~");
        let abs_l = unary(p, raw_output[0], "abs~");
        let abs_r = unary(p, raw_output[1], "abs~");
        let peak = binary(p, abs_l, abs_r, "max~");
        let threshold = constant(p, 1e-10);
        let below = binary(p, threshold, peak, "-~");
        let below = scale(p, below, 1e20);
        let below = unary(p, below, "clip~ 0 1");
        let quiet = binary(p, no_input, below, "*~");
        let count = delay_reader(p, &format!("{prefix}_quiet"), 1, rate);
        let count = unary(p, count, "+~ 1");
        let count = binary(p, count, quiet, "*~");
        let count = unary(p, count, &format!("min~ {:.9e}", rate * 0.25 + 1.0));
        delay_writer(p, count, &format!("{prefix}_quiet"), 1.0);
        let cleared = unary(p, count, &format!("-~ {:.9e}", rate * 0.25));
        let cleared = unary(p, cleared, "clip~ 0 1");
        let running = binary(p, one, cleared, "-~");
        binary(p, started, running, "*~")
    };
    let shifted = shifter(p, input, params.shift_hz(), rate, Some(active));
    let diffused: [NodeId; 2] = core::array::from_fn(|ch| {
        let seconds = [0.0013, 0.0017][ch];
        let frames = ((rate * seconds + 0.5) as usize).clamp(1, 192);
        diffuser(p, shifted[ch], frames, rate, &format!("{prefix}_diff{ch}"))
    });
    let gain = (0.10 + 0.67 * params.feedback + 0.25 * params.decay).min(0.975);
    let scaled = core::f32::consts::TAU * (1900.0 + 11000.0 * params.decay * params.decay) / rate;
    let damping = scaled / (1.0 + scaled);
    let freeze = if params.freeze {
        let step = scale(p, active, 1.0 / (0.025 * rate));
        let progress = accumulator(p, step);
        unary(p, progress, "clip~ 0 1")
    } else {
        constant(p, 0.0)
    };
    let one = constant(p, 1.0);
    let loss = binary(p, one, freeze, "-~");
    let recovery = scale(p, freeze, 1.0 - gain);
    let feedback_gain = unary(p, recovery, &format!("+~ {gain:.9}"));
    let filtered = read.map(|(signal, _)| {
        let low = lowpass(p, signal, damping, rate);
        let difference = binary(p, low, signal, "-~");
        let damped = binary(p, difference, loss, "*~");
        binary(p, signal, damped, "+~")
    });
    let feedback = hadamard(p, filtered);
    let injected = diffused.map(|signal| {
        let half = scale(p, signal, 0.5);
        binary(p, half, loss, "*~")
    });
    let sum = binary(p, injected[0], injected[1], "+~");
    let difference = binary(p, injected[0], injected[1], "-~");
    for i in 0..4 {
        let feedback = binary(p, feedback[i], feedback_gain, "*~");
        let write = binary(p, feedback, if i % 2 == 0 { sum } else { difference }, "+~");
        delay_writer(p, write, &format!("{prefix}_tank{}", read[i].1), 60.0);
    }
    raw_output.map(|signal| {
        let signal = scale(p, signal, 0.85);
        let signal = unary(p, signal, "clip~ -1 1");
        binary(p, signal, active, "*~")
    })
}

pub(super) fn build_return(
    p: &mut PdPatch,
    input: [NodeId; 2],
    bender: BenderParams,
    params: echo::Params,
    echo_drive: drive::Params,
    seconds: f32,
    rate: f32,
) -> [NodeId; 2] {
    if params.echo_mix == 0.0 {
        let space = build_space(p, input, bender, rate, "nr_space");
        let gain = params.space_mix * params.space_level;
        return if gain == 1.0 {
            space
        } else {
            space.map(|signal| scale(p, signal, gain))
        };
    }
    let echo = build_echo(p, input, params, echo_drive, seconds, rate, "nr_echo");
    let space_input = if params.echo_mix == 1.0 {
        echo
    } else {
        core::array::from_fn(|ch| {
            let dry = scale(p, input[ch], 1.0 - params.echo_mix);
            let wet = scale(p, echo[ch], params.echo_mix);
            binary(p, dry, wet, "+~")
        })
    };
    let space = build_space(p, space_input, bender, rate, "nr_space");
    let echo_gain = params.echo_mix * (1.0 - params.space_mix);
    let space_gain = params.space_mix * params.space_level;
    core::array::from_fn(|ch| {
        if echo_gain == 0.0 {
            return scale(p, space[ch], space_gain);
        }
        if space_gain == 0.0 {
            return scale(p, echo[ch], echo_gain);
        }
        let echo = scale(p, echo[ch], echo_gain);
        let space = scale(p, space[ch], space_gain);
        binary(p, echo, space, "+~")
    })
}

pub(super) fn build_echo(
    p: &mut PdPatch,
    input: [NodeId; 2],
    params: echo::Params,
    drive: drive::Params,
    seconds: f32,
    rate: f32,
    prefix: &str,
) -> [NodeId; 2] {
    let prefix = p.state_name(prefix);
    sample_block(p, input, "native_echo", |p, input| {
        build_echo_inner(p, input, params, drive, seconds, rate, &prefix)
    })
}

fn build_echo_inner(
    p: &mut PdPatch,
    input: [NodeId; 2],
    params: echo::Params,
    drive: drive::Params,
    seconds: f32,
    rate: f32,
    prefix: &str,
) -> [NodeId; 2] {
    let frames = (seconds * rate).clamp(1.0, 2.0 * rate);
    let integer = frames as usize;
    let fraction = frames - integer as f32;
    let delayed = core::array::from_fn(|ch| {
        let name = format!("{prefix}{ch}");
        let near = delay_reader(p, &name, integer, rate);
        if fraction == 0.0 {
            near
        } else {
            let far = delay_reader(p, &name, integer + 1, rate);
            let difference = binary(p, far, near, "-~");
            let interpolation = scale(p, difference, fraction);
            binary(p, near, interpolation, "+~")
        }
    });
    let filtered = delayed.map(|signal| {
        let pole = |hz| {
            let a = core::f32::consts::TAU * hz / rate;
            a / (1.0 + a)
        };
        let dc = lowpass(p, signal, pole(40.0), rate);
        let high = binary(p, signal, dc, "-~");
        let tone = lowpass(p, high, pole(1100.0), rate);
        let color = (2.0 * params.tone - 1.0).abs();
        let shaped = if params.tone < 0.5 {
            let difference = binary(p, tone, high, "-~");
            let difference = scale(p, difference, color);
            binary(p, high, difference, "+~")
        } else {
            let low = scale(p, tone, color);
            binary(p, high, low, "-~")
        };
        let cycles = 0.5 * (18000.0 / rate).min(0.4);
        let sin = leviathan_core::modulation::sine_cycle(cycles);
        let cos = leviathan_core::modulation::sine_cycle((cycles + 0.25) % 1.0);
        let g = sin / cos;
        let damping = core::f32::consts::SQRT_2;
        let a = 1.0 / (1.0 + g * (g + damping));
        // Preserve the native TPT state update order. An equivalent biquad
        // has different rounding that nonlinear feedback can amplify.
        let name = p.state_name("guard");
        let old_band = delay_reader(p, &format!("{name}_band"), 1, rate);
        let old_low = delay_reader(p, &format!("{name}_low"), 1, rate);
        let difference = binary(p, shaped, old_low, "-~");
        let difference = scale(p, difference, g);
        let band = binary(p, old_band, difference, "+~");
        let band = scale(p, band, a);
        let change = scale(p, band, g);
        let low = binary(p, old_low, change, "+~");
        let next_band = scale(p, band, 2.0);
        let next_band = binary(p, next_band, old_band, "-~");
        let next_low = scale(p, low, 2.0);
        let next_low = binary(p, next_low, old_low, "-~");
        delay_writer(p, next_band, &format!("{name}_band"), 1.0);
        delay_writer(p, next_low, &format!("{name}_low"), 1.0);
        low
    });
    let feedback = if params.shift_in_loop && params.shift_hz != 0.0 {
        shifter(p, filtered, params.shift_hz, rate, None)
    } else {
        filtered
    };
    let feedback = core::array::from_fn(|ch| {
        let difference = binary(p, feedback[ch ^ 1], feedback[ch], "-~");
        let spread = scale(p, difference, params.spread);
        let spread = binary(p, feedback[ch], spread, "+~");
        scale(p, spread, params.feedback)
    });
    let feedback = super::processing::build_drive(p, 800, 800, feedback, drive, rate);
    for ch in 0..2 {
        let magnitude = unary(p, feedback[ch], "abs~");
        let excess = unary(p, magnitude, "-~ 0.45");
        let excess = unary(p, excess, "max~ 0");
        let denominator = scale(p, excess, 5.0);
        let denominator = unary(p, denominator, "+~ 1");
        let compressed = binary(p, excess, denominator, "/~");
        let base = unary(p, magnitude, "min~ 0.45");
        let limited = binary(p, base, compressed, "+~");
        let safe = unary(p, magnitude, "max~ 1e-20");
        let sign = binary(p, feedback[ch], safe, "/~");
        let limited = binary(p, sign, limited, "*~");
        let write = binary(p, input[ch], limited, "+~");
        delay_writer(p, write, &format!("{prefix}{ch}"), 2010.0);
    }
    if !params.shift_in_loop && params.shift_hz != 0.0 {
        shifter(p, delayed, params.shift_hz, rate, None)
    } else {
        delayed
    }
}
