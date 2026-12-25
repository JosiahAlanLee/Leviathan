// SPDX-License-Identifier: BSD-3-Clause
//! Audio Unit effect and instrument hosting on macOS, through the version 2 API.
//! The system lists version 3 units there too and translates for them. Those with
//! a view must be created asynchronously, if possible in a process of their own.
//!
//! One main mono or stereo bus each way with 32-bit samples; sidechains and extra
//! outputs stay unconnected. The owner thread creates, configures and disposes of
//! the unit. The audio stage only sets parameters, sends notes, resets and renders.
#![allow(non_upper_case_globals)]

use crate::automation::{Automation, Base, EditWriter, Edits, Points, Routes};
use crate::clap::Param;
use crate::loading::{pair, Pending};
use crate::notes::{Notes, Voice};
use crate::stage::{Transport, BLOCK, MAX_CHANGES};
use crate::{Info, AU, AU_EXTENSION};
use block2::RcBlock;
use clack_host::utils::ClapId;
use dispatch2::DispatchQueue;
use objc2_audio_toolbox::{
    kAudioUnitClumpID_System, kAudioUnitErr_CannotDoInCurrentContext, kAudioUnitErr_TooManyFramesToProcess,
    kAudioUnitParameterName_Full, kAudioUnitProperty_ClassInfo, kAudioUnitProperty_ElementCount,
    kAudioUnitProperty_HostCallbacks, kAudioUnitProperty_Latency, kAudioUnitProperty_MaximumFramesPerSlice,
    kAudioUnitProperty_OfflineRender, kAudioUnitProperty_ParameterClumpName, kAudioUnitProperty_ParameterInfo,
    kAudioUnitProperty_ParameterList, kAudioUnitProperty_ParameterStringFromValue,
    kAudioUnitProperty_ParameterValueStrings, kAudioUnitProperty_PresentPreset, kAudioUnitProperty_SampleRate,
    kAudioUnitProperty_SetRenderCallback, kAudioUnitProperty_StreamFormat, kAudioUnitScope_Global,
    kAudioUnitScope_Input, kAudioUnitScope_Output, kAudioUnitType_Effect, kAudioUnitType_MusicDevice,
    kAudioUnitType_MusicEffect, AUListenerAddParameter, AUListenerCreate, AUListenerDispose, AUParameterListenerRef,
    AUParameterSet, AURenderCallbackStruct, AudioComponent, AudioComponentCopyName, AudioComponentDescription,
    AudioComponentFindNext, AudioComponentFlags, AudioComponentGetDescription, AudioComponentInstanceDispose,
    AudioComponentInstanceNew, AudioComponentInstantiate, AudioComponentInstantiationOptions, AudioUnit, AudioUnitAddPropertyListener, AudioUnitGetParameter, AudioUnitGetProperty,
    AudioUnitGetPropertyInfo, AudioUnitInitialize, AudioUnitParameter, AudioUnitParameterInfo,
    AudioUnitParameterNameInfo, AudioUnitParameterOptions, AudioUnitParameterStringFromValue,
    AudioUnitParameterUnit, AudioUnitRender, AudioUnitRenderActionFlags, AudioUnitReset, AudioUnitSetParameter,
    AudioUnitSetProperty, AudioUnitUninitialize, HostCallbackInfo, MusicDeviceMIDIEvent,
};
use objc2_core_audio_types::{
    kAudioFormatFlagIsNonInterleaved, kAudioFormatFlagsNativeFloatPacked, kAudioFormatLinearPCM, AudioBuffer,
    AudioBufferList, AudioStreamBasicDescription, AudioTimeStamp, AudioTimeStampFlags,
};
use objc2_core_foundation::{
    CFArray, CFData, CFDictionary, CFPropertyList, CFPropertyListCreateData, CFPropertyListCreateWithData,
    CFPropertyListFormat, CFRetained, CFString,
};
use std::cell::UnsafeCell;
use std::collections::BTreeMap;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::path::{Path, PathBuf};
use std::ptr::{self, NonNull};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU64, AtomicU8, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[path = "au_editor.rs"]
mod editor;

const GLOBAL: u32 = kAudioUnitScope_Global;
const INPUT: u32 = kAudioUnitScope_Input;
const OUTPUT: u32 = kAudioUnitScope_Output;
const TYPES: [u32; 3] = [kAudioUnitType_Effect, kAudioUnitType_MusicEffect, kAudioUnitType_MusicDevice];
const MAX_BUSES: u32 = 64;
const MAX_PARAMS: usize = 65_536;
/// The first use of a unit may start its process and have the system check it.
const LOAD_LIMIT: Duration = Duration::from_secs(30);

/// `AudioUnitParameterEvent` and the call that takes it are missing from the
/// bindings. This is its "immediate" form; the ramp form is two words longer.
#[repr(C)]
#[derive(Clone, Copy)]
struct ParameterEvent {
    scope: u32,
    element: u32,
    parameter: u32,
    kind: u32,
    offset: u32,
    value: f32,
    _ramp: [u32; 2],
}
const IMMEDIATE: u32 = 1;

unsafe extern "C-unwind" {
    fn AudioUnitScheduleParameters(unit: AudioUnit, events: *const ParameterEvent, count: u32) -> i32;
    safe fn pthread_self() -> *mut c_void;
}

/// "aumu dls  appl": type, subtype and maker. Codes are any four bytes, so those
/// that would not survive in a file name are written as %XX.
fn format_id(codes: [u32; 3]) -> String {
    use std::fmt::Write as _;
    let mut id = String::new();
    for (index, code) in codes.into_iter().enumerate() {
        if index > 0 { id.push(' '); }
        for byte in code.to_be_bytes() {
            if matches!(byte, b' '..=b'~') && !matches!(byte, b'/' | b'%') {
                id.push(byte.into());
            } else {
                let _ = write!(id, "%{byte:02X}");
            }
        }
    }
    id
}

fn parse_id(id: &str) -> Option<[u32; 3]> {
    let mut bytes = Vec::new();
    let mut rest = id.as_bytes();
    while let Some((&byte, tail)) = rest.split_first() {
        rest = tail;
        if byte != b'%' { bytes.push(byte); continue; }
        let (digits, tail) = rest.split_at_checked(2)?;
        bytes.push(u8::from_str_radix(std::str::from_utf8(digits).ok()?, 16).ok()?);
        rest = tail;
    }
    let bytes: [u8; 14] = bytes.try_into().ok()?;
    let code = |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    (bytes[4] == b' ' && bytes[9] == b' ').then(|| [code(0), code(5), code(10)])
}

/// Units are registered with the system rather than found as files. The rest of
/// the host knows each by a made-up file name, which projects then save as usual.
fn path_for(id: &str) -> PathBuf { format!("{id}.{AU_EXTENSION}").into() }

/// Walk the matching components. A zero subtype or maker matches any.
fn components([kind, subtype, maker]: [u32; 3]) -> impl Iterator<Item = (AudioComponent, AudioComponentDescription)> {
    let mut wanted = AudioComponentDescription {
        componentType: kind, componentSubType: subtype, componentManufacturer: maker,
        componentFlags: 0, componentFlagsMask: 0,
    };
    let mut last: AudioComponent = ptr::null_mut();
    std::iter::from_fn(move || {
        // SAFETY: `last` is null or a component the system returned. Components
        // are never freed; only instances are.
        unsafe {
            last = AudioComponentFindNext(last, NonNull::from(&mut wanted));
            if last.is_null() { return None; }
            let mut found = wanted;
            let status = AudioComponentGetDescription(last, NonNull::from(&mut found));
            Some((status == 0).then_some((last, found)))
        }
    }).flatten()
}

