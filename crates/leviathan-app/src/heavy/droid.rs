// SPDX-License-Identifier: BSD-3-Clause

//! Sample-state graphs for the four classic Droid instruments.

use super::{NodeId, PdPatch, StepEvent, EXPORT_SAMPLE_RATE};
use leviathan_dsp::MachineKind;
use std::f32::consts::{LN_2, TAU};

const RATE: f32 = EXPORT_SAMPLE_RATE as f32;

pub(super) const fn is_stage1(machine: MachineKind) -> bool {
    matches!(
        machine,
        MachineKind::DroidFoldedPhase
            | MachineKind::DroidFm
            | MachineKind::DroidInharmonic
            | MachineKind::DroidPhaseFeedback
    )
}

// Match the native coefficient calculation and round only the final sum to f32.
fn exp_small(x: f32) -> f32 {
    let x = f64::from(x);
    let mut term = 1.0;
    let mut sum = 1.0;
    for n in 1..=12 {
        term *= x / f64::from(n);
        sum += term;
    }
    sum as f32
}

pub(super) fn note_message(note: &StepEvent) -> String {
    let [x, y, attack, release, bend, phase, amp, level] = note.params;
    let bend = exp_small(LN_2 * ((2.0 * bend - 1.0) / 6.0));
    let inc = ((note.hz.clamp(0.0, RATE) * bend) / RATE).min(0.2);
    let attack = 1.0 - exp_small(-1.0 / ((0.001 + 0.3 * attack * attack) * RATE));
    let release = exp_small(-1.0 / ((0.005 + 2.0 * release * release) * RATE));
    let phase = 0.25 * (2.0 * phase - 1.0);
    let frames = (note.gate_ms * (RATE / 1000.0)).round().max(1.0);
    [
        inc,
        note.vel,
        frames,
        x,
        y,
        attack,
        release,
        phase,
        0.5 + amp,
        level,
    ]
    .map(|value| format!("{value:.9e}"))
    .join(" ")
}

pub(super) fn build(
    patch: &mut PdPatch,
    left: i32,
    top: i32,
    machine: MachineKind,
) -> (NodeId, NodeId) {
    let unpack = patch.obj(left, top, "unpack f f f f f f f f f f");
    let mut state = patch.child();
    state.obj(20, 20, "block~ 1");
    let inlet: [NodeId; 10] = std::array::from_fn(|i| state.obj(20 + i as i32 * 100, 45, "inlet"));
    let [inc, velocity, duration, x_target, y_target, attack, release, offset, amp, level] =
        inlet.map(|node| signal(&mut state, node));
    let trigger = trigger_signal(&mut state, inlet[0]);
    let keep = not(&mut state, trigger);
    let (ready, ready_name) = read(&mut state, "ready");
    let ready_now = binary(&mut state, "max~", ready, trigger);
    write(&mut state, &ready_name, ready_now);

    let x = slew(&mut state, x_target, ready, "x");
    let y = slew(&mut state, y_target, ready, "y");

    let (remaining, remaining_name) = read(&mut state, "gate");
    let frames = select(&mut state, trigger, duration, remaining);
    let gate = unary(&mut state, frames, ">~ 0");
    let next = unary(&mut state, frames, "-~ 1");
    let next = unary(&mut state, next, "max~ 0");
    write(&mut state, &remaining_name, next);

    let (env, env_name) = read(&mut state, "env");
    let (active, active_name) = read(&mut state, "active");
    let env = binary(&mut state, "*~", env, keep);
    let env_gap = not(&mut state, env);
    let rise = binary(&mut state, "*~", env_gap, attack);
    let held = binary(&mut state, "+~", env, rise);
    let released = binary(&mut state, "*~", env, release);
    let env = select(&mut state, gate, held, released);
    let alive = unary(&mut state, env, ">=~ 0.0001");
    let alive = binary(&mut state, "max~", gate, alive);
    let has_velocity = unary(&mut state, velocity, ">~ 0");
    let still_active = select(&mut state, trigger, has_velocity, active);
    let active_now = binary(&mut state, "*~", still_active, alive);
    let env = binary(&mut state, "*~", env, active_now);
    write(&mut state, &active_name, active_now);
    write(&mut state, &env_name, env);

    let phase = advance(&mut state, inc, keep, "phase");
    let phase = binary(&mut state, "+~", phase, offset);
    let phase = unary(&mut state, phase, "wrap~");
    let raw = oscillator(&mut state, machine, phase, inc, x, y, keep);
    let voice = [env, velocity, level, amp]
        .into_iter()
        .fold(raw, |sample, gain| binary(&mut state, "*~", sample, gain));

    let (previous, previous_name) = read(&mut state, "previous");
    let (stolen, stolen_name) = read(&mut state, "stolen");
    let (weight, weight_name) = read(&mut state, "weight");
    let stealing = binary(&mut state, "*~", active, has_velocity);
    let captured = binary(&mut state, "*~", previous, stealing);
    let stolen = select(&mut state, trigger, captured, stolen);
    let weight = select(&mut state, trigger, stealing, weight);
    let difference = binary(&mut state, "-~", stolen, voice);
    let residual = binary(&mut state, "*~", difference, weight);
    let out = binary(&mut state, "+~", voice, residual);
    let out = binary(&mut state, "*~", out, active_now);
    let decay = exp_small(-1.0 / (0.003 * RATE));
    let next_weight = scale(&mut state, weight, decay);
    let keep_steal = unary(&mut state, next_weight, ">=~ 1e-20");
    let keep_steal = binary(&mut state, "*~", keep_steal, active_now);
    let next_weight = binary(&mut state, "*~", next_weight, keep_steal);
    let stolen = binary(&mut state, "*~", stolen, keep_steal);
    write(&mut state, &weight_name, next_weight);
    write(&mut state, &stolen_name, stolen);
    write(&mut state, &previous_name, out);

    let outlet = state.obj(20, 1160, "outlet~");
    state.connect(out, 0, outlet, 0);
    let voice = patch.subpatch(left, top + 32, "droid_stage1", state);
    for index in 0..inlet.len() {
        patch.connect(unpack, index, voice, index);
    }
    (unpack, voice)
}

