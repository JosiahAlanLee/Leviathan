// SPDX-License-Identifier: BSD-3-Clause
//! Resource-free VST3 plug-ins for host integration tests.
//! One normalized Gain parameter defaults to 0.5: left is multiplied by the
//! parameter and right by half of it. State, sample-offset automation and
//! modulation are intentionally small and deterministic so the host can test
//! them without conflating the saved base value with processed output gain.
//!
//! A second class, "Leviathan Awkward Test Gain", sounds the same but behaves
//! like shipping plug-ins the host once refused or restored wrongly: extra
//! buses, refused optional calls, an out-of-range default, a controller with no
//! saved state, and controller edits that reach the processor only as
//! parameter changes. On Linux it also has an editor with nothing to draw: once
//! attached, a timer asks for a resize, and the resize moves the Gain knob.
//!
//! "Leviathan Mono Test Gain" insists on one channel each way, and
//! "Leviathan Test Synth" (see `synth`) plays notes.
#![allow(non_snake_case)]

use std::ffi::{c_char, c_void};
use std::slice;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use vst3::Steinberg::Vst::{
    BusDirections_, BusInfo, BusInfo_, BusTypes_, IAudioProcessor, IAudioProcessorTrait,
    IComponent, IComponentHandler, IComponentHandlerTrait, IComponentTrait, IEditController, IEditControllerTrait,
    IParameterChanges, IParameterChangesTrait, IParamValueQueueTrait,
    MediaTypes_, ParameterInfo, ParameterInfo_, ProcessData, ProcessSetup, RestartFlags_, RoutingInfo,
    SpeakerArr, SpeakerArrangement, String128, SymbolicSampleSizes_,
};
use vst3::Steinberg::{
    FUnknown, IBStream, IBStreamTrait, IPlugView, IPluginBaseTrait, IPluginFactory, IPluginFactory2,
    IPluginFactory2Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2, PFactoryInfo, TUID,
    kInvalidArgument, kNotImplemented, kResultFalse, kResultOk, tresult,
};
use vst3::{uid, Class, ComRef, ComWrapper};

mod synth;
#[cfg(target_os = "linux")]
mod view;

const CID: TUID = uid(0x4C655674, 0x65737447, 0x61696E00, 0x00000001);
const AWKWARD_CID: TUID = uid(0x4C655674, 0x65737447, 0x61696E00, 0x00000002);
const SYNTH_CID: TUID = uid(0x4C655674, 0x65737447, 0x61696E00, 0x00000003);
const MONO_CID: TUID = uid(0x4C655674, 0x65737447, 0x61696E00, 0x00000004);
const GAIN_ID: u32 = 7;
const STATE_MAGIC: &[u8; 8] = b"LVGAIN01";

fn copy_bytes<const N: usize>(source: &str, destination: &mut [c_char; N]) {
    destination.fill(0);
    for (dst, src) in destination.iter_mut().zip(source.bytes()) {
        *dst = src as c_char;
    }
    if let Some(last) = destination.last_mut() {
        *last = 0;
    }
}

fn copy_wide(source: &str, destination: &mut String128) {
    destination.fill(0);
    for (dst, src) in destination.iter_mut().zip(source.encode_utf16()) {
        *dst = src;
    }
    if let Some(last) = destination.last_mut() {
        *last = 0;
    }
}

unsafe fn read_state(stream: *mut IBStream) -> Option<f64> {
    let stream = unsafe { ComRef::from_raw(stream) }?;
    let mut bytes = [0_u8; 16];
    let mut read = 0;
    if unsafe { stream.read(bytes.as_mut_ptr().cast(), bytes.len() as i32, &mut read) } != kResultOk
        || read != bytes.len() as i32
        || &bytes[..8] != STATE_MAGIC
    {
        return None;
    }
    let value = f64::from_bits(u64::from_le_bytes(bytes[8..].try_into().ok()?));
    value.is_finite().then_some(value.clamp(0.0, 1.0))
}

unsafe fn write_state(stream: *mut IBStream, value: f64) -> tresult {
    let Some(stream) = (unsafe { ComRef::from_raw(stream) }) else {
        return kInvalidArgument;
    };
    let mut bytes = [0_u8; 16];
    bytes[..8].copy_from_slice(STATE_MAGIC);
    bytes[8..].copy_from_slice(&value.to_bits().to_le_bytes());
    let mut written = 0;
    let result = unsafe {
        stream.write(bytes.as_ptr() as *mut c_void, bytes.len() as i32, &mut written)
    };
    if result == kResultOk && written == bytes.len() as i32 { kResultOk } else { kResultFalse }
}