fn codes(found: &AudioComponentDescription) -> [u32; 3] {
    [found.componentType, found.componentSubType, found.componentManufacturer]
}

/// The unit a project names, if this host can use its kind.
fn look_up(id: &str) -> Result<(AudioComponent, AudioComponentDescription), String> {
    let codes = parse_id(id).ok_or("an Audio Unit ID must be three four-character codes")?;
    if !TYPES.contains(&codes[0]) { return Err("this kind of Audio Unit is not an effect or instrument".into()); }
    Ok(components(codes).next().ok_or("this Audio Unit is not installed")?)
}

/// The system sets this flag on version 3 units that have a view.
fn needs_async(found: &AudioComponentDescription) -> bool {
    found.componentFlags & AudioComponentFlags::RequiresAsyncInstantiation.0 != 0
}

/// Whether [`Plugin::load_later`] is the only way to load it.
pub(crate) fn loads_later(id: &str) -> bool { look_up(id).is_ok_and(|(_, found)| needs_async(&found)) }

/// Every registered effect and instrument, without running any of their code.
pub(crate) fn installed() -> Vec<PathBuf> {
    TYPES.into_iter().flat_map(|kind| components([kind, 0, 0]))
        .map(|(_, found)| path_for(&format_id(codes(&found)))).collect()
}

/// What the system's own list says about one unit. Runs none of its code.
pub(crate) fn describe(path: &Path) -> Result<Vec<Info>, String> {
    let id = path.file_stem().and_then(|stem| stem.to_str()).unwrap_or_default();
    let (component, found) = parse_id(id).and_then(|codes| components(codes).next())
        .ok_or("this Audio Unit is not installed")?;
    let mut name = ptr::null();
    // SAFETY: the component came from the system, and the name is ours to release.
    let name = unsafe {
        AudioComponentCopyName(component, NonNull::from(&mut name));
        owned_text(name)
    }.unwrap_or_else(|| id.to_owned());
    // The system's convention is "Maker: Unit".
    let (vendor, name) = name.split_once(':').map_or(("", name.as_str()), |(vendor, name)| (vendor.trim(), name.trim()));
    let instrument = found.componentType == kAudioUnitType_MusicDevice;
    Ok(vec![Info {
        id: format_id(codes(&found)), name: name.into(), vendor: vendor.into(), format: AU.into(),
        path: path_for(id), effect: !instrument, instrument,
    }])
}

/// Read and release a string that a "copy" call handed over.
/// # Safety
/// `text` is null or carries a reference this call may consume.
unsafe fn owned_text(text: *const CFString) -> Option<String> {
    Some(unsafe { CFRetained::from_raw(NonNull::new(text.cast_mut())?) }.to_string())
}

/// A unit that [`Instance`] keeps alive for both halves.
#[derive(Clone, Copy)]
struct Unit(AudioUnit);
// SAFETY: the API allows parameters, notes, reset and render from a render
// thread while the owner reads properties. `Instance` outlives the stage.
unsafe impl Send for Unit {}

impl Unit {
    /// # Safety
    /// `T` must be the property's own type, for which `value` is a valid input.
    unsafe fn get<T: Copy>(self, id: u32, scope: u32, element: u32, mut value: T) -> Option<T> {
        let mut size = size_of::<T>() as u32;
        let status = unsafe {
            AudioUnitGetProperty(self.0, id, scope, element, NonNull::from(&mut value).cast(), NonNull::from(&mut size))
        };
        (status == 0 && size as usize == size_of::<T>()).then_some(value)
    }

    /// # Safety
    /// `T` must be the property's own type.
    unsafe fn set<T>(self, id: u32, scope: u32, element: u32, value: &T) -> Result<(), i32> {
        let status = unsafe {
            AudioUnitSetProperty(self.0, id, scope, element, ptr::from_ref(value).cast(), size_of::<T>() as u32)
        };
        if status == 0 { Ok(()) } else { Err(status) }
    }

    fn size(self, id: u32, scope: u32, element: u32) -> usize {
        let mut size = 0;
        // SAFETY: the size is written to a local, and "writable" may be null.
        let status = unsafe { AudioUnitGetPropertyInfo(self.0, id, scope, element, &mut size, ptr::null_mut()) };
        if status == 0 { size as usize } else { 0 }
    }

    fn parameter(self, id: u32) -> Option<f32> {
        let mut value = 0.0;
        // SAFETY: the value is written to a local.
        let status = unsafe { AudioUnitGetParameter(self.0, id, GLOBAL, 0, NonNull::from(&mut value)) };
        (status == 0 && value.is_finite()).then_some(value)
    }

    fn set_parameter(self, id: u32, value: f32, offset: u32) -> i32 {
        // SAFETY: takes plain values.
        unsafe { AudioUnitSetParameter(self.0, id, GLOBAL, 0, value, offset) }
    }

    fn address(self, id: u32) -> AudioUnitParameter {
        AudioUnitParameter { mAudioUnit: self.0, mParameterID: id, mScope: GLOBAL, mElement: 0 }
    }

    fn latency(self, rate: f64) -> u32 {
        // SAFETY: latency is a double, in seconds.
        let seconds = unsafe { self.get(kAudioUnitProperty_Latency, GLOBAL, 0, 0.0_f64) };
        // Infinity and negative values saturate, and the app refuses huge delays.
        seconds.map_or(0, |seconds| (seconds * rate).round() as u32)
    }
}

/// A new unit that has no [`Instance`] yet.
struct Created(Unit);

impl Created {
    fn keep(self) -> Unit {
        let unit = self.0;
        std::mem::forget(self);
        unit
    }
}

impl Drop for Created {
    fn drop(&mut self) {
        // SAFETY: it is still ours alone, and was never initialized.
        unsafe { AudioComponentInstanceDispose(self.0.0) };
    }
}

fn created(unit: AudioUnit, status: i32) -> Result<Created, String> {
    if unit.is_null() { return Err(format!("the Audio Unit could not be created ({status})")); }
    let unit = Created(Unit(unit));
    if status == 0 { Ok(unit) } else { Err(format!("the Audio Unit could not be created ({status})")) }
}

/// Drop something that arrived too late. The system calls back on any thread,
/// possibly in the middle of its own work, so do it later on the main one.
fn discard<T: Send + 'static>(late: Option<T>) {
    if let Some(late) = late { DispatchQueue::main().exec_async(move || drop(late)); }
}

/// Ask for a new unit. `done` hears about it once, on any thread.
fn create_later(component: AudioComponent, apart: bool, done: impl Fn(Result<Created, String>) + Clone + 'static) {
    let block = RcBlock::new(move |unit: AudioUnit, status: i32| match created(unit, status) {
        // Out of process is only a request, and some units refuse it. The
        // default for a version 3 unit is a process of its own all the same.
        Err(_) if apart => create_later(component, false, done.clone()),
        outcome => done(outcome),
    });
    let options = if apart { AudioComponentInstantiationOptions::LoadOutOfProcess } else { AudioComponentInstantiationOptions(0) };
    // SAFETY: components are never freed. The block owns all it uses, and what
    // it shares with this thread is behind a lock.
    unsafe { AudioComponentInstantiate(component, options, &block) };
}

