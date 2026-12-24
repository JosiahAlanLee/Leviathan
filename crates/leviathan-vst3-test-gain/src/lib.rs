// SPDX-License-Identifier: BSD-3-Clause
//! A resource-free stereo VST3 effect for host integration tests.
//! Left is multiplied by 0.5 and right by 0.25; there are no parameters.
#![allow(non_snake_case)]

use std::ffi::{c_char, c_void};
use std::slice;
use vst3::Steinberg::Vst::{
    BusDirections_, BusInfo, BusInfo_, BusTypes_, IAudioProcessor, IAudioProcessorTrait,
    IComponent, IComponentTrait, MediaTypes_, ProcessData, ProcessSetup, RoutingInfo,
    SpeakerArr, SpeakerArrangement, String128, SymbolicSampleSizes_,
};
use vst3::Steinberg::{
    FUnknown, IBStream, IPluginBaseTrait, IPluginFactory, IPluginFactory2, IPluginFactory2Trait,
    IPluginFactoryTrait, PClassInfo, PClassInfo2, PFactoryInfo, TUID, kInvalidArgument,
    kNotImplemented, kResultFalse, kResultOk, tresult,
};
use vst3::{uid, Class, ComWrapper};

const CID: TUID = uid(0x4C655674, 0x65737447, 0x61696E00, 0x00000001);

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

struct Gain;
impl Class for Gain {
    type Interfaces = (IComponent, IAudioProcessor);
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
            1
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
            || index != 0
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
        bus.channelCount = 2;
        copy_wide(
            if direction == BusDirections_::kInput as i32 {
                "Stereo In"
            } else {
                "Stereo Out"
            },
            &mut bus.name,
        );
        bus.busType = BusTypes_::kMain as i32;
        bus.flags = BusInfo_::BusFlags_::kDefaultActive as u32;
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
    unsafe fn setState(&self, _state: *mut IBStream) -> tresult {
        kNotImplemented
    }
    unsafe fn getState(&self, _state: *mut IBStream) -> tresult {
        kNotImplemented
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
        if index != 0
            || arrangement.is_null()
            || (direction != BusDirections_::kInput as i32
                && direction != BusDirections_::kOutput as i32)
        {
            return kInvalidArgument;
        }
        unsafe { *arrangement = SpeakerArr::kStereo };
        kResultOk
    }
    unsafe fn canProcessSampleSize(&self, size: i32) -> tresult {
        if size == SymbolicSampleSizes_::kSample32 as i32 {
            kResultOk
        } else {
            kNotImplemented
        }
    }
    unsafe fn getLatencySamples(&self) -> u32 {
        0
    }
    unsafe fn setupProcessing(&self, _setup: *mut ProcessSetup) -> tresult {
        kResultOk
    }
    unsafe fn setProcessing(&self, _state: u8) -> tresult {
        kResultOk
    }
    unsafe fn process(&self, data: *mut ProcessData) -> tresult {
        let Some(data) = (unsafe { data.as_ref() }) else {
            return kInvalidArgument;
        };
        if data.numSamples < 0
            || data.numInputs != 1
            || data.numOutputs != 1
            || data.inputs.is_null()
            || data.outputs.is_null()
        {
            return kInvalidArgument;
        }
        let frames = data.numSamples as usize;
        let input = unsafe { &*data.inputs };
        let output = unsafe { &*data.outputs };
        if input.numChannels != 2 || output.numChannels != 2 {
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
        let left_in = unsafe { slice::from_raw_parts(input_channels[0], frames) };
        let right_in = unsafe { slice::from_raw_parts(input_channels[1], frames) };
        let left_out = unsafe { slice::from_raw_parts_mut(output_channels[0], frames) };
        let right_out = unsafe { slice::from_raw_parts_mut(output_channels[1], frames) };
        for frame in 0..frames {
            left_out[frame] = left_in[frame] * 0.5;
            right_out[frame] = right_in[frame] * 0.25;
        }
        kResultOk
    }
    unsafe fn getTailSamples(&self) -> u32 {
        0
    }
}

struct Factory;
impl Class for Factory {
    type Interfaces = (IPluginFactory, IPluginFactory2);
}

impl IPluginFactoryTrait for Factory {
    unsafe fn getFactoryInfo(&self, info: *mut PFactoryInfo) -> tresult {
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        copy_bytes("Leviathan", &mut info.vendor);
        copy_bytes(
            "https://github.com/JosiahAlanLee/Leviathan",
            &mut info.url,
        );
        copy_bytes("", &mut info.email);
        info.flags = 0;
        kResultOk
    }
    unsafe fn countClasses(&self) -> i32 {
        1
    }
    unsafe fn getClassInfo(&self, index: i32, info: *mut PClassInfo) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        info.cid = CID;
        info.cardinality = i32::MAX;
        copy_bytes("Audio Module Class", &mut info.category);
        copy_bytes("Leviathan Stereo Test Gain", &mut info.name);
        kResultOk
    }
    unsafe fn createInstance(
        &self,
        cid: *const c_char,
        iid: *const c_char,
        obj: *mut *mut c_void,
    ) -> tresult {
        if cid.is_null() || iid.is_null() || obj.is_null() || unsafe { *(cid as *const TUID) } != CID {
            return kInvalidArgument;
        }
        let instance = ComWrapper::new(Gain)
            .to_com_ptr::<FUnknown>()
            .expect("gain interface");
        let pointer = instance.as_ptr();
        unsafe { ((*(*pointer).vtbl).queryInterface)(pointer, iid as *const TUID, obj) }
    }
}

impl IPluginFactory2Trait for Factory {
    unsafe fn getClassInfo2(&self, index: i32, info: *mut PClassInfo2) -> tresult {
        if index != 0 {
            return kInvalidArgument;
        }
        let Some(info) = (unsafe { info.as_mut() }) else {
            return kInvalidArgument;
        };
        info.cid = CID;
        info.cardinality = i32::MAX;
        copy_bytes("Audio Module Class", &mut info.category);
        copy_bytes("Leviathan Stereo Test Gain", &mut info.name);
        info.classFlags = 0;
        copy_bytes("Fx|Test", &mut info.subCategories);
        copy_bytes("Leviathan", &mut info.vendor);
        copy_bytes("1.0.0", &mut info.version);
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