struct Gain {
    /// Saved base value. Only the awkward class's process() rewrites it.
    gain: AtomicU64,
    /// Current processing value, including automation and modulation points.
    processed_gain: AtomicU64,
    /// What the awkward class's controller shows.
    shown: Arc<AtomicU64>,
    #[cfg(target_os = "linux")]
    handler: std::sync::Mutex<Option<vst3::ComPtr<IComponentHandler>>>,
    awkward: bool,
    mono: bool,
}

impl Gain {
    fn new(awkward: bool, mono: bool) -> Self {
        let half = || AtomicU64::new(0.5_f64.to_bits());
        Self {
            gain: half(),
            processed_gain: half(),
            shown: Arc::new(half()),
            #[cfg(target_os = "linux")]
            handler: Default::default(),
            awkward,
            mono,
        }
    }

    fn buses(&self) -> i32 {
        if self.awkward { 2 } else { 1 }
    }

    /// Channels on each main bus.
    fn channels(&self) -> i32 {
        if self.mono { 1 } else { 2 }
    }

    /// The value the controller half shows.
    fn controlled(&self) -> f64 {
        if self.awkward { f64::from_bits(self.shown.load(Ordering::Acquire)) } else { self.value() }
    }

    fn set_controlled(&self, value: f64) -> tresult {
        if !value.is_finite() {
            return kInvalidArgument;
        }
        if self.awkward {
            self.shown.store(value.clamp(0.0, 1.0).to_bits(), Ordering::Release);
        } else {
            self.set_value(value);
        }
        kResultOk
    }

    fn value(&self) -> f64 {
        f64::from_bits(self.gain.load(Ordering::Acquire))
    }

    fn processed_value(&self) -> f64 {
        f64::from_bits(self.processed_gain.load(Ordering::Acquire))
    }

    fn set_value(&self, value: f64) -> bool {
        if !value.is_finite() {
            return false;
        }
        let value = value.clamp(0.0, 1.0).to_bits();
        self.gain.store(value, Ordering::Release);
        self.processed_gain.store(value, Ordering::Release);
        true
    }
}

impl Class for Gain {
    type Interfaces = (IComponent, IAudioProcessor, IEditController);
}

impl IPluginBaseTrait for Gain {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult {
        kResultOk
    }
    unsafe fn terminate(&self) -> tresult {
        kResultOk
    }
}

impl IComponentTrait for Gain {
    unsafe fn getControllerClassId(&self, class_id: *mut TUID) -> tresult {
        if let Some(class_id) = unsafe { class_id.as_mut() } {
            *class_id = [0; 16];
        }
        kNotImplemented
    }
    unsafe fn setIoMode(&self, _mode: i32) -> tresult {
        kResultOk
    }
    unsafe fn getBusCount(&self, media_type: i32, direction: i32) -> i32 {
        if media_type == MediaTypes_::kAudio as i32
            && (direction == BusDirections_::kInput as i32
                || direction == BusDirections_::kOutput as i32)
        {
            self.buses()
        } else {
            0
        }
    }
    unsafe fn getBusInfo(
        &self,
        media_type: i32,
        direction: i32,
        index: i32,
        bus: *mut BusInfo,
    ) -> tresult {
        if media_type != MediaTypes_::kAudio as i32
            || !(0..self.buses()).contains(&index)
            || (direction != BusDirections_::kInput as i32
                && direction != BusDirections_::kOutput as i32)
        {
            return kInvalidArgument;
        }
        let Some(bus) = (unsafe { bus.as_mut() }) else {
            return kInvalidArgument;
        };
        bus.mediaType = media_type;
        bus.direction = direction;
        // The awkward extra input is mono and its extra output stereo.
        let side = index == 1;
        bus.channelCount = if side && direction == BusDirections_::kInput as i32 { 1 } else { self.channels() };
        copy_wide(
            if direction == BusDirections_::kInput as i32 { "Stereo In" } else { "Stereo Out" },
            &mut bus.name,
        );
        bus.busType = if side { BusTypes_::kAux } else { BusTypes_::kMain } as i32;
        bus.flags = if side { 0 } else { BusInfo_::BusFlags_::kDefaultActive as u32 };
        kResultOk
    }
    unsafe fn getRoutingInfo(
        &self,
        _input: *mut RoutingInfo,
        _output: *mut RoutingInfo,
    ) -> tresult {
        kNotImplemented
    }
    unsafe fn activateBus(
        &self,
        _media_type: i32,
        _direction: i32,
        _index: i32,
        _state: u8,
    ) -> tresult {
        kResultOk
    }
    unsafe fn setActive(&self, _state: u8) -> tresult {
        kResultOk
    }
    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        let Some(value) = (unsafe { read_state(state) }) else {
            return kInvalidArgument;
        };
        if self.set_value(value) { kResultOk } else { kInvalidArgument }
    }
    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        unsafe { write_state(state, self.value()) }
    }
}