/// What the unit reads from the host while it renders.
struct Feed {
    input: UnsafeCell<Input>,
    // A unit may also ask for the time from its own window, so these are atomic.
    beat: AtomicU64,
    tempo: AtomicU64,
    playing: AtomicBool,
    moved: AtomicBool,
    rate: f64,
}
struct Input {
    samples: [[f32; BLOCK]; 2],
    /// Sample time of the first frame.
    start: f64,
}
// SAFETY: only the audio stage writes `input`, and never during a render call.
// The input callback reads it only inside that call.
unsafe impl Sync for Feed {}

impl Feed {
    fn new(rate: u32) -> Self {
        Self {
            input: UnsafeCell::new(Input { samples: [[0.0; BLOCK]; 2], start: 0.0 }),
            beat: AtomicU64::new(0), tempo: AtomicU64::new(120_f64.to_bits()),
            playing: AtomicBool::new(false), moved: AtomicBool::new(false), rate: rate.into(),
        }
    }

    fn publish(&self, start: Transport) {
        let tempo = if start.bpm > 0.0 { start.bpm } else { 120.0 };
        self.beat.store(start.beat.to_bits(), Ordering::Relaxed);
        self.tempo.store(tempo.to_bits(), Ordering::Relaxed);
        self.moved.store(self.playing.swap(start.playing, Ordering::Relaxed) != start.playing, Ordering::Relaxed);
    }

    fn beat(&self) -> f64 { f64::from_bits(self.beat.load(Ordering::Relaxed)) }
    fn frames_per_beat(&self) -> f64 { self.rate * 60.0 / f64::from_bits(self.tempo.load(Ordering::Relaxed)) }
}

/// Store through a pointer that the caller may have left null.
unsafe fn put<T>(place: *mut T, value: T) {
    if !place.is_null() { unsafe { place.write(value) }; }
}

unsafe extern "C-unwind" fn feed_input(
    feed: NonNull<c_void>, _flags: NonNull<AudioUnitRenderActionFlags>, time: NonNull<AudioTimeStamp>,
    _bus: u32, frames: u32, list: *mut AudioBufferList,
) -> i32 {
    let frames = frames as usize;
    if frames > BLOCK || list.is_null() { return kAudioUnitErr_TooManyFramesToProcess; }
    // SAFETY: the unit calls this during render with its own valid list. Raw
    // pointers throughout, since an in-place effect may write over our samples.
    unsafe {
        let input = feed.cast::<Feed>().as_ref().input.get();
        // A unit may ask for a block in slices, each with its own sample time.
        let ahead = (time.as_ref().mSampleTime - (*input).start).max(0.0) as usize;
        let from = ahead.min(BLOCK - frames);
        let buffers = (&raw mut (*list).mBuffers).cast::<AudioBuffer>();
        for index in 0..(*list).mNumberBuffers as usize {
            let buffer = buffers.add(index);
            let source = (&raw mut (*input).samples[index.min(1)]).cast::<f32>().add(from);
            if (*buffer).mData.is_null() {
                (*buffer).mData = source.cast();
            } else {
                let room = (*buffer).mDataByteSize as usize / size_of::<f32>();
                ptr::copy(source, (*buffer).mData.cast(), frames.min(room));
            }
            (*buffer).mDataByteSize = (frames * size_of::<f32>()) as u32;
        }
    }
    0
}

unsafe extern "C-unwind" fn beat_and_tempo(feed: *mut c_void, beat: *mut f64, tempo: *mut f64) -> i32 {
    // SAFETY: `feed` is the pointer given with this callback. Results are optional.
    unsafe {
        let feed = &*feed.cast::<Feed>();
        put(beat, feed.beat());
        put(tempo, f64::from_bits(feed.tempo.load(Ordering::Relaxed)));
    }
    0
}

unsafe extern "C-unwind" fn musical_time(
    feed: *mut c_void, to_next_beat: *mut u32, numerator: *mut f32, denominator: *mut u32, bar_start: *mut f64,
) -> i32 {
    // SAFETY: as above.
    unsafe {
        let feed = &*feed.cast::<Feed>();
        let beat = feed.beat();
        put(to_next_beat, ((beat.ceil() - beat) * feed.frames_per_beat()).round() as u32);
        put(numerator, 4.0);
        put(denominator, 4);
        put(bar_start, (beat / 4.0).floor() * 4.0);
    }
    0
}

unsafe extern "C-unwind" fn transport_state(
    feed: *mut c_void, playing: *mut u8, changed: *mut u8, sample: *mut f64,
    cycling: *mut u8, cycle_start: *mut f64, cycle_end: *mut f64,
) -> i32 {
    // SAFETY: as above.
    unsafe {
        let feed = &*feed.cast::<Feed>();
        put(playing, feed.playing.load(Ordering::Relaxed).into());
        put(changed, feed.moved.load(Ordering::Relaxed).into());
        put(sample, feed.beat() * feed.frames_per_beat());
        put(cycling, 0);
        put(cycle_start, 0.0);
        put(cycle_end, 0.0);
    }
    0
}

unsafe extern "C-unwind" fn transport_state_2(
    feed: *mut c_void, playing: *mut u8, recording: *mut u8, changed: *mut u8, sample: *mut f64,
    cycling: *mut u8, cycle_start: *mut f64, cycle_end: *mut f64,
) -> i32 {
    // SAFETY: as above.
    unsafe {
        put(recording, 0);
        transport_state(feed, playing, changed, sample, cycling, cycle_start, cycle_end)
    }
}

/// Which half of the host is calling into the unit.
#[derive(Clone, Copy)]
enum Caller { Audio, Owner }

/// What the unit tells the host, from whichever thread it happens on.
#[derive(Default)]
struct Handler {
    edits: Edits,
    dirty: AtomicBool,
    latency: AtomicBool,
    params: AtomicBool,
    /// Threads now changing the unit on the host's behalf. Some units announce
    /// such changes as if the user had made them, so what they say is ignored.
    busy: [AtomicPtr<c_void>; 2],
}

impl Handler {
    fn quietly<R>(&self, caller: Caller, call: impl FnOnce() -> R) -> R {
        let busy = &self.busy[caller as usize];
        busy.store(pthread_self(), Ordering::Relaxed);
        let result = call();
        busy.store(ptr::null_mut(), Ordering::Relaxed);
        result
    }
    fn is_echo(&self) -> bool {
        let thread = pthread_self();
        self.busy.iter().any(|busy| busy.load(Ordering::Relaxed) == thread)
    }
}

unsafe extern "C-unwind" fn parameter_changed(
    handler: *mut c_void, _object: *mut c_void, parameter: NonNull<AudioUnitParameter>, value: f32,
) {
    // SAFETY: `Instance` disposes of the listener before it drops the handler.
    let (handler, id) = unsafe { (&*handler.cast::<Handler>(), parameter.as_ref().mParameterID) };
    if handler.is_echo() || !value.is_finite() { return; }
    handler.dirty.store(true, Ordering::Release);
    handler.edits.enqueue(id, value.into(), true);
}

unsafe extern "C-unwind" fn property_changed(handler: NonNull<c_void>, _unit: AudioUnit, id: u32, _scope: u32, _element: u32) {
    // SAFETY: `Instance` disposes of the unit before it drops the handler.
    let handler = unsafe { handler.cast::<Handler>().as_ref() };
    match id {
        kAudioUnitProperty_Latency => &handler.latency,
        kAudioUnitProperty_PresentPreset => &handler.dirty,
        _ => &handler.params,
    }.store(true, Ordering::Release);
}