fn oscillator(
    p: &mut PdPatch,
    machine: MachineKind,
    phase: NodeId,
    inc: NodeId,
    x: NodeId,
    y: NodeId,
    keep: NodeId,
) -> NodeId {
    match machine {
        MachineKind::DroidFoldedPhase => {
            let knee = scale(p, x, 0.76);
            let knee = unary(p, knee, "+~ 0.12");
            let below = binary(p, "<~", phase, knee);
            let half_phase = scale(p, phase, 0.5);
            let lower = binary(p, "/~", half_phase, knee);
            let upper = binary(p, "-~", phase, knee);
            let upper = scale(p, upper, 0.5);
            let span = not(p, knee);
            let upper = binary(p, "/~", upper, span);
            let upper = unary(p, upper, "+~ 0.5");
            let warped = select(p, below, lower, upper);
            let source = sine_turns(p, warped);
            let fold = scale(p, y, 5.0);
            let fold = unary(p, fold, "+~ 1.57");
            let radians = binary(p, "*~", source, fold);
            sine(p, radians)
        }
        MachineKind::DroidFm => {
            let ratio = scale(p, y, 5.0);
            let ratio = unary(p, ratio, "+~ 1");
            let modulation = partial(p, inc, ratio, keep, "mod", "min~ 0.35");
            let index = scale(p, x, 7.0);
            let index = unary(p, index, "+~ 0.1");
            let modulation = binary(p, "*~", index, modulation);
            let fundamental = scale(p, phase, TAU);
            let radians = binary(p, "+~", fundamental, modulation);
            sine(p, radians)
        }
        MachineKind::DroidInharmonic => {
            let ratio = scale(p, x, 1.5);
            let ratio = unary(p, ratio, "+~ 2.01");
            let second = partial(p, inc, ratio, keep, "mod", "min~ 0.35");
            let ratio = scale(p, y, 2.0);
            let ratio = unary(p, ratio, "+~ 3.79");
            let third = partial(p, inc, ratio, keep, "aux", "min~ 0.4");
            let first = sine_turns(p, phase);
            let first = scale(p, first, 0.57);
            let second = scale(p, second, 0.28);
            let third = scale(p, third, 0.15);
            let sum = binary(p, "+~", first, second);
            binary(p, "+~", sum, third)
        }
        MachineKind::DroidPhaseFeedback => {
            let (last, name) = read(p, "feedback");
            let last = binary(p, "*~", last, keep);
            let ratio = scale(p, y, 3.0);
            let ratio = unary(p, ratio, "+~ 0.5");
            let modulation = partial(p, inc, ratio, keep, "mod", "min~ 0.35");
            let depth = scale(p, y, 1.5);
            let modulation = binary(p, "*~", depth, modulation);
            let feedback = scale(p, x, 3.0);
            let feedback = binary(p, "*~", feedback, last);
            let fundamental = scale(p, phase, TAU);
            let radians = binary(p, "+~", fundamental, feedback);
            let radians = binary(p, "+~", radians, modulation);
            let raw = sine(p, radians);
            write(p, &name, raw);
            raw
        }
        _ => unreachable!("expected a classic Droid machine"),
    }
}

fn partial(
    p: &mut PdPatch,
    inc: NodeId,
    ratio: NodeId,
    keep: NodeId,
    name: &str,
    cap: &str,
) -> NodeId {
    let inc = binary(p, "*~", inc, ratio);
    let inc = unary(p, inc, cap);
    let phase = advance(p, inc, keep, name);
    sine_turns(p, phase)
}