impl IEditControllerTrait for Gain {
    unsafe fn setComponentState(&self, state: *mut IBStream) -> tresult {
        let Some(value) = (unsafe { read_state(state) }) else {
            return kInvalidArgument;
        };
        self.set_controlled(value)
    }
    unsafe fn setState(&self, state: *mut IBStream) -> tresult {
        if self.awkward {
            return kNotImplemented;
        }
        let Some(value) = (unsafe { read_state(state) }) else {
            return kInvalidArgument;
        };
        self.set_controlled(value)
    }
    unsafe fn getState(&self, state: *mut IBStream) -> tresult {
        if self.awkward {
            return kNotImplemented;
        }
        unsafe { write_state(state, self.value()) }
    }
    unsafe fn getParameterCount(&self) -> i32 {
        1
    }
    unsafe fn getParameterInfo(&self, index: i32, info: *mut ParameterInfo) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        *info = unsafe { std::mem::zeroed() };
        info.id = GAIN_ID;
        copy_wide("Gain", &mut info.title);
        copy_wide("Gain", &mut info.shortTitle);
        info.defaultNormalizedValue = if self.awkward { 1.5 } else { 0.5 };
        info.flags = ParameterInfo_::ParameterFlags_::kCanAutomate;
        kResultOk
    }
    unsafe fn getParamStringByValue(
        &self,
        id: u32,
        value: f64,
        string: *mut String128,
    ) -> tresult {
        if id != GAIN_ID {
            return kInvalidArgument;
        }
        let Some(string) = (unsafe { string.as_mut() }) else {
            return kInvalidArgument;
        };
        copy_wide(&format!("{:.3}", value.clamp(0.0, 1.0)), string);
        kResultOk
    }
    unsafe fn getParamValueByString(
        &self,
        _id: u32,
        _string: *mut u16,
        _value: *mut f64,
    ) -> tresult {
        kNotImplemented
    }
    unsafe fn normalizedParamToPlain(&self, id: u32, value: f64) -> f64 {
        let _ = id;
        value
    }
    unsafe fn plainParamToNormalized(&self, id: u32, value: f64) -> f64 {
        let _ = id;
        value.clamp(0.0, 1.0)
    }
    unsafe fn getParamNormalized(&self, id: u32) -> f64 {
        if id == GAIN_ID { self.controlled() } else { 0.0 }
    }
    unsafe fn setParamNormalized(&self, id: u32, value: f64) -> tresult {
        if id != GAIN_ID {
            return kInvalidArgument;
        }
        self.set_controlled(value)
    }
    unsafe fn setComponentHandler(&self, handler: *mut IComponentHandler) -> tresult {
        if self.awkward {
            #[cfg(target_os = "linux")]
            {
                *self.handler.lock().unwrap() = unsafe { ComRef::from_raw(handler) }.map(|handler| handler.to_com_ptr());
            }
            // Many plug-ins announce themselves like this while loading.
            if let Some(handler) = unsafe { ComRef::from_raw(handler) } {
                unsafe { handler.restartComponent(RestartFlags_::kLatencyChanged as i32) };
            }
        }
        kResultOk
    }
    unsafe fn createView(&self, _name: *const c_char) -> *mut IPlugView {
        #[cfg(target_os = "linux")]
        if self.awkward {
            return view::create(self.handler.lock().unwrap().clone(), Arc::clone(&self.shown));
        }
        std::ptr::null_mut()
    }
}