struct Instance {
    unit: Unit,
    listener: AUParameterListenerRef,
    initialized: bool,
    // The unit holds plain pointers to these two, so they go last.
    handler: Arc<Handler>,
    feed: Arc<Feed>,
}

impl Instance {
    fn new(unit: Created, rate: u32) -> Self {
        Self {
            unit: unit.keep(), listener: ptr::null_mut(), initialized: false,
            handler: Arc::default(), feed: Arc::new(Feed::new(rate)),
        }
    }

    /// Settle formats and initialize. Returns the main channels in and out.
    fn configure(&mut self, kind: u32, rate: u32, offline: bool) -> Result<(usize, usize), String> {
        if rate == 0 { return Err("the sample rate must be nonzero".into()); }
        let unit = self.unit;
        // SAFETY (whole block): each value has its property's documented type,
        // and `feed` outlives the unit, which is not yet initialized.
        unsafe {
            let count = |scope| unit.get(kAudioUnitProperty_ElementCount, scope, 0, 0_u32).unwrap_or(0).min(MAX_BUSES);
            let (inputs, outputs) = (count(INPUT), count(OUTPUT));
            if outputs == 0 { return Err("the Audio Unit has no audio output".into()); }
            // Buses left unconnected should still agree on the rate. A refusal
            // on the main ones shows up below.
            for (scope, buses) in [(INPUT, inputs), (OUTPUT, outputs)] {
                for bus in 0..buses {
                    let _ = unit.set(kAudioUnitProperty_SampleRate, scope, bus, &f64::from(rate));
                }
            }
            if let Err(status) = unit.set(kAudioUnitProperty_MaximumFramesPerSlice, GLOBAL, 0, &(BLOCK as u32)) {
                let room = unit.get(kAudioUnitProperty_MaximumFramesPerSlice, GLOBAL, 0, 0_u32).unwrap_or(0);
                if (room as usize) < BLOCK { return Err(format!("the Audio Unit refused the block size ({status})")); }
            }
            // Both are optional: a unit without them just does not care.
            if offline { let _ = unit.set(kAudioUnitProperty_OfflineRender, GLOBAL, 0, &1_u32); }
            let user = Arc::as_ptr(&self.feed).cast_mut().cast::<c_void>();
            let _ = unit.set(kAudioUnitProperty_HostCallbacks, GLOBAL, 0, &HostCallbackInfo {
                hostUserData: user,
                beatAndTempoProc: Some(beat_and_tempo),
                musicalTimeLocationProc: Some(musical_time),
                transportStateProc: Some(transport_state),
                transportStateProc2: Some(transport_state_2),
            });
            // An instrument's input may be a sidechain that wants something else.
            const LAYOUTS: [(u32, u32); 5] = [(2, 2), (1, 2), (1, 1), (0, 2), (0, 1)];
            let layouts = if inputs == 0 { &LAYOUTS[3..] }
                else if kind == kAudioUnitType_MusicDevice { &LAYOUTS[..] } else { &LAYOUTS[..3] };
            let mut refusal = 0;
            for &(input, output) in layouts {
                // Units check the pair as a whole only when they initialize.
                let ready = (|| {
                    if input > 0 {
                        unit.set(kAudioUnitProperty_StreamFormat, INPUT, 0, &stream_format(rate, input))?;
                        unit.set(kAudioUnitProperty_SetRenderCallback, INPUT, 0, &AURenderCallbackStruct {
                            inputProc: Some(feed_input), inputProcRefCon: user,
                        })?;
                    }
                    unit.set(kAudioUnitProperty_StreamFormat, OUTPUT, 0, &stream_format(rate, output))?;
                    match AudioUnitInitialize(unit.0) { 0 => Ok(()), status => Err(status) }
                })();
                match ready {
                    Ok(()) => {
                        self.initialized = true;
                        return Ok((input as usize, output as usize));
                    }
                    Err(status) => refusal = status,
                }
            }
            Err(format!("the Audio Unit accepts neither stereo nor mono at {rate} Hz ({refusal})"))
        }
    }

    /// Hear about changes made in the unit's window or by the unit itself.
    fn listen(&mut self, params: &[Param]) {
        let handler = NonNull::from(&*self.handler).cast::<c_void>();
        // SAFETY: the callbacks match their pointer, which outlives both the
        // listener and the unit. A zero interval calls back at once on the thread
        // that made the change, so no run loop has to be turning, and mouse
        // tracking cannot hold changes back until the button is released.
        unsafe {
            for id in [kAudioUnitProperty_Latency, kAudioUnitProperty_PresentPreset,
                kAudioUnitProperty_ParameterList, kAudioUnitProperty_ParameterInfo] {
                AudioUnitAddPropertyListener(self.unit.0, id, Some(property_changed), handler.as_ptr());
            }
            if AUListenerCreate(Some(parameter_changed), handler, None, None, 0.0, NonNull::from(&mut self.listener)) != 0 {
                self.listener = ptr::null_mut();
                return;
            }
            for param in params.iter().filter(|p| !p.read_only) {
                let mut address = self.unit.address(param.id.get());
                AUListenerAddParameter(self.listener, handler.as_ptr(), NonNull::from(&mut address));
            }
        }
    }

    /// Change a knob from the owner thread, and tell the unit's window.
    fn turn(&self, id: u32, value: f32) {
        let mut address = self.unit.address(id);
        self.handler.quietly(Caller::Owner, || {
            // SAFETY: the listener is ours or null. Naming it and its object as
            // the sender keeps the change from coming straight back.
            unsafe {
                AUParameterSet(self.listener, Arc::as_ptr(&self.handler).cast_mut().cast(),
                    NonNull::from(&mut address), value, 0)
            }
        });
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        if self.unit.size(kAudioUnitProperty_ClassInfo, GLOBAL, 0) == 0 { return Ok(None); }
        // SAFETY: the property hands over one reference to a property list.
        let list = unsafe {
            self.unit.get(kAudioUnitProperty_ClassInfo, GLOBAL, 0, ptr::null::<CFPropertyList>())
                .and_then(|list| NonNull::new(list.cast_mut())).map(|list| CFRetained::from_raw(list))
        }.ok_or("the Audio Unit did not give its settings")?;
        // SAFETY: a valid property list, with no error object wanted.
        let data = unsafe {
            CFPropertyListCreateData(None, Some(&list), CFPropertyListFormat::BinaryFormat_v1_0, 0, ptr::null_mut())
        };
        Ok(Some(data.ok_or("the Audio Unit's settings cannot be stored")?.to_vec()))
    }

    fn restore_state(&self, bytes: &[u8]) -> Result<(), String> {
        let data = CFData::from_bytes(bytes);
        // SAFETY: immutable by default, with neither format nor error wanted.
        let list = unsafe { CFPropertyListCreateWithData(None, Some(&data), 0, ptr::null_mut(), ptr::null_mut()) }
            .filter(|list| list.downcast_ref::<CFDictionary>().is_some())
            .ok_or("the saved Audio Unit settings are damaged")?;
        // SAFETY: the property is a reference; the unit keeps its own if it needs one.
        unsafe { self.unit.set(kAudioUnitProperty_ClassInfo, GLOBAL, 0, &CFRetained::as_ptr(&list)) }
            .map_err(|status| format!("the Audio Unit refused its saved settings ({status})"))
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // SAFETY: the stage and editor are gone by now, and each is ended once.
        unsafe {
            if !self.listener.is_null() { AUListenerDispose(self.listener); }
            if self.initialized { AudioUnitUninitialize(self.unit.0); }
            AudioComponentInstanceDispose(self.unit.0);
        }
    }
}