fn advance(p: &mut PdPatch, inc: NodeId, keep: NodeId, purpose: &str) -> NodeId {
    let (previous, name) = read(p, purpose);
    let previous = binary(p, "*~", previous, keep);
    let phase = binary(p, "+~", previous, inc);
    let phase = unary(p, phase, "wrap~");
    write(p, &name, phase);
    phase
}

fn slew(p: &mut PdPatch, target: NodeId, ready: NodeId, purpose: &str) -> NodeId {
    let (previous, name) = read(p, purpose);
    let difference = binary(p, "-~", target, previous);
    let magnitude = unary(p, difference, "abs~");
    let large = unary(p, magnitude, ">=~ 1e-20");
    let smooth = binary(p, "*~", ready, large);
    let change = scale(p, difference, 1.0 - exp_small(-1.0 / (0.012 * RATE)));
    let advanced = binary(p, "+~", previous, change);
    let next = select(p, smooth, advanced, target);
    write(p, &name, next);
    next
}

fn trigger_signal(p: &mut PdPatch, note: NodeId) -> NodeId {
    // Each note toggles a latched bit after its other data has arrived. Its
    // first difference is a one-sample pulse, even for adjacent retriggers.
    let bang = p.obj(20, 76, "t b");
    let bit = p.obj(20, 102, "f 1");
    let flip = p.obj(80, 128, "== 0");
    p.connect(note, 0, bang, 0);
    p.connect(bang, 0, bit, 0);
    p.connect(bit, 0, flip, 0);
    p.connect(flip, 0, bit, 1);
    let bit = signal(p, bit);
    let delayed = unary(p, bit, "rzero_rev~ 0");
    let difference = binary(p, "-~", bit, delayed);
    unary(p, difference, "abs~")
}

fn read(p: &mut PdPatch, purpose: &str) -> (NodeId, String) {
    let name = p.state_name(purpose);
    // Heavy truncates this delay to one sample at the export rate.
    let duration = 1.125 * 1000.0 / f64::from(RATE);
    let read = p.obj(
        20,
        160 + p.nodes.len() as i32 * 22,
        &format!("delread~ {name} {duration:.9}"),
    );
    (read, name)
}

fn write(p: &mut PdPatch, name: &str, input: NodeId) {
    unary(p, input, &format!("delwrite~ {name} 1"));
}

fn sine_turns(p: &mut PdPatch, phase: NodeId) -> NodeId {
    let radians = scale(p, phase, TAU);
    sine(p, radians)
}

fn sine(p: &mut PdPatch, radians: NodeId) -> NodeId {
    // Pd has a sine expression for preview. Heavy maps this subpatch to its
    // scalar sine primitive, which export binds to the native f64 polynomial.
    let mut pd = p.child();
    let input = pd.obj(20, 20, "inlet~");
    let sin = unary(&mut pd, input, "expr~ sin($v1)");
    unary(&mut pd, sin, "outlet~");
    let node = p.subpatch(20, 160 + p.nodes.len() as i32 * 22, "@hv_obj __sin~f", pd);
    p.connect(radians, 0, node, 0);
    node
}

fn signal(p: &mut PdPatch, input: NodeId) -> NodeId {
    unary(p, input, "sig~ 0")
}

fn not(p: &mut PdPatch, input: NodeId) -> NodeId {
    let inverted = unary(p, input, "*~ -1");
    unary(p, inverted, "+~ 1")
}

fn select(p: &mut PdPatch, condition: NodeId, yes: NodeId, no: NodeId) -> NodeId {
    let inverse = not(p, condition);
    let yes = binary(p, "*~", yes, condition);
    let no = binary(p, "*~", no, inverse);
    binary(p, "+~", yes, no)
}

fn unary(p: &mut PdPatch, input: NodeId, op: &str) -> NodeId {
    let output = p.obj(20, 160 + p.nodes.len() as i32 * 22, op);
    p.connect(input, 0, output, 0);
    output
}

fn binary(p: &mut PdPatch, op: &str, a: NodeId, b: NodeId) -> NodeId {
    let output = unary(p, a, op);
    p.connect(b, 0, output, 1);
    if op == "*~" {
        round_product(p, output)
    } else {
        output
    }
}

fn scale(p: &mut PdPatch, input: NodeId, factor: f32) -> NodeId {
    let product = unary(p, input, &format!("*~ {factor:.9e}"));
    round_product(p, product)
}

fn round_product(p: &mut PdPatch, product: NodeId) -> NodeId {
    // Keep hvcc from replacing separate f32 multiplies and adds with fmaf.
    unary(p, product, "min~ 3.402823466e38")
}