impl IAudioProcessorTrait for Gain {
    unsafe fn setBusArrangements(
        &self,
        inputs: *mut SpeakerArrangement,
        num_ins: i32,
        outputs: *mut SpeakerArrangement,
        num_outs: i32,
    ) -> tresult {
        if self.awkward || self.mono {
            return kResultFalse;
        }
        if num_ins != 1 || num_outs != 1 || inputs.is_null() || outputs.is_null() {
            return kResultFalse;
        }
        if unsafe { *inputs } != SpeakerArr::kStereo || unsafe { *outputs } != SpeakerArr::kStereo {
            return kResultFalse;
        }
        kResultOk
    }
    unsafe fn getBusArrangement(
        &self,
        direction: i32,
        index: i32,
        arrangement: *mut SpeakerArrangement,
    ) -> tresult {
        if !(0..self.buses()).contains(&index)
            || arrangement.is_null()
            || (direction != BusDirections_::kInput as i32
                && direction != BusDirections_::kOutput as i32)
        {
            return kInvalidArgument;
        }
        let mono = self.mono || (index == 1 && direction == BusDirections_::kInput as i32);
        unsafe { *arrangement = if mono { SpeakerArr::kMono } else { SpeakerArr::kStereo } };
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as i32 { kResultOk } else { kNotImplemented }
    }
    unsafe fn getLatencySamples(&self) -> u32 {
        0
    }
    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _state: u8) -> tresult {
        if self.awkward { kNotImplemented } else { kResultOk }
    }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let Some(data) = (unsafe { data.as_ref() }) else {
            return kInvalidArgument;
        };
        if data.numSamples < 0
            || data.numInputs != self.buses()
            || data.numOutputs != self.buses()
            || data.inputs.is_null()
            || data.outputs.is_null()
        {
            return kInvalidArgument;
        }
        let frames = data.numSamples as usize;
        if self.awkward && !unsafe { check_side_buses(data, frames) } {
            return kInvalidArgument;
        }
        let input = unsafe { &*data.inputs };
        let output = unsafe { &*data.outputs };
        if input.numChannels != self.channels() || output.numChannels != self.channels() {
            return kInvalidArgument;
        }
        let input_channels = unsafe {
            slice::from_raw_parts(input.__field0.channelBuffers32, input.numChannels as usize)
        };
        let output_channels = unsafe {
            slice::from_raw_parts(output.__field0.channelBuffers32, output.numChannels as usize)
        };
        if input_channels.iter().any(|p| p.is_null())
            || output_channels.iter().any(|p| p.is_null())
        {
            return kInvalidArgument;
        }
        let mut gain = self.processed_value();
        for frame in 0..frames {
            gain = unsafe { automated_gain(data.inputParameterChanges, frame as i32, gain) };
            for (&input, &output, scale) in input_channels.iter().zip(output_channels).zip([1.0, 0.5]).map(|((i, o), s)| (i, o, s)) {
                unsafe { *output.add(frame) = *input.add(frame) * (gain * scale) as f32 };
            }
        }
        // Parameter points are processing input, not a controller edit. Keep
        // the owner-visible base value unchanged for state and route removal.
        self.processed_gain.store(gain.to_bits(), Ordering::Release);
        if self.awkward {
            // This half hears of edits only here, so it has no other base value.
            self.gain.store(gain.to_bits(), Ordering::Release);
        }
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

/// The extra buses must be described, backed by memory and silent on arrival.
/// Leave noise behind in both, which the host must neither play nor send back.
unsafe fn check_side_buses(data: &ProcessData, frames: usize) -> bool {
    for (bus, channels) in [(unsafe { &*data.inputs.add(1) }, 1), (unsafe { &*data.outputs.add(1) }, 2)] {
        if bus.numChannels != channels {
            return false;
        }
        for channel in 0..channels as usize {
            let pointer = unsafe { *bus.__field0.channelBuffers32.add(channel) };
            if pointer.is_null() {
                return false;
            }
            let samples = unsafe { slice::from_raw_parts_mut(pointer, frames) };
            if samples.iter().any(|&sample| sample != 0.0) {
                return false;
            }
            samples.fill(9.0);
        }
    }
    true
}