fn stream_format(rate: u32, channels: u32) -> AudioStreamBasicDescription {
    // With separate buffers, the sizes describe a single channel.
    AudioStreamBasicDescription {
        mSampleRate: rate.into(), mFormatID: kAudioFormatLinearPCM,
        mFormatFlags: kAudioFormatFlagsNativeFloatPacked | kAudioFormatFlagIsNonInterleaved,
        mBytesPerPacket: 4, mFramesPerPacket: 1, mBytesPerFrame: 4,
        mChannelsPerFrame: channels, mBitsPerChannel: 32, mReserved: 0,
    }
}

/// How to word one parameter's values, and whether they may change mid-block.
struct Wording {
    own_text: bool,
    labels: Vec<String>,
    unit: String,
    ramps: bool,
}

fn read_params(unit: Unit) -> (Vec<Param>, Vec<Wording>) {
    let mut ids = vec![0_u32; (unit.size(kAudioUnitProperty_ParameterList, GLOBAL, 0) / 4).min(MAX_PARAMS)];
    let mut size = (ids.len() * 4) as u32;
    let mut groups = BTreeMap::new();
    let mut result = (Vec::new(), Vec::new());
    if ids.is_empty() { return result; }
    // SAFETY: the buffer and its size match.
    let status = unsafe {
        AudioUnitGetProperty(unit.0, kAudioUnitProperty_ParameterList, GLOBAL, 0,
            NonNull::from(&mut ids[0]).cast(), NonNull::from(&mut size))
    };
    if status != 0 { return result; }
    ids.truncate(size as usize / 4);
    for id in ids {
        // SAFETY: all zeroes is an empty description, with no strings.
        let info: Option<AudioUnitParameterInfo> = unsafe { unit.get(kAudioUnitProperty_ParameterInfo, GLOBAL, id, zeroed()) };
        let Some(info) = info else { continue };
        let has = |flag: AudioUnitParameterOptions| info.flags.0 & flag.0 != 0;
        let mut name = String::new();
        if has(AudioUnitParameterOptions::Flag_HasCFNameString) {
            if let Some(text) = NonNull::new(info.cfNameString.cast_mut()) {
                // SAFETY: a valid string, whose reference is ours only if the flag says so.
                let text = unsafe {
                    if has(AudioUnitParameterOptions::Flag_CFNameRelease) { CFRetained::from_raw(text) } else { CFRetained::retain(text) }
                };
                name = text.to_string();
            }
        }
        if name.is_empty() {
            let bytes: Vec<u8> = info.name.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
            name = String::from_utf8_lossy(&bytes).into_owned();
        }
        // The host reserves the last ID, as the API does for "any parameter".
        let Some(clap_id) = ClapId::from_raw(id) else { continue };
        let (min, max) = (f64::from(info.minValue), f64::from(info.maxValue));
        if !(min < max && min.is_finite() && max.is_finite()) { continue; }
        let default = f64::from(info.defaultValue);
        let read_only = !has(AudioUnitParameterOptions::Flag_IsWritable) || has(AudioUnitParameterOptions::Flag_MeterReadOnly);
        let clump = if has(AudioUnitParameterOptions::Flag_HasClump) { info.clumpID } else { kAudioUnitClumpID_System };
        let group = if clump == kAudioUnitClumpID_System { String::new() } else {
            groups.entry(clump).or_insert_with(|| {
                let ask = AudioUnitParameterNameInfo {
                    inID: clump, inDesiredLength: kAudioUnitParameterName_Full, outName: ptr::null(),
                };
                // SAFETY: the property fills in a name for us to release.
                unsafe { unit.get(kAudioUnitProperty_ParameterClumpName, GLOBAL, 0, ask).and_then(|told| owned_text(told.outName)) }
                    .unwrap_or_default()
            }).clone()
        };
        let stepped = matches!(info.unit, AudioUnitParameterUnit::Indexed | AudioUnitParameterUnit::Boolean);
        let own_text = has(AudioUnitParameterOptions::Flag_ValuesHaveStrings);
        let labels = if info.unit == AudioUnitParameterUnit::Boolean { vec!["Off".into(), "On".into()] }
            else if stepped { value_labels(unit, id) } else { Vec::new() };
        result.1.push(Wording { own_text, labels, unit: unit_name(&info), ramps: has(AudioUnitParameterOptions::Flag_CanRamp) });
        result.0.push(Param {
            id: clap_id,
            modulatable: !read_only && !has(AudioUnitParameterOptions::Flag_NonRealTime),
            per_voice: false, name, group, min, max,
            default: if default.is_finite() { default.clamp(min, max) } else { min },
            stepped, read_only,
        });
    }
    result
}

fn value_labels(unit: Unit, id: u32) -> Vec<String> {
    // SAFETY: the property hands over one reference to an array of strings.
    unsafe {
        unit.get(kAudioUnitProperty_ParameterValueStrings, GLOBAL, id, ptr::null::<CFArray<CFString>>())
            .and_then(|array| NonNull::new(array.cast_mut())).map(|array| CFRetained::from_raw(array))
    }.map_or_else(Vec::new, |array| array.iter().map(|text| text.to_string()).collect())
}

fn unit_name(info: &AudioUnitParameterInfo) -> String {
    match info.unit {
        AudioUnitParameterUnit::Percent | AudioUnitParameterUnit::EqualPowerCrossfade => "%",
        AudioUnitParameterUnit::Seconds => "s",
        AudioUnitParameterUnit::Milliseconds => "ms",
        AudioUnitParameterUnit::SampleFrames => "samples",
        AudioUnitParameterUnit::Phase | AudioUnitParameterUnit::Degrees => "°",
        AudioUnitParameterUnit::Rate => "×",
        AudioUnitParameterUnit::Hertz => "Hz",
        AudioUnitParameterUnit::Cents | AudioUnitParameterUnit::AbsoluteCents => "cents",
        AudioUnitParameterUnit::RelativeSemiTones => "semitones",
        AudioUnitParameterUnit::Decibels => "dB",
        AudioUnitParameterUnit::BPM => "BPM",
        AudioUnitParameterUnit::Beats => "beats",
        AudioUnitParameterUnit::Octaves => "octaves",
        AudioUnitParameterUnit::Meters => "m",
        // SAFETY: only set for custom units, and still owned by the unit.
        AudioUnitParameterUnit::CustomUnit => return unsafe { info.unitName.as_ref() }.map(|name| name.to_string()).unwrap_or_default(),
        _ => "",
    }.into()
}

/// The owner-thread half of an Audio Unit.
pub struct Plugin {
    /// First, so that a window closes before its unit does.
    editor: Option<editor::Editor>,
    /// The unit's view on its way, and the window title to show it under.
    view: Option<(Pending<editor::Controller>, String)>,
    own_controller: bool,
    instance: Instance,
    retired: rtrb::Consumer<Box<Stage>>,
    pub(crate) updates: crate::curve_update::Writer<u32>,
    feedback: rtrb::Consumer<(f64, u32, f64)>,
    applied: Arc<AtomicU64>,
    routes: Routes,
    held: Arc<AtomicU64>,
    params: Vec<Param>,
    wording: Vec<Wording>,
    pub(crate) takes_notes: bool,
    pub(crate) lanes: Arc<AtomicU8>,
    failed: Arc<AtomicBool>,
    alive: Arc<()>,
    rate: u32,
    latency: u32,
    restart: bool,
}

