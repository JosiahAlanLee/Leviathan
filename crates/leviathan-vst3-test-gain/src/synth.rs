// SPDX-License-Identifier: BSD-3-Clause
//! "Leviathan Test Synth": no audio input, one note input, no controller.
//! Left is the sum of held keys / 128; right is the sum of their velocities.
use super::copy_wide;
use std::cell::UnsafeCell;
use std::ffi::c_void;
use vst3::Class;
use vst3::ComRef;
use vst3::Steinberg::Vst::{
    BusDirections_, BusInfo, BusInfo_, BusTypes_, Event, Event_, IAudioProcessor, IAudioProcessorTrait,
    IComponent, IComponentTrait, IEventListTrait, MediaTypes_, ProcessData, ProcessSetup, RoutingInfo,
    SpeakerArr, SpeakerArrangement, SymbolicSampleSizes_,
};
use vst3::Steinberg::{
    FUnknown, IBStream, IPluginBaseTrait, TUID, kInvalidArgument, kNotImplemented, kResultFalse, kResultOk, tresult,
};

const INPUT: i32 = BusDirections_::kInput as i32;
const OUTPUT: i32 = BusDirections_::kOutput as i32;

/// Key, note ID and velocity.
#[derive(Default)]
pub(crate) struct Synth {
    held: UnsafeCell<[Option<(i16, i32, f32)>; 16]>,
    /// Notes only count once the host has switched the event bus on.
    listening: std::sync::atomic::AtomicBool,
}
// SAFETY: only process() touches the voices, and the host calls it from one thread.
unsafe impl Sync for Synth {}

impl Class for Synth {
    type Interfaces = (IComponent, IAudioProcessor);
}

impl IPluginBaseTrait for Synth {
    unsafe fn initialize(&self, _context: *mut FUnknown) -> tresult { kResultOk }
    unsafe fn terminate(&self) -> tresult { kResultOk }
}

impl IComponentTrait for Synth {
    unsafe fn getControllerClassId(&self, _class_id: *mut TUID) -> tresult { kNotImplemented }
    unsafe fn setIoMode(&self, _mode: i32) -> tresult { kResultOk }
    unsafe fn getBusCount(&self, media: i32, direction: i32) -> i32 {
        let audio = media == MediaTypes_::kAudio as i32;
        i32::from((audio && direction == OUTPUT) || (!audio && direction == INPUT))
    }
    unsafe fn getBusInfo(&self, media: i32, direction: i32, index: i32, bus: *mut BusInfo) -> tresult {
        let Some(bus) = (unsafe { bus.as_mut() }) else { return kInvalidArgument };
        if index != 0 || unsafe { self.getBusCount(media, direction) } != 1 { return kInvalidArgument; }
        bus.mediaType = media;
        bus.direction = direction;
        bus.channelCount = if direction == OUTPUT { 2 } else { 16 };
        copy_wide(if direction == OUTPUT { "Out" } else { "Notes" }, &mut bus.name);
        bus.busType = BusTypes_::kMain as i32;
        bus.flags = BusInfo_::BusFlags_::kDefaultActive as u32;
        kResultOk
    }
    unsafe fn getRoutingInfo(&self, _input: *mut RoutingInfo, _output: *mut RoutingInfo) -> tresult { kNotImplemented }
    unsafe fn activateBus(&self, media: i32, _direction: i32, _index: i32, state: u8) -> tresult {
        if media == MediaTypes_::kEvent as i32 {
            self.listening.store(state != 0, std::sync::atomic::Ordering::Release);
        }
        kResultOk
    }
    unsafe fn setActive(&self, _state: u8) -> tresult { kResultOk }
    unsafe fn setState(&self, _state: *mut IBStream) -> tresult { kNotImplemented }
    unsafe fn getState(&self, _state: *mut IBStream) -> tresult { kNotImplemented }
}

impl IAudioProcessorTrait for Synth {
    unsafe fn setBusArrangements(
        &self, _inputs: *mut SpeakerArrangement, num_ins: i32, outputs: *mut SpeakerArrangement, num_outs: i32,
    ) -> tresult {
        let stereo = num_ins == 0 && num_outs == 1 && unsafe { outputs.as_ref() } == Some(&SpeakerArr::kStereo);
        if stereo { kResultOk } else { kResultFalse }
    }
    unsafe fn getBusArrangement(&self, direction: i32, index: i32, arrangement: *mut SpeakerArrangement) -> tresult {
        if direction != OUTPUT || index != 0 || arrangement.is_null() { return kInvalidArgument; }
        unsafe { *arrangement = SpeakerArr::kStereo };
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as i32 { kResultOk } else { kNotImplemented }
    }
    unsafe fn getLatencySamples(&self) -> u32 { 0 }
    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult { kResultOk }
    unsafe fn setProcessing(&self, _state: u8) -> tresult { kResultOk }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let Some(data) = (unsafe { data.as_ref() }) else { return kInvalidArgument };
        let Some(events) = (unsafe { ComRef::from_raw(data.inputEvents) }) else { return kInvalidArgument };
        if data.numInputs != 0 || data.numOutputs != 1 || data.outputs.is_null() { return kInvalidArgument; }
        let output = unsafe { &*data.outputs };
        if output.numChannels != 2 { return kInvalidArgument; }
        let channels = unsafe { output.__field0.channelBuffers32 };
        let held = unsafe { &mut *self.held.get() };
        let listening = self.listening.load(std::sync::atomic::Ordering::Acquire);
        let count = unsafe { events.getEventCount() };
        let mut next = 0;
        for frame in 0..data.numSamples {
            while listening && next < count {
                let mut event: Event = unsafe { std::mem::zeroed() };
                if unsafe { events.getEvent(next, &mut event) } != kResultOk || event.sampleOffset < frame {
                    return kInvalidArgument;
                }
                if event.sampleOffset > frame { break; }
                next += 1;
                if event.r#type == Event_::EventTypes_::kNoteOnEvent as u16 {
                    let on = unsafe { event.__field0.noteOn };
                    if let Some(slot) = held.iter_mut().find(|voice| voice.is_none()) {
                        *slot = Some((on.pitch, on.noteId, on.velocity));
                    }
                } else if event.r#type == Event_::EventTypes_::kNoteOffEvent as u16 {
                    let off = unsafe { event.__field0.noteOff };
                    for voice in held.iter_mut() {
                        if voice.is_some_and(|(key, id, _)| (key, id) == (off.pitch, off.noteId)) { *voice = None; }
                    }
                }
            }
            let voices = held.iter().flatten();
            let sums: [f32; 2] = [voices.clone().map(|v| f32::from(v.0) / 128.0).sum(), voices.map(|v| v.2).sum()];
            for (channel, value) in sums.into_iter().enumerate() {
                unsafe { *(*channels.add(channel)).add(frame as usize) = value };
            }
        }
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 { 0 }
}

/// Hand out the requested interface of a new synth.
pub(crate) unsafe fn create(iid: *const TUID, obj: *mut *mut c_void) -> tresult {
    let instance = vst3::ComWrapper::new(Synth::default()).to_com_ptr::<FUnknown>().expect("synth interface");
    let pointer = instance.as_ptr();
    unsafe { ((*(*pointer).vtbl).queryInterface)(pointer, iid, obj) }
}