unsafe fn automated_gain(changes: *mut IParameterChanges, frame: i32, mut gain: f64) -> f64 {
    let Some(changes) = (unsafe { ComRef::from_raw(changes) }) else {
        return gain;
    };
    for queue_index in 0..unsafe { changes.getParameterCount() } {
        let raw = unsafe { changes.getParameterData(queue_index) };
        let Some(queue) = (unsafe { ComRef::from_raw(raw) }) else {
            continue;
        };
        if unsafe { queue.getParameterId() } != GAIN_ID {
            continue;
        }
        for point_index in 0..unsafe { queue.getPointCount() } {
            let mut offset = -1;
            let mut value = 0.0;
            if unsafe { queue.getPoint(point_index, &mut offset, &mut value) } == kResultOk
                && offset == frame
                && value.is_finite()
            {
                gain = value.clamp(0.0, 1.0);
            }
        }
    }
    gain
}

struct Factory;
const CLASSES: [(TUID, &str); 4] = [
    (CID, "Leviathan Stereo Test Gain"),
    (AWKWARD_CID, "Leviathan Awkward Test Gain"),
    (SYNTH_CID, "Leviathan Test Synth"),
    (MONO_CID, "Leviathan Mono Test Gain"),
];
impl Class for Factory {
    type Interfaces = (IPluginFactory, IPluginFactory2);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        copy_bytes("Leviathan", &mut info.vendor);
        copy_bytes("https://github.com/JosiahAlanLee/Leviathan", &mut info.url);
        copy_bytes("", &mut info.email);
        info.flags = 0;
        kResultOk
    }
    unsafe fn countClasses(&self) -> i32 {
        CLASSES.len() as i32
    }
    unsafe fn getClassInfo(&self, index: i32, info: *mut PClassInfo) -> tresult {
        let Some(&(cid, name)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        info.cid = cid;
        info.cardinality = i32::MAX;
        copy_bytes("Audio Module Class", &mut info.category);
        copy_bytes(name, &mut info.name);
        kResultOk
    }
    unsafe fn createInstance(
        &self,
        cid: *const c_char,
        iid: *const c_char,
        obj: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || obj.is_null() {
            return kInvalidArgument;
        }
        let cid = unsafe { *(cid as *const TUID) };
        if !CLASSES.iter().any(|class| class.0 == cid) {
            return kInvalidArgument;
        }
        if cid == SYNTH_CID {
            return unsafe { synth::create(iid as *const TUID, obj) };
        }
        let instance = ComWrapper::new(Gain::new(cid == AWKWARD_CID, cid == MONO_CID))
            .to_com_ptr::<FUnknown>()
            .expect("gain interface");
        let pointer = instance.as_ptr();
        unsafe { ((*(*pointer).vtbl).queryInterface)(pointer, iid as *const TUID, obj) }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: i32, info: *mut PClassInfo2) -> tresult {
        let Some(&(cid, name)) = CLASSES.get(index as usize) else {
            return kInvalidArgument;
        };
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        info.cid = cid;
        info.cardinality = i32::MAX;
        copy_bytes("Audio Module Class", &mut info.category);
        copy_bytes(name, &mut info.name);
        info.classFlags = 0;
        copy_bytes(if cid == SYNTH_CID { "Instrument|Synth" } else { "Fx|Test" }, &mut info.subCategories);
        copy_bytes("Leviathan", &mut info.vendor);
        copy_bytes("1.1.0", &mut info.version);
        copy_bytes("3.7", &mut info.sdkVersion);
        kResultOk
    }
}

#[cfg(target_os = "windows")]
#[no_mangle]
extern "system" fn InitDll() -> bool {
    true
}
#[cfg(target_os = "windows")]
#[no_mangle]
extern "system" fn ExitDll() -> bool {
    true
}
#[cfg(target_os = "macos")]
#[no_mangle]
extern "system" fn bundleEntry(_bundle: *mut c_void) -> bool {
    true
}
#[cfg(target_os = "macos")]
#[no_mangle]
extern "system" fn bundleExit() -> bool {
    true
}
#[cfg(target_os = "linux")]
#[no_mangle]
extern "system" fn ModuleEntry(_library: *mut c_void) -> bool {
    true
}
#[cfg(target_os = "linux")]
#[no_mangle]
extern "system" fn ModuleExit() -> bool {
    true
}

#[no_mangle]
extern "system" fn GetPluginFactory() -> *mut IPluginFactory {
    ComWrapper::new(Factory)
        .to_com_ptr::<IPluginFactory>()
        .expect("factory interface")
        .into_raw()
}