impl Plugin {
    pub fn load(id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        let (component, found) = look_up(id)?;
        let mut unit = ptr::null_mut();
        // SAFETY: creating a unit runs its code. The user chose to load it.
        let status = unsafe { AudioComponentInstanceNew(component, NonNull::from(&mut unit)) };
        Self::set_up(created(unit, status)?, &found, state, edits, rate, offline)
    }

    /// Start loading a unit that the system creates in its own time. The result
    /// is to be called on this thread until it gives an outcome.
    pub fn load_later(
        id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool,
    ) -> Result<Box<dyn FnMut() -> Option<Result<(Self, Stage), String>>>, String> {
        let (component, found) = look_up(id)?;
        let (completion, mut pending) = pair(LOAD_LIMIT);
        let completion = Arc::new(completion);
        create_later(component, true, move |outcome| discard(completion.finish(outcome)));
        let (state, edits) = (state.map(<[u8]>::to_vec), edits.to_vec());
        Ok(Box::new(move || Some(pending.poll()?
            .and_then(|unit| Self::set_up(unit, &found, state.as_deref(), &edits, rate, offline)))))
    }

    fn set_up(
        unit: Created, found: &AudioComponentDescription, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool,
    ) -> Result<(Self, Stage), String> {
        let kind = found.componentType;
        let mut instance = Instance::new(unit, rate);
        if let Some(state) = state { instance.restore_state(state)?; }
        let channels = instance.configure(kind, rate, offline)?;
        let unit = instance.unit;
        let (params, wording) = read_params(unit);
        for &(raw, value) in edits {
            ClapId::from_raw(raw).ok_or("invalid Audio Unit parameter ID")?;
            if !value.is_finite() { return Err("invalid Audio Unit parameter value".into()); }
            let status = unit.set_parameter(raw, value as f32, 0);
            if status != 0 { return Err(format!("Audio Unit parameter restore failed for {raw} ({status})")); }
        }
        let base = params.iter().map(|param| {
            let value = unit.parameter(param.id.get()).map_or(param.default, f64::from);
            Base { id: param.id.get(), value: value.clamp(param.min, param.max), min: param.min, max: param.max }
        }).collect();
        let latency = unit.latency(rate.into());

        // The unit has these values already, so they count as played. They stay
        // listed for a unit that cannot save its settings.
        let sent = edits.len() as u64;
        let mut values: BTreeMap<_, _> = edits.iter().zip(1..).map(|(&(id, value), seq)| (id, (seq, value))).collect();
        for param in params.iter().filter(|p| !p.read_only) { values.entry(param.id.get()).or_insert((0, 0.0)); }
        let (changes, receiver) = rtrb::RingBuffer::new(MAX_CHANGES);
        *instance.handler.edits.0.lock().map_err(|_| "Audio Unit edit queue unavailable")? =
            Some(EditWriter { changes, sent, values });
        if !offline { instance.listen(&params); }

        let (sender, retired) = rtrb::RingBuffer::new(1);
        let (updates, reader) = crate::curve_update::pair();
        let (tx, feedback) = rtrb::RingBuffer::new(1024);
        let routes = Routes::default();
        let mut ramps: Vec<_> = params.iter().zip(&wording).filter(|(_, w)| w.ramps).map(|(p, _)| p.id.get()).collect();
        ramps.sort_unstable();
        let stage = Stage {
            unit,
            automation: Automation::new(base, rate, receiver, routes.clone(), reader, tx),
            sink: Sink {
                unit, ramps, scheduled: Vec::with_capacity(EVENTS), direct: Vec::with_capacity(EVENTS),
            },
            handler: Arc::clone(&instance.handler), feed: Arc::clone(&instance.feed),
            takes_notes: kind != kAudioUnitType_Effect, notes: Notes::new(), lanes: Arc::default(),
            channels, output: Box::new([[0.0; BLOCK]; 2]), ready: [[0.0; 2]; BLOCK], filled: 0, time: 0.0,
            applied: Arc::new(AtomicU64::new(sent)), held: Arc::new(AtomicU64::new(u64::MAX)),
            running: true, failed: Arc::default(), _alive: Arc::default(),
            latency: latency.saturating_add(BLOCK as u32), retirement: Some(sender),
        };
        Ok((Self {
            editor: None, view: None, own_controller: needs_async(found), instance, retired, updates, feedback, routes, params, wording, rate, latency, restart: false,
            applied: Arc::clone(&stage.applied), held: Arc::clone(&stage.held), lanes: Arc::clone(&stage.lanes),
            takes_notes: stage.takes_notes, failed: Arc::clone(&stage.failed), alive: Arc::clone(&stage._alive),
        }, stage))
    }

    pub fn editor_change(&mut self) -> Option<(f64, u32, f64)> { self.feedback.pop().ok() }
    pub fn params(&self) -> &[Param] { &self.params }

    /// The parameter that CV is moving, with the base value it will return to.
    /// The unit itself only knows the moved value.
    fn held(&self) -> Option<(u32, f64)> {
        let held = self.held.load(Ordering::Acquire);
        (held != u64::MAX).then(|| ((held >> 32) as u32, f64::from(f32::from_bits(held as u32))))
    }

    pub fn value(&mut self, index: usize) -> Option<f64> {
        let id = self.params.get(index)?.id.get();
        if let Some((_, base)) = self.held().filter(|(held, _)| *held == id) {
            let pending = self.instance.handler.edits.pending(self.applied.load(Ordering::Acquire)).ok()?;
            return Some(pending.iter().find(|(edited, _)| *edited == id).map_or(base, |&(_, value)| value));
        }
        self.instance.unit.parameter(id).map(f64::from)
    }

    pub fn value_text(&mut self, index: usize, value: f64) -> Option<String> {
        let (param, wording) = (self.params.get(index)?, self.wording.get(index)?);
        if !value.is_finite() { return None; }
        if wording.own_text {
            let mut value = value as f32;
            let ask = AudioUnitParameterStringFromValue {
                inParamID: param.id.get(), inValue: NonNull::from(&mut value), outString: ptr::null(),
            };
            // SAFETY: the value outlives the call, which hands over a string.
            let text = unsafe {
                self.instance.unit.get(kAudioUnitProperty_ParameterStringFromValue, GLOBAL, 0, ask)
                    .and_then(|told| owned_text(told.outString))
            };
            if text.is_some() { return text; }
        }
        if let Some(label) = wording.labels.get((value - param.min).round() as usize) { return Some(label.clone()); }
        let digits = if param.stepped { 0 } else if value.abs() < 10.0 { 2 } else if value.abs() < 1000.0 { 1 } else { 0 };
        Some(format!("{value:.digits$} {}", wording.unit).trim_end().to_owned())
    }

    /// Set the unit at once, and tell the audio thread the new base value.
    pub fn set(&mut self, index: usize, value: f64) -> bool {
        let Some(param) = self.params.get(index) else { return false };
        if !value.is_finite() || param.read_only { return false; }
        let (id, value) = (param.id.get(), value.clamp(param.min, param.max));
        if !self.instance.handler.edits.enqueue(id, value, false) { return false; }
        // While CV moves this one, the audio thread adds the two together.
        if self.held().is_none_or(|(held, _)| held != id) { self.instance.turn(id, value as f32); }
        true
    }

