// SPDX-License-Identifier: BSD-3-Clause
//! Parameter edits, beat curves, Mod CV and audition for formats that only take
//! absolute parameter values (VST3 and Audio Units). CLAP has its own modulation
//! event, so its stage keeps the two apart instead.
use crate::clap::Param;
use crate::stage::{Transport, BLOCK, MAX_CHANGES};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

// The host and native editor share the producer, never the audio consumer.
// Preallocate the snapshot slots so an edit needs no heap work.
pub(crate) struct EditWriter {
    pub changes: rtrb::Producer<(u32, f64, bool)>,
    pub sent: u64,
    pub values: BTreeMap<u32, (u64, f64)>,
}

/// Edits on their way to the audio thread. Empty until the plug-in is loaded.
#[derive(Default)]
pub(crate) struct Edits(pub Mutex<Option<EditWriter>>);

impl Edits {
    pub fn enqueue(&self, id: u32, value: f64, editor: bool) -> bool {
        // Some editors call from their own drawing thread. Never wait
        // for the UI or invoke plug-in code while holding the producer.
        let Ok(mut guard) = self.0.try_lock() else { return false };
        let Some(writer) = guard.as_mut() else { return false };
        let Some(slot) = writer.values.get_mut(&id) else { return false };
        if writer.changes.push((id, value, editor)).is_err() { return false; }
        writer.sent += 1;
        *slot = (writer.sent, value);
        true
    }

    /// Edits newer than the first `cutoff` ones.
    pub fn pending(&self, cutoff: u64) -> Result<Vec<(u32, f64)>, String> {
        let guard = self.0.lock().map_err(|_| "plug-in edit queue unavailable")?;
        let writer = guard.as_ref().ok_or("plug-in edit queue missing")?;
        Ok(writer.values.iter().filter_map(|(&id, &(seq, value))|
            (seq > cutoff).then_some((id, value))).collect())
    }
}

/// The routes an owner publishes and the audio thread reads: a parameter ID in
/// the high half and a signed span in the low one, or `u64::MAX` for none.
#[derive(Clone)]
pub(crate) struct Routes {
    modulation: Arc<AtomicU64>,
    audition: Arc<AtomicU64>,
    audition_hz: Arc<AtomicU32>,
}

impl Default for Routes {
    fn default() -> Self {
        let none = || Arc::new(AtomicU64::new(u64::MAX));
        Self { modulation: none(), audition: none(), audition_hz: Arc::default() }
    }
}

impl Routes {
    /// Temporary modulation (zero Hz holds the offset, otherwise sine) on this
    /// instance. None restores the patch route.
    pub fn audition(&self, params: &[Param], target: Option<(u32, f32, f32)>) -> bool {
        let route = target.and_then(|(id, depth, hz)| {
            let route = encode(params, id, depth)?;
            if !hz.is_finite() { return None; }
            self.audition_hz.store(
                (if hz == 0. { 0. } else { hz.clamp(0.05, 12.) }).to_bits(),
                Ordering::Relaxed,
            );
            Some(route)
        });
        self.audition.store(route.unwrap_or(u64::MAX), Ordering::Release);
        target.is_none() || route.is_some()
    }

    /// Publish one stable parameter ID and signed depth together. A full-scale
    /// (10 V) input adds depth times the parameter's range to its base value.
    pub fn modulate(&self, params: &[Param], target: Option<(u32, f32)>) -> bool {
        let route = target.and_then(|(id, depth)| encode(params, id, depth));
        self.modulation.store(route.unwrap_or(u64::MAX), Ordering::Release);
        target.is_none() || route.is_some()
    }
}

fn encode(params: &[Param], id: u32, depth: f32) -> Option<u64> {
    let param = params.iter().find(|p| p.id.get() == id && p.modulatable)?;
    let span = (param.max - param.min) as f32 * depth.clamp(-1., 1.);
    span.is_finite().then_some((u64::from(id) << 32) | u64::from(span.to_bits()))
}

/// Where one block's values go. False means there was no room.
pub(crate) trait Points {
    /// An absolute value from this frame of the block on.
    fn add(&mut self, id: u32, frame: usize, value: f64) -> bool;
    /// A knob was moved, by the user or in the plug-in's editor.
    fn edit(&mut self, id: u32, value: f64) -> bool { self.add(id, 0, value) }
    /// Mod CV moved while the base value stayed.
    fn sweep(&mut self, id: u32, frame: usize, value: f64) -> bool { self.add(id, frame, value) }
}

type Curve = (u32, Vec<(f64, f64)>, Option<usize>);
type Route = (u32, f32);

pub(crate) const CURVE_CAPACITY: usize = MAX_CHANGES;

/// A parameter without its modulation.
pub(crate) struct Base {
    pub id: u32,
    pub value: f64,
    pub min: f64,
    pub max: f64,
}