    pub fn audition(&self, target: Option<(u32, f32, f32)>) -> bool { self.routes.audition(&self.params, target) }
    pub fn modulate(&self, target: Option<(u32, f32)>) -> bool { self.routes.modulate(&self.params, target) }

    /// The unit saves whatever its parameters are right now, so one that CV is
    /// moving is listed again with its base value, to be put back on load.
    pub fn snapshot(&mut self) -> Result<(Option<Vec<u8>>, Vec<(u32, f64)>), String> {
        let applied = self.applied.load(Ordering::Acquire);
        let before = self.held();
        let state = self.instance.save_state()?;
        let mut edits = self.instance.handler.edits.pending(if state.is_some() { applied } else { 0 })?;
        for (id, base) in [before, self.held()].into_iter().flatten() {
            if !edits.iter().any(|(edited, _)| *edited == id) { edits.push((id, base)); }
        }
        Ok((state, edits))
    }

    #[cfg(test)]
    pub(crate) fn save(&mut self) -> Result<Option<Vec<u8>>, String> { self.instance.save_state() }

    pub fn collect_retired(&mut self) -> bool {
        if !self.retired.is_abandoned() { return false; }
        drop(self.retired.pop());
        !self.stage_alive()
    }

    /// Follow the window and whatever the unit announced since the last call.
    pub fn idle(&mut self) -> bool {
        if self.editor.as_ref().is_some_and(|editor| !editor.run()) { self.close_editor(); }
        if let Some((controller, title)) = self.view.as_mut().and_then(|(view, title)| Some((view.poll()?, std::mem::take(title)))) {
            self.view = None;
            // Without a view of its own, it still gets the system's plain one.
            self.editor = editor::Editor::open(self.instance.unit, &title, controller.ok()).ok();
        }
        let handler = &self.instance.handler;
        if handler.latency.swap(false, Ordering::AcqRel) {
            self.restart |= self.instance.unit.latency(self.rate.into()) != self.latency;
        }
        if handler.params.swap(false, Ordering::AcqRel) {
            let (params, wording) = read_params(self.instance.unit);
            // The audio thread knows the old IDs and ranges until a reload.
            let same = |(a, b): (&Param, &Param)| (a.id, a.min, a.max, a.read_only) == (b.id, b.min, b.max, b.read_only);
            if params.len() == self.params.len() && params.iter().zip(&self.params).all(same) {
                (self.params, self.wording) = (params, wording);
            } else {
                self.restart = true;
            }
        }
        handler.dirty.swap(false, Ordering::AcqRel)
    }

    /// A unit without a window of its own gets the system's plain one.
    pub fn has_editor(&self) -> bool { crate::window::AVAILABLE }
    pub fn open_editor(&mut self, title: &str) -> Result<(), String> {
        if self.editor_open() { return Ok(()); }
        if self.own_controller {
            // Its view comes from another process, and `idle` shows it.
            if let Some(view) = editor::request(self.instance.unit) {
                self.view = Some((view, title.into()));
                return Ok(());
            }
        }
        self.editor = Some(editor::Editor::open(self.instance.unit, title, None)?);
        Ok(())
    }
    pub fn editor_open(&self) -> bool { self.editor.is_some() || self.view.is_some() }
    pub fn close_editor(&mut self) { (self.editor, self.view) = (None, None); }

    pub fn wants_restart(&self) -> bool { self.restart }
    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    pub fn latency(&self) -> u32 { self.latency.saturating_add(BLOCK as u32) }
    pub fn stage_alive(&self) -> bool { Arc::strong_count(&self.alive) > 1 }
}

/// Changes collected per block before they are handed over early.
const EVENTS: usize = 1024;

/// Carries one block's parameter values to the unit.
struct Sink {
    unit: Unit,
    /// Sorted IDs of the parameters that may change inside a block.
    ramps: Vec<u32>,
    scheduled: Vec<ParameterEvent>,
    direct: Vec<(u32, u32, f32)>,
}

impl Sink {
    fn ramps(&self, id: u32) -> bool { self.ramps.binary_search(&id).is_ok() }

    fn schedule(&mut self, id: u32, offset: u32, value: f32) {
        self.scheduled.push(ParameterEvent {
            scope: GLOBAL, element: 0, parameter: id, kind: IMMEDIATE, offset, value, _ramp: [0; 2],
        });
    }

    fn flush(&mut self) {
        // The scheduling call is only worth it for changes inside the block. A
        // unit that refuses it still gets every value, just not at its frame.
        let inside = self.scheduled.iter().any(|event| event.offset > 0);
        // SAFETY: the events are laid out as the API expects, and read at once.
        let taken = inside && unsafe {
            AudioUnitScheduleParameters(self.unit.0, self.scheduled.as_ptr(), self.scheduled.len() as u32)
        } == 0;
        if !taken {
            for event in &self.scheduled { self.unit.set_parameter(event.parameter, event.value, event.offset); }
        }
        for &(id, offset, value) in &self.direct { self.unit.set_parameter(id, value, offset); }
        self.scheduled.clear();
        self.direct.clear();
    }
}

impl Points for Sink {
    fn add(&mut self, id: u32, frame: usize, value: f64) -> bool {
        if self.scheduled.len() + 2 > EVENTS || self.direct.len() == EVENTS { self.flush(); }
        let (offset, value) = (frame as u32, value as f32);
        if !self.ramps(id) {
            self.direct.push((id, offset, value));
            return true;
        }
        // Units commonly take on a scheduled value at once and then go back over
        // the block, so say what the frames before the first change should use.
        if offset > 0 && !self.scheduled.iter().rev().any(|event| event.parameter == id) {
            if let Some(before) = self.unit.parameter(id) { self.schedule(id, 0, before); }
        }
        self.schedule(id, offset, value);
        true
    }
    /// The unit had this value before the audio thread heard of it.
    fn edit(&mut self, _id: u32, _value: f64) -> bool { true }
    /// Without scheduling, the last value would win anyway: send one per block.
    fn sweep(&mut self, id: u32, frame: usize, value: f64) -> bool {
        (frame > 0 && !self.ramps(id)) || self.add(id, frame, value)
    }
}

/// An `AudioBufferList` with room for two channels.
#[repr(C)]
struct StereoList {
    count: u32,
    buffers: [AudioBuffer; 2],
}

/// The audio-thread half of an Audio Unit.
pub struct Stage {
    unit: Unit,
    automation: Automation,
    sink: Sink,
    handler: Arc<Handler>,
    feed: Arc<Feed>,
    takes_notes: bool,
    notes: Notes,
    pub(crate) lanes: Arc<AtomicU8>,
    /// Main channels in (perhaps none) and out.
    channels: (usize, usize),
    output: Box<[[f32; BLOCK]; 2]>,
    ready: [[f32; 2]; BLOCK],
    filled: usize,
    /// Always grows, even across a seek: a unit may skip a time it has rendered.
    time: f64,
    applied: Arc<AtomicU64>,
    held: Arc<AtomicU64>,
    running: bool,
    failed: Arc<AtomicBool>,
    _alive: Arc<()>,
    latency: u32,
    retirement: Option<rtrb::Producer<Box<Stage>>>,
}

impl Stage {
    pub fn output(&self) -> [f32; 2] { self.ready[self.filled] }
    pub fn takes_notes(&self) -> bool { self.takes_notes }

    /// Report one voice for the frame about to be pushed.
    pub fn play(&mut self, index: usize, voice: Voice) { self.notes.step(self.filled, index, voice); }

    pub fn push_with_cv(&mut self, input: [f32; 2], transport: Transport, volts: f32) {
        self.automation.frame(self.filled, transport, volts);
        // SAFETY: the unit only reads these while `render` is calling it.
        let samples = unsafe { &mut (*self.feed.input.get()).samples };
        let input = if self.channels.0 == 1 { [(input[0] + input[1]) * 0.5; 2] } else { input };
        samples[0][self.filled] = input[0];
        samples[1][self.filled] = input[1];
        self.filled += 1;
        if self.filled == BLOCK {
            self.filled = 0;
            self.run();
        }
    }

    pub fn set_motion(&mut self, points: Vec<(f64, Option<(u32, f32, f32)>)>) -> Result<(), String> {
        self.automation.set_motion(points)
    }
    pub fn add_curve(&mut self, id: ClapId, points: Vec<(f64, f64)>) -> Result<(), String> {
        self.automation.add_curve(id.get(), points)
    }

    fn run(&mut self) {
        self.ready = [[0.0; 2]; BLOCK];
        if !self.failed.load(Ordering::Relaxed) && self.running {
            let handler = Arc::clone(&self.handler);
            if !handler.quietly(Caller::Audio, || self.render()) { self.failed.store(true, Ordering::Relaxed); }
        }
        self.notes.clear();
    }

    fn render(&mut self) -> bool {
        let Some(count) = self.automation.schedule(&mut self.sink) else { return false };
        // Say which parameter is away from its base value before moving it, and
        // stop saying so only once it is back.
        let modulated = self.automation.modulated();
        if let Some((id, base)) = modulated {
            self.held.store((u64::from(id) << 32) | u64::from((base as f32).to_bits()), Ordering::Release);
        }
        self.sink.flush();
        if modulated.is_none() { self.held.store(u64::MAX, Ordering::Release); }
        // The unit has these edits now, whatever becomes of the sound below.
        if count > 0 { self.applied.fetch_add(count, Ordering::Release); }
        if self.takes_notes {
            for (note, [status, key, velocity]) in self.notes.events().iter().filter_map(|note| Some((note, note.midi()?))) {
                // SAFETY: takes plain values, from the thread that renders.
                unsafe { MusicDeviceMIDIEvent(self.unit.0, status.into(), key.into(), velocity.into(), note.frame) };
            }
        }
        self.feed.publish(self.automation.start());
        for channel in self.output.iter_mut() { channel.fill(0.0); }
        let buffer = |channel: &mut [f32; BLOCK]| AudioBuffer {
            mNumberChannels: 1, mDataByteSize: size_of::<[f32; BLOCK]>() as u32, mData: channel.as_mut_ptr().cast(),
        };
        let [left, right] = &mut *self.output;
        let mut list = StereoList { count: self.channels.1 as u32, buffers: [buffer(left), buffer(right)] };
        let mut flags = AudioUnitRenderActionFlags(0);
        // SAFETY: all zeroes is a time stamp with nothing valid yet. The list has
        // the C layout and, like the input it pulls, stays put for this call.
        let status = unsafe {
            (*self.feed.input.get()).start = self.time;
            let mut time: AudioTimeStamp = zeroed();
            time.mSampleTime = self.time;
            time.mFlags = AudioTimeStampFlags::SampleTimeValid;
            AudioUnitRender(self.unit.0, &mut flags, NonNull::from(&mut time), 0, BLOCK as u32,
                NonNull::from(&mut list).cast())
        };
        self.time += BLOCK as f64;
        // The unit is briefly busy on another thread, say loading a preset.
        if status == kAudioUnitErr_CannotDoInCurrentContext { return true; }
        if status != 0 { return false; }
        // A mono main output plays on both sides.
        for side in 0..2 {
            // A unit may point the list at its own memory instead of filling ours.
            let AudioBuffer { mData: data, mDataByteSize: size, .. } = list.buffers[side.min(self.channels.1 - 1)];
            if data.is_null() { continue; }
            let frames = (size as usize / size_of::<f32>()).min(BLOCK);
            // SAFETY: the unit left a buffer of this size, valid until its next call.
            let samples = unsafe { std::slice::from_raw_parts(data.cast::<f32>(), frames) };
            for (out, &sample) in self.ready.iter_mut().zip(samples) {
                out[side] = if sample.is_finite() { sample } else { 0.0 };
            }
        }
        true
    }

    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    pub fn latency(&self) -> u32 { self.latency }

    pub fn reset(&mut self) {
        // Clears tails. Whether it also ends notes is up to the unit, so let go of them too.
        self.notes.release_all();
        // SAFETY: called between renders, on the thread that renders.
        self.handler.quietly(Caller::Audio, || unsafe { AudioUnitReset(self.unit.0, GLOBAL, 0) });
        self.filled = 0;
        self.running = true;
        self.ready.fill([0.0; 2]);
        self.automation.reset();
    }

    pub fn retire(mut self: Box<Self>) {
        self.stop();
        let mut sender = self.retirement.take().expect("stage has a return slot");
        assert!(sender.push(self).is_ok());
    }

    /// Stop producing frames. The owner uninitializes and disposes of the unit
    /// after this stage comes back through the retirement queue.
    pub fn stop(&mut self) { self.running = false; }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_readable_and_survive_odd_codes() {
        let codes = [*b"aumu", *b"dls ", *b"appl"].map(u32::from_be_bytes);
        assert_eq!(format_id(codes), "aumu dls  appl");
        assert_eq!(path_for("aumu dls  appl"), Path::new("aumu dls  appl.audiounit"));
        for codes in [codes, [*b"aufx", *b"a/.%", [0, 0xff, b' ', b'x']].map(u32::from_be_bytes)] {
            let id = format_id(codes);
            assert_eq!(parse_id(&id), Some(codes));
            let path = path_for(&id);
            assert_eq!(path.file_stem().unwrap().to_str(), Some(id.as_str()));
            assert_eq!(crate::format_for_path(&path), Some(AU));
        }
        for bad in ["", "aumu dls appl", "aumu-dls -appl", "aumu dls  appl ", "aumu dls  app%4"] {
            assert_eq!(parse_id(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_change_from_the_units_window_is_heard_recorded_and_saved_but_ours_is_not_echoed() {
        // Apple's own delay, which every Mac has.
        let (mut plugin, mut stage) = Plugin::load("aufx dely appl", None, &[], 48_000, false).unwrap();
        // The wet/dry mix, in percent.
        let id = 0;
        let mix = plugin.params.iter().position(|p| p.id.get() == id).unwrap();
        let mut block = |beat| for _ in 0..BLOCK {
            stage.push_with_cv([0.0; 2], Transport { bpm: 120.0, beat, playing: true }, 0.0);
        };
        assert!(plugin.set(mix, 20.0));
        assert_eq!(plugin.value(mix), Some(20.0));
        block(1.0);
        assert_eq!(plugin.editor_change(), None);
        assert!(!plugin.idle());

        // What a view does when its knob moves.
        let mut address = plugin.instance.unit.address(id);
        let status = unsafe { AUParameterSet(ptr::null_mut(), ptr::null_mut(), NonNull::from(&mut address), 70.0, 0) };
        assert_eq!(status, 0);
        assert!(plugin.idle(), "the project has something to save");
        block(2.0);
        assert_eq!(plugin.editor_change(), Some((2.0, id, 70.0)));
        assert_eq!(plugin.value(mix), Some(70.0));
        assert_eq!(plugin.snapshot().unwrap().1, []);
        assert!(!stage.failed());
        drop(stage);
    }
}