/// The audio-thread half. Nothing here allocates or locks after `new`.
pub(crate) struct Automation {
    changes: rtrb::Consumer<(u32, f64, bool)>,
    routes: Routes,
    curves: Vec<Curve>,
    updates: crate::curve_update::Reader<u32>,
    feedback: rtrb::Producer<(f64, u32, f64)>,
    /// Sorted by ID, prepared before the stage moves threads.
    values: Vec<Base>,
    transports: [Transport; BLOCK],
    sample_rate: f32,
    phase: f32,
    /// Prepared off the audio thread. None restores the patch CV route.
    motion: Vec<(f64, Option<(u32, f32, f32)>)>,
    amount: f32,
    previous_target: Option<u32>,
    cv: [f32; BLOCK],
}

impl Automation {
    pub fn new(
        mut values: Vec<Base>, rate: u32, changes: rtrb::Consumer<(u32, f64, bool)>, routes: Routes,
        updates: crate::curve_update::Reader<u32>, feedback: rtrb::Producer<(f64, u32, f64)>,
    ) -> Self {
        values.sort_unstable_by_key(|base| base.id);
        Self {
            changes, routes, curves: Vec::new(), updates, feedback, values,
            transports: [Transport::default(); BLOCK],
            sample_rate: rate as f32, phase: 0.0, motion: Vec::new(), amount: 0.0,
            previous_target: None, cv: [0.0; BLOCK],
        }
    }

    pub fn frame(&mut self, frame: usize, transport: Transport, volts: f32) {
        self.cv[frame] = if volts.is_finite() { volts.clamp(-10.0, 10.0) } else { 0.0 };
        self.transports[frame] = transport;
    }

    /// The transport at the start of the block.
    pub fn start(&self) -> Transport { self.transports[0] }

    fn base(&self, id: u32) -> Option<&Base> {
        self.values.binary_search_by_key(&id, |base| base.id).ok().map(|index| &self.values[index])
    }

    /// The parameter that CV holds away from its base value, and that value.
    #[cfg(target_os = "macos")]
    pub fn modulated(&self) -> Option<(u32, f64)> {
        self.base(self.previous_target?).map(|base| (base.id, base.value))
    }

    /// Install validated beat positions and modulation spans.
    pub fn set_motion(&mut self, points: Vec<(f64, Option<(u32, f32, f32)>)>) -> Result<(), String> {
        if points.windows(2).any(|pair| pair[0].0 >= pair[1].0)
            || points.iter().any(|(beat, route)| !beat.is_finite() || *beat < 0.0
                || route.is_some_and(|(id, span, hz)| id == u32::MAX
                    || self.base(id).is_none() || !span.is_finite()
                    || !hz.is_finite() || (hz != 0.0 && !(0.05..=12.0).contains(&hz))))
        {
            return Err("motion needs finite, strictly increasing beats and valid routes".into());
        }
        self.motion = points;
        Ok(())
    }

    pub fn add_curve(&mut self, id: u32, points: Vec<(f64, f64)>) -> Result<(), String> {
        if points.iter().any(|&(beat, value)| !beat.is_finite() || beat < 0.0 || !value.is_finite())
            || points.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return Err("automation needs finite, strictly increasing beat positions".into());
        }
        if self.curves.iter().any(|(existing, _, _)| *existing == id) {
            return Err("a parameter has more than one automation curve".into());
        }
        if self.curves.len() == CURVE_CAPACITY {
            return Err("too many automation curves".into());
        }
        self.curves.push((id, points, None));
        Ok(())
    }

    /// Hand over everything that changes in the block just collected. Returns
    /// how many edits it used up, or nothing if `points` ran out of room.
    pub fn schedule(&mut self, points: &mut impl Points) -> Option<u64> {
        self.updates.swap(&mut self.curves);
        let route = self.route();
        let mut written = [false; BLOCK];
        let mut count = 0;
        // Separate successive edits of the same knob by a processing block.
        // Distinct knobs may still land together. Never defer host-only batches.
        let mut editor_ids = [0; MAX_CHANGES];
        let mut editors = 0;
        for _ in 0..MAX_CHANGES {
            let Ok(&(id, _, editor)) = self.changes.peek() else { break };
            if editor {
                if editor_ids[..editors].contains(&id) { break; }
                editor_ids[editors] = id;
                editors += 1;
            }
            let Ok((id, value, editor)) = self.changes.pop() else { break };
            if editor {
                let _ = self.feedback.push((self.transports[0].beat, id, value));
            }
            if route.is_some_and(|(target, _)| target == id) {
                if !queue_base_point(points, &mut self.values, &mut written, id, 0, value, route, &self.cv) { return None; }
            } else if !points.edit(id, set_base(&mut self.values, id, value)) {
                return None;
            }
            count += 1;
        }
        if !self.queue_curves(points, route, &mut written) { return None; }
        self.previous_target = route.map(|route| route.0);
        Some(count)
    }

    /// Temporary audition supersedes patch CV only on this instance. The
    /// generated CV already includes the parameter's span, so its route uses
    /// a unit multiplier just like the CLAP stage.
    fn route(&mut self) -> Option<Route> {
        let mut preview = self.routes.audition.load(Ordering::Acquire);
        let mut hz = f32::from_bits(self.routes.audition_hz.load(Ordering::Relaxed));
        if preview == u64::MAX && !self.motion.is_empty() {
            let start = self.transports[0].beat;
            let end = self.motion.partition_point(|(beat, _)| *beat <= start);
            if let Some((id, span, rate)) = end.checked_sub(1).and_then(|index| self.motion[index].1) {
                preview = (u64::from(id) << 32) | u64::from(span.to_bits());
                hz = rate;
            }
        }
        let encoded = if preview == u64::MAX {
            self.amount = 0.0;
            self.phase = 0.0;
            self.routes.modulation.load(Ordering::Acquire)
        } else {
            let speed = hz / self.sample_rate;
            let span = f32::from_bits(preview as u32);
            if self.previous_target != Some((preview >> 32) as u32) {
                self.amount = 0.0;
            }
            let slew = 1.0 / (0.010 * self.sample_rate);
            for cv in &mut self.cv {
                self.amount += slew * (span - self.amount);
                *cv = if speed == 0.0 {
                    self.amount * 10.0
                } else {
                    self.amount * (5.0 - 5.0 * (std::f32::consts::TAU * self.phase).cos())
                };
                self.phase = (self.phase + speed).fract();
            }
            (preview & 0xffff_ffff_0000_0000) | u64::from(1_f32.to_bits())
        };
        if encoded == u64::MAX { return None; }
        let id = (encoded >> 32) as u32;
        let span = f32::from_bits(encoded as u32);
        (id != u32::MAX && span.is_finite()).then_some((id, span))
    }

    /// Schedule base automation and modulation in frame order. The transport for
    /// every frame is retained by `frame`, so points within a block keep
    /// their exact sample offset. This function performs no allocation or locking.
    fn queue_curves(&mut self, points_out: &mut impl Points, route: Option<Route>, written: &mut [bool; BLOCK]) -> bool {
        let Self { curves, values, transports, cv, previous_target, .. } = self;
        let mut next = [0_usize; CURVE_CAPACITY];
        for (index, (_, points, last)) in curves.iter_mut().enumerate() {
            if index == CURVE_CAPACITY {
                return false;
            }
            if points.is_empty() {
                *last = None;
            } else {
                next[index] = points.partition_point(|point| point.0 <= transports[0].beat);
            }
        }
        for frame in 0..BLOCK {
            for (index, (id, points, last)) in curves.iter_mut().enumerate() {
                if frame == 0 && next[index] > 0 && *last != Some(next[index] - 1) {
                    let value = points[next[index] - 1].1;
                    if !queue_base_point(points_out, values, written, *id, 0, value, route, cv) {
                        return false;
                    }
                    *last = Some(next[index] - 1);
                }
                while next[index] < points.len()
                    && points[next[index]].0 <= transports[frame].beat
                {
                    let value = points[next[index]].1;
                    if !queue_base_point(points_out, values, written, *id, frame, value, route, cv) {
                        return false;
                    }
                    *last = Some(next[index]);
                    next[index] += 1;
                }
            }
            if frame == 0 {
                if let Some(old) = previous_target.filter(|old| Some(*old) != route.map(|route| route.0)) {
                    let Some(base) = find(values, old) else { return false };
                    if !points_out.add(old, 0, base.value) {
                        return false;
                    }
                }
            }
            if let Some((id, span)) = route {
                if !written[frame] && (frame == 0 || cv[frame] != cv[frame - 1]) {
                    let Some(base) = find(values, id) else { return false };
                    let value = base.value + f64::from(cv[frame] * span / 10.0);
                    if !points_out.sweep(id, frame, value.clamp(base.min, base.max)) {
                        return false;
                    }
                }
            }
        }
        true
    }

    /// A seek: queued edits and base values belong to the project and survive.
    pub fn reset(&mut self) {
        self.transports.fill(Transport::default());
        self.phase = 0.0;
        self.amount = 0.0;
        self.cv.fill(0.0);
        // Keep previous_target so removing a route across a seek still restores
        // the old parameter's unmodulated base value at the next block's zero.
        for (_, _, last) in &mut self.curves { *last = None; }
    }
}

fn find(values: &mut [Base], id: u32) -> Option<&mut Base> {
    values.binary_search_by_key(&id, |base| base.id).ok().map(|index| &mut values[index])
}

/// Remember a new base value, and return it within the parameter's range.
fn set_base(values: &mut [Base], id: u32, value: f64) -> f64 {
    let Some(base) = find(values, id) else { return value };
    base.value = value.clamp(base.min, base.max);
    base.value
}

/// Queue one absolute base point, adding this frame's CV offset when the
/// parameter is the active modulation target. All storage is borrowed.
#[allow(clippy::too_many_arguments)]
fn queue_base_point(
    points: &mut impl Points, values: &mut [Base], written: &mut [bool; BLOCK],
    id: u32, frame: usize, value: f64, route: Option<Route>, cv: &[f32; BLOCK],
) -> bool {
    if !value.is_finite() { return false; }
    let value = set_base(values, id, value);
    let Some((_, span)) = route.filter(|(target, _)| *target == id) else { return points.add(id, frame, value) };
    written[frame] = true;
    let value = value + f64::from(cv[frame] * span / 10.0);
    points.add(id, frame, find(values, id).map_or(value, |base| value.clamp(base.min, base.max)))
}
