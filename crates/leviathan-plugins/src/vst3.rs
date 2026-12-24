// SPDX-License-Identifier: BSD-3-Clause
//! Minimal VST3 stereo effect hosting using the raw MIT/Apache-2.0 bindings.
//!
//! This first slice intentionally accepts one stereo input and output bus with
//! 32-bit samples. Parameters, state, events, auxiliary buses and editors are
//! follow-up work. COM activation, connection and destruction stay on the
//! instance's owner thread; the audio stage holds a borrowed processor pointer
//! and preallocated buffers, and never releases COM or unloads the module.
#![allow(non_snake_case)]

use crate::stage::{Transport, BLOCK};
use crate::{Info, VST3};
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, Ordering};
use std::sync::Arc;
use vst3::com_scrape_types::Interface;
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, BusDirections_, BusInfo, BusTypes_,
    IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentHandler,
    IComponentHandler2, IComponentHandler2Trait, IComponentHandlerTrait, IComponentTrait,
    IConnectionPoint, IConnectionPointTrait, IEditController, IEditControllerTrait, IEventList,
    IHostApplication, IHostApplicationTrait, IParameterChanges, BusDirection, IoModes_, MediaType,
    MediaTypes_, ProcessContext, ProcessContext_, ProcessData, ProcessModes_, ProcessSetup,
    SpeakerArr, SpeakerArrangement, String128, SymbolicSampleSizes_,
};
use vst3::Steinberg::{
    FUnknown, IPluginBaseTrait, IPluginFactory, IPluginFactory2, IPluginFactory2Trait,
    IPluginFactoryTrait, PClassInfo, PClassInfo2, PFactoryInfo, TUID,
    kInvalidArgument, kNotImplemented, kResultOk, tresult,
};
use vst3::{Class, ComPtr, ComRef, ComWrapper};

#[cfg(unix)]
type PlatformLibrary = libloading::os::unix::Library;
#[cfg(windows)]
type PlatformLibrary = libloading::os::windows::Library;

#[cfg(any(target_os = "linux", target_os = "macos"))]
type EntryFn = unsafe extern "system" fn(*mut c_void) -> bool;
type SimpleFn = unsafe extern "system" fn() -> bool;
type FactoryFn = unsafe extern "system" fn() -> *mut IPluginFactory;

/// A loaded module and its optional platform exit hook. The factory is owned
/// separately so it is released before this module's exit hook runs.
struct Module {
    _library: PlatformLibrary,
    exit: Option<SimpleFn>,
}

impl Module {
    fn open(path: &Path) -> Result<Self, String> {
        let binary = binary_path(path);
        // SAFETY: loading a plug-in runs its code. The scanner isolates this
        // operation; interactive loading is explicitly chosen by the user.
        let library = unsafe { PlatformLibrary::new(&binary) }
            .map_err(|e| format!("could not load {}: {e}", binary.display()))?;
        #[cfg(unix)]
        let (library, _handle) = {
            let raw = library.into_raw();
            // SAFETY: `raw` came from this same library and ownership is restored.
            (unsafe { PlatformLibrary::from_raw(raw) }, raw)
        };

        #[cfg(target_os = "linux")]
        {
            let entry = unsafe { library.get::<EntryFn>(b"ModuleEntry\0") }.ok().map(|s| *s);
            if let Some(entry) = entry {
                // SAFETY: the symbol has the VST3 ModuleEntry signature and the
                // handle is the dlopen handle for this module.
                if !unsafe { entry(_handle) } {
                    return Err("ModuleEntry rejected the plug-in".into());
                }
            }
        }
        #[cfg(target_os = "windows")]
        {
            let entry = unsafe { library.get::<SimpleFn>(b"InitDll\0") }.ok().map(|s| *s);
            if let Some(entry) = entry {
                // SAFETY: the symbol has the VST3 InitDll signature.
                if !unsafe { entry() } {
                    return Err("InitDll rejected the plug-in".into());
                }
            }
        }
        #[cfg(target_os = "macos")]
        {
            let entry = unsafe { library.get::<EntryFn>(b"bundleEntry\0") }.ok().map(|s| *s);
            if let Some(entry) = entry {
                // SAFETY: the symbol has the VST3 bundleEntry signature. A null
                // bundle reference is sufficient for resource-free plug-ins;
                // resource-using bundles remain a documented first-slice limit.
                if !unsafe { entry(ptr::null_mut()) } {
                    return Err("bundleEntry rejected the plug-in".into());
                }
            }
        }

        #[cfg(target_os = "windows")]
        let exit = unsafe { library.get::<SimpleFn>(b"ExitDll\0") }.ok().map(|s| *s);
        #[cfg(target_os = "linux")]
        let exit = unsafe { library.get::<SimpleFn>(b"ModuleExit\0") }.ok().map(|s| *s);
        #[cfg(target_os = "macos")]
        let exit = unsafe { library.get::<SimpleFn>(b"bundleExit\0") }.ok().map(|s| *s);
        #[cfg(not(any(target_os = "windows", target_os = "linux", target_os = "macos")))]
        let exit = None;
        Ok(Self { _library: library, exit })
    }

    fn factory(&self) -> Result<ComPtr<IPluginFactory>, String> {
        let get = unsafe { self._library.get::<FactoryFn>(b"GetPluginFactory\0") }
            .map_err(|e| format!("GetPluginFactory is missing: {e}"))?;
        // SAFETY: GetPluginFactory has no arguments and returns an owned factory.
        let raw = unsafe { get() };
        // SAFETY: a successful VST3 factory call returns a valid interface pointer.
        unsafe { ComPtr::from_raw(raw) }.ok_or_else(|| "GetPluginFactory returned null".into())
    }
}

impl Drop for Module {
    fn drop(&mut self) {
        if let Some(exit) = self.exit {
            // SAFETY: all factories and instances owned by the host have already
            // been released, and the library is still loaded during this call.
            unsafe { exit() };
        }
    }
}

#[cfg(target_os = "macos")]
fn binary_path(path: &Path) -> PathBuf {
    if path.is_dir() {
        let name = path.file_stem().unwrap_or_default();
        path.join("Contents/MacOS").join(name)
    } else {
        path.to_owned()
    }
}
#[cfg(not(target_os = "macos"))]
fn binary_path(path: &Path) -> PathBuf { path.to_owned() }

fn text<const N: usize>(value: &[c_char; N]) -> String {
    let bytes: Vec<u8> = value.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn write_wide(value: &str, output: &mut [u16]) {
    output.fill(0);
    for (dst, src) in output.iter_mut().zip(value.encode_utf16()) {
        *dst = src;
    }
    if let Some(last) = output.last_mut() { *last = 0; }
}

/// VST3 stores four 32-bit words with platform-specific byte layout. Projects
/// use the canonical hexadecimal word order instead, so IDs work on every OS.
fn cid_hex(cid: &TUID) -> String {
    use std::fmt::Write as _;
    let byte = |index: usize| cid[index] as u8;
    #[cfg(windows)]
    let words = [
        u32::from_le_bytes([byte(0), byte(1), byte(2), byte(3)]),
        u32::from_be_bytes([byte(5), byte(4), byte(7), byte(6)]),
        u32::from_be_bytes([byte(8), byte(9), byte(10), byte(11)]),
        u32::from_be_bytes([byte(12), byte(13), byte(14), byte(15)]),
    ];
    #[cfg(not(windows))]
    let words = [
        u32::from_be_bytes([byte(0), byte(1), byte(2), byte(3)]),
        u32::from_be_bytes([byte(4), byte(5), byte(6), byte(7)]),
        u32::from_be_bytes([byte(8), byte(9), byte(10), byte(11)]),
        u32::from_be_bytes([byte(12), byte(13), byte(14), byte(15)]),
    ];
    let mut id = String::with_capacity(32);
    for word in words {
        let _ = write!(id, "{word:08X}");
    }
    id
}

fn parse_cid(id: &str) -> Result<TUID, String> {
    let hex: String = id.chars().filter(|c| *c != '-').collect();
    if hex.len() != 32 {
        return Err("a VST3 class ID must contain 32 hexadecimal digits".into());
    }
    let mut words = [0_u32; 4];
    for (index, word) in words.iter_mut().enumerate() {
        let digits = std::str::from_utf8(&hex.as_bytes()[index * 8..index * 8 + 8])
            .map_err(|_| "the VST3 class ID is not hexadecimal")?;
        *word = u32::from_str_radix(digits, 16)
            .map_err(|_| "the VST3 class ID is not hexadecimal")?;
    }
    Ok(vst3::uid(words[0], words[1], words[2], words[3]))
}

struct HostApplication;
impl Class for HostApplication { type Interfaces = (IHostApplication,); }
impl IHostApplicationTrait for HostApplication {
    unsafe fn getName(&self, name: *mut String128) -> tresult {
        let Some(name) = (unsafe { name.as_mut() }) else { return kInvalidArgument };
        write_wide("Leviathan", name);
        kResultOk
    }
    unsafe fn createInstance(&self, _cid: *mut TUID, _iid: *mut TUID, obj: *mut *mut c_void) -> tresult {
        if let Some(obj) = unsafe { obj.as_mut() } { *obj = ptr::null_mut(); }
        kNotImplemented
    }
}

#[derive(Default)]
struct Handler {
    dirty: AtomicBool,
    restart: AtomicI32,
}
impl Class for Handler { type Interfaces = (IComponentHandler, IComponentHandler2); }
impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _id: u32) -> tresult { kResultOk }
    unsafe fn performEdit(&self, _id: u32, value: f64) -> tresult {
        if value.is_finite() { self.dirty.store(true, Ordering::Release); }
        kResultOk
    }
    unsafe fn endEdit(&self, _id: u32) -> tresult { kResultOk }
    unsafe fn restartComponent(&self, flags: i32) -> tresult {
        self.restart.store(flags, Ordering::Release);
        kResultOk
    }
}
impl IComponentHandler2Trait for Handler {
    unsafe fn setDirty(&self, state: u8) -> tresult {
        self.dirty.store(state != 0, Ordering::Release);
        kResultOk
    }
    unsafe fn requestOpenEditor(&self, _name: *const c_char) -> tresult { kNotImplemented }
    unsafe fn startGroupEdit(&self) -> tresult { kResultOk }
    unsafe fn finishGroupEdit(&self) -> tresult { kResultOk }
}

struct ClassInfo {
    cid: TUID,
    name: String,
    category: String,
    subcategories: String,
    vendor: String,
}

fn classes(factory: &ComPtr<IPluginFactory>) -> Result<Vec<ClassInfo>, String> {
    let factory2 = factory.cast::<IPluginFactory2>();
    let count = unsafe { factory.countClasses() };
    if !(0..=4096).contains(&count) { return Err("the VST3 factory returned an invalid class count".into()); }
    let mut result = Vec::new();
    for index in 0..count {
        let mut raw: PClassInfo = unsafe { std::mem::zeroed() };
        if unsafe { factory.getClassInfo(index, &mut raw) } != kResultOk { continue; }
        let mut info = ClassInfo {
            cid: raw.cid,
            name: text(&raw.name),
            category: text(&raw.category),
            subcategories: String::new(),
            vendor: String::new(),
        };
        if let Some(factory2) = &factory2 {
            let mut extended: PClassInfo2 = unsafe { std::mem::zeroed() };
            if unsafe { factory2.getClassInfo2(index, &mut extended) } == kResultOk {
                info.name = text(&extended.name);
                info.category = text(&extended.category);
                info.subcategories = text(&extended.subCategories);
                info.vendor = text(&extended.vendor);
            }
        }
        result.push(info);
    }
    Ok(result)
}

fn is_effect(class: &ClassInfo) -> bool {
    class.category == "Audio Module Class"
        && (class.subcategories.is_empty()
            || class.subcategories.split('|').any(|part| part.eq_ignore_ascii_case("Fx")))
}

/// Read a file's VST3 class list. Runs plugin code: see `scan`.
pub(crate) fn describe(path: &Path) -> Result<Vec<Info>, String> {
    let module = Module::open(path)?;
    let factory = module.factory()?;
    let mut factory_info: PFactoryInfo = unsafe { std::mem::zeroed() };
    let factory_vendor = if unsafe { factory.getFactoryInfo(&mut factory_info) } == kResultOk {
        text(&factory_info.vendor)
    } else {
        String::new()
    };
    Ok(classes(&factory)?.into_iter().filter(|class| class.category == "Audio Module Class").map(|class| {
        let vendor = if class.vendor.is_empty() { factory_vendor.clone() } else { class.vendor.clone() };
        let effect = is_effect(&class);
        Info {
            id: cid_hex(&class.cid),
            name: class.name,
            vendor,
            format: VST3.into(),
            path: path.to_owned(),
            effect,
        }
    }).collect())
}

fn create_instance<I: Interface>(factory: &ComPtr<IPluginFactory>, cid: &TUID, iid: &TUID, name: &str) -> Result<ComPtr<I>, String> {
    let mut raw = ptr::null_mut();
    let result = unsafe { factory.createInstance(cid.as_ptr(), iid.as_ptr(), &mut raw) };
    if result != kResultOk { return Err(format!("the VST3 factory refused {name} (0x{result:08x})")); }
    // SAFETY: the factory returned an owning pointer to the requested interface.
    unsafe { ComPtr::from_raw(raw as *mut I) }.ok_or_else(|| format!("the VST3 factory returned no {name}"))
}

struct Instance {
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    separate_controller: bool,
    _host: ComWrapper<HostApplication>,
    handler: ComWrapper<Handler>,
    _module: Module,
    component_initialized: bool,
    controller_initialized: bool,
    active: bool,
    processing: bool,
}

impl Instance {
    fn host_ptr(&self) -> *mut FUnknown {
        self._host.as_com_ref::<IHostApplication>().expect("host interface").as_ptr() as *mut FUnknown
    }
    fn handler_ptr(&self) -> *mut IComponentHandler {
        self.handler.as_com_ref::<IComponentHandler>().expect("handler interface").as_ptr()
    }

    fn initialize(&mut self) -> Result<(), String> {
        let result = unsafe { self.component.initialize(self.host_ptr()) };
        if result != kResultOk { return Err(format!("VST3 component initialization failed (0x{result:08x})")); }
        self.component_initialized = true;
        if self.separate_controller {
            let controller = self.controller.as_ref().expect("separate controller");
            let result = unsafe { controller.initialize(self.host_ptr()) };
            if result != kResultOk { return Err(format!("VST3 controller initialization failed (0x{result:08x})")); }
            self.controller_initialized = true;
            let component_connection = self.component.cast::<IConnectionPoint>();
            let controller_connection = controller.cast::<IConnectionPoint>();
            if let (Some(component), Some(controller)) = (component_connection, controller_connection) {
                unsafe {
                    component.connect(controller.as_ptr());
                    controller.connect(component.as_ptr());
                }
            }
        }
        if let Some(controller) = &self.controller {
            // A few controllers do not implement handler notification. Audio
            // processing does not depend on that optional callback.
            unsafe { controller.setComponentHandler(self.handler_ptr()) };
        }
        Ok(())
    }

    fn configure(&mut self, rate: u32, offline: bool) -> Result<u32, String> {
        if rate == 0 { return Err("the sample rate must be nonzero".into()); }
        if offline {
            unsafe { self.component.setIoMode(IoModes_::kOfflineProcessing as i32) };
        }
        let input_direction = BusDirections_::kInput as BusDirection;
        let output_direction = BusDirections_::kOutput as BusDirection;
        let audio = MediaTypes_::kAudio as MediaType;
        if unsafe { self.component.getBusCount(audio, input_direction) } != 1
            || unsafe { self.component.getBusCount(audio, output_direction) } != 1 {
            return Err("this VST3 slice requires exactly one audio input and one output bus".into());
        }
        for direction in [input_direction, output_direction] {
            let mut bus: BusInfo = unsafe { std::mem::zeroed() };
            if unsafe { self.component.getBusInfo(audio, direction, 0, &mut bus) } != kResultOk {
                return Err("the VST3 plug-in did not describe its audio bus".into());
            }
            if bus.channelCount != 2 || bus.busType != BusTypes_::kMain as i32 {
                return Err("this VST3 slice requires main stereo input and output buses".into());
            }
        }
        if unsafe { self.processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32) } != kResultOk {
            return Err("the VST3 plug-in does not accept 32-bit samples".into());
        }
        let mut inputs: SpeakerArrangement = SpeakerArr::kStereo;
        let mut outputs: SpeakerArrangement = SpeakerArr::kStereo;
        let result = unsafe { self.processor.setBusArrangements(&mut inputs, 1, &mut outputs, 1) };
        if result != kResultOk { return Err("the VST3 plug-in refused stereo bus arrangements".into()); }
        let mut setup: ProcessSetup = unsafe { std::mem::zeroed() };
        setup.processMode = if offline { ProcessModes_::kOffline as i32 } else { ProcessModes_::kRealtime as i32 };
        setup.symbolicSampleSize = SymbolicSampleSizes_::kSample32 as i32;
        setup.maxSamplesPerBlock = BLOCK as i32;
        setup.sampleRate = f64::from(rate);
        let result = unsafe { self.processor.setupProcessing(&mut setup) };
        if result != kResultOk { return Err("VST3 setupProcessing failed".into()); }
        for direction in [input_direction, output_direction] {
            let result = unsafe { self.component.activateBus(audio, direction, 0, 1) };
            if result != kResultOk { return Err("the VST3 plug-in refused its main audio bus".into()); }
        }
        let result = unsafe { self.component.setActive(1) };
        if result != kResultOk { return Err("VST3 setActive(true) failed".into()); }
        self.active = true;
        let result = unsafe { self.processor.setProcessing(1) };
        if result != kResultOk { return Err("VST3 setProcessing(true) failed".into()); }
        self.processing = true;
        Ok(unsafe { self.processor.getLatencySamples() })
    }

    fn stop(&mut self) {
        if self.processing {
            unsafe { self.processor.setProcessing(0) };
            self.processing = false;
        }
        if self.active {
            unsafe { self.component.setActive(0) };
            self.active = false;
        }
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        // COM activation, connection and termination stay on the owner thread.
        // The audio stage only borrows these interfaces for process().
        self.stop();
        if self.separate_controller {
            let component = self.component.cast::<IConnectionPoint>();
            let controller = self.controller.as_ref().and_then(|controller| controller.cast::<IConnectionPoint>());
            if let (Some(component), Some(controller)) = (component, controller) {
                unsafe {
                    component.disconnect(controller.as_ptr());
                    controller.disconnect(component.as_ptr());
                }
            }
        }
        if let Some(controller) = &self.controller {
            unsafe { controller.setComponentHandler(ptr::null_mut()) };
        }
        if self.controller_initialized {
            if let Some(controller) = &self.controller { unsafe { controller.terminate() }; }
        }
        if self.component_initialized { unsafe { self.component.terminate() }; }
    }
}

/// The owner-thread half of a VST3 instance.
pub struct Plugin {
    instance: Instance,
    retired: rtrb::Consumer<Box<Stage>>,
    failed: Arc<AtomicBool>,
    alive: Arc<()>,
    latency: u32,
}

impl Plugin {
    pub fn load(path: &Path, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        if state.is_some() { return Err("VST3 saved state is not implemented yet".into()); }
        if !edits.is_empty() { return Err("VST3 parameter restore is not implemented yet".into()); }
        let cid = parse_cid(id)?;
        let module = Module::open(path)?;
        let factory = module.factory()?;
        let class = classes(&factory)?.into_iter().find(|class| class.cid == cid)
            .ok_or_else(|| "the VST3 class ID is not present in this file".to_string())?;
        if !is_effect(&class) { return Err("only VST3 audio effects are supported in this slice".into()); }
        let component = create_instance::<IComponent>(&factory, &cid, &vst3::Steinberg::Vst::IComponent_iid, "component")?;
        let processor = component.cast::<IAudioProcessor>().ok_or("the VST3 component has no audio processor")?;
        let (controller, separate_controller) = if let Some(controller) = component.cast::<IEditController>() {
            (Some(controller), false)
        } else {
            let mut controller_cid = [0 as c_char; 16];
            let result = unsafe { component.getControllerClassId(&mut controller_cid) };
            if result == kResultOk && controller_cid != [0 as c_char; 16] {
                (Some(create_instance::<IEditController>(&factory, &controller_cid, &vst3::Steinberg::Vst::IEditController_iid, "controller")?), true)
            } else {
                (None, false)
            }
        };
        // The factory is no longer needed once both halves exist. The module
        // remains loaded in `Instance` until after their final release.
        drop(factory);
        let mut instance = Instance {
            component,
            processor,
            controller,
            separate_controller,
            _host: ComWrapper::new(HostApplication),
            handler: ComWrapper::new(Handler::default()),
            _module: module,
            component_initialized: false,
            controller_initialized: false,
            active: false,
            processing: false,
        };
        instance.initialize()?;
        let latency = instance.configure(rate, offline)?;
        let failed = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(());
        let (sender, retired) = rtrb::RingBuffer::new(1);
        let mut stage = Stage::new(&mut instance, rate, offline, latency, Arc::clone(&failed), Arc::clone(&alive));
        stage.retirement = Some(sender);
        Ok((Self { instance, retired, failed, alive, latency }, stage))
    }

    pub fn collect_retired(&mut self) -> bool {
        if !self.retired.is_abandoned() { return false; }
        drop(self.retired.pop());
        !self.stage_alive()
    }
    pub fn idle(&mut self) -> bool { self.instance.handler.dirty.swap(false, Ordering::AcqRel) }
    pub fn wants_restart(&self) -> bool { self.instance.handler.restart.load(Ordering::Acquire) != 0 }
    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    pub fn latency(&self) -> u32 { self.latency.saturating_add(BLOCK as u32) }
    pub fn stage_alive(&self) -> bool { Arc::strong_count(&self.alive) > 1 }
}

/// A borrowed COM pointer whose owner remains alive until after this stage.
struct AudioPtr<T>(*mut T);
// SAFETY: `Instance` outlives the stage by the same retirement contract as the
// CLAP backend. No pointer is released or dereferenced after the stage stops.
unsafe impl<T> Send for AudioPtr<T> {}

/// The audio-thread half of a VST3 instance.
pub struct Stage {
    processor: AudioPtr<IAudioProcessor>,
    input: [Vec<f32>; 2],
    output: [Vec<f32>; 2],
    ready: [[f32; 2]; BLOCK],
    filled: usize,
    block_start: Transport,
    steady_time: u64,
    sample_rate: f64,
    process_mode: i32,
    running: bool,
    failed: Arc<AtomicBool>,
    _alive: Arc<()>,
    latency: u32,
    retirement: Option<rtrb::Producer<Box<Stage>>>,
}

impl Stage {
    fn new(instance: &Instance, rate: u32, offline: bool, latency: u32, failed: Arc<AtomicBool>, alive: Arc<()>) -> Self {
        Self {
            processor: AudioPtr(instance.processor.as_ptr()),
            input: std::array::from_fn(|_| vec![0.0; BLOCK]),
            output: std::array::from_fn(|_| vec![0.0; BLOCK]),
            ready: [[0.0; 2]; BLOCK],
            filled: 0,
            block_start: Transport::default(),
            steady_time: 0,
            sample_rate: f64::from(rate),
            process_mode: if offline { ProcessModes_::kOffline as i32 } else { ProcessModes_::kRealtime as i32 },
            running: true,
            failed,
            _alive: alive,
            latency: latency.saturating_add(BLOCK as u32),
            retirement: None,
        }
    }

    pub fn output(&self) -> [f32; 2] { self.ready[self.filled] }

    pub fn push_with_cv(&mut self, input: [f32; 2], transport: Transport, volts: f32) {
        // CV modulation arrives with the parameter backend, not this audio slice.
        let _ = volts;
        if self.filled == 0 { self.block_start = transport; }
        self.input[0][self.filled] = input[0];
        self.input[1][self.filled] = input[1];
        self.filled += 1;
        if self.filled == BLOCK {
            self.filled = 0;
            self.run();
        }
    }

    fn run(&mut self) {
        self.ready = [[0.0; 2]; BLOCK];
        if self.failed.load(Ordering::Relaxed) || !self.running { return; }
        for channel in &mut self.output { channel.fill(0.0); }
        let mut input_ptrs = [self.input[0].as_mut_ptr(), self.input[1].as_mut_ptr()];
        let mut output_ptrs = [self.output[0].as_mut_ptr(), self.output[1].as_mut_ptr()];
        let mut input_bus = AudioBusBuffers {
            numChannels: 2,
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 { channelBuffers32: input_ptrs.as_mut_ptr() },
        };
        let mut output_bus = AudioBusBuffers {
            numChannels: 2,
            silenceFlags: 0,
            __field0: AudioBusBuffers__type0 { channelBuffers32: output_ptrs.as_mut_ptr() },
        };
        let start = self.block_start;
        let tempo = if start.bpm > 0.0 { start.bpm } else { 120.0 };
        let mut context: ProcessContext = unsafe { std::mem::zeroed() };
        context.state = (ProcessContext_::StatesAndFlags_::kTempoValid
            | ProcessContext_::StatesAndFlags_::kProjectTimeMusicValid
            | ProcessContext_::StatesAndFlags_::kTimeSigValid
            | ProcessContext_::StatesAndFlags_::kContTimeValid
            | ProcessContext_::StatesAndFlags_::kBarPositionValid
            | if start.playing { ProcessContext_::StatesAndFlags_::kPlaying } else { 0 }) as u32;
        context.sampleRate = self.sample_rate;
        context.projectTimeSamples = self.steady_time as i64;
        context.continousTimeSamples = self.steady_time as i64;
        context.projectTimeMusic = start.beat;
        context.barPositionMusic = (start.beat / 4.0).floor() * 4.0;
        context.tempo = tempo;
        context.timeSigNumerator = 4;
        context.timeSigDenominator = 4;
        let mut data = ProcessData {
            processMode: self.process_mode,
            symbolicSampleSize: SymbolicSampleSizes_::kSample32 as i32,
            numSamples: BLOCK as i32,
            numInputs: 1,
            numOutputs: 1,
            inputs: &mut input_bus,
            outputs: &mut output_bus,
            inputParameterChanges: ptr::null_mut::<IParameterChanges>(),
            outputParameterChanges: ptr::null_mut::<IParameterChanges>(),
            inputEvents: ptr::null_mut::<IEventList>(),
            outputEvents: ptr::null_mut::<IEventList>(),
            processContext: &mut context,
        };
        // SAFETY: all descriptors and channel pointers remain valid for this
        // synchronous call. The owner keeps the COM interfaces alive.
        let result = unsafe {
            ComRef::from_raw(self.processor.0).expect("processor pointer").process(&mut data)
        };
        self.steady_time += BLOCK as u64;
        if result != kResultOk {
            self.failed.store(true, Ordering::Relaxed);
            return;
        }
        for (index, out) in self.ready.iter_mut().enumerate() {
            *out = [self.output[0][index], self.output[1][index]]
                .map(|sample| if sample.is_finite() { sample } else { 0.0 });
        }
    }

    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    pub fn latency(&self) -> u32 { self.latency }

    pub fn reset(&mut self) {
        // VST3 has no processing-reset call in this slice. Clear the bridge;
        // activation itself remains owned by `Instance` on the control thread.
        self.filled = 0;
        self.steady_time = 0;
        self.running = true;
        self.ready.fill([0.0; 2]);
        for channel in &mut self.input { channel.fill(0.0); }
        for channel in &mut self.output { channel.fill(0.0); }
    }

    pub fn retire(mut self: Box<Self>) {
        self.stop();
        let mut sender = self.retirement.take().expect("stage has a return slot");
        assert!(sender.push(self).is_ok());
    }

    /// Stop producing frames. The owner deactivates and terminates COM after
    /// this stage comes back through the retirement queue.
    pub fn stop(&mut self) {
        self.running = false;
    }
}

impl Drop for Stage {
    fn drop(&mut self) {
        // No COM calls or library unloads here: this may run on an audio worker.
        self.stop();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn class_ids_round_trip_without_punctuation() {
        let cid = vst3::uid(0x01234567, 0x89ABCDEF, 0x01234567, 0x89ABCDEF);
        let id = cid_hex(&cid);
        assert_eq!(id, "0123456789ABCDEF0123456789ABCDEF");
        assert_eq!(parse_cid(&id).unwrap(), cid);
        assert_eq!(parse_cid("01234567-89AB-CDEF-0123-456789ABCDEF").unwrap(), cid);
        assert!(parse_cid("not-a-class").is_err());
        assert!(parse_cid("××××××××××××××××").is_err());
    }

    #[test]
    fn effect_categories_are_explicit() {
        let class = ClassInfo {
            cid: [0; 16], name: String::new(), category: "Audio Module Class".into(),
            subcategories: "Fx|Delay".into(), vendor: String::new(),
        };
        assert!(is_effect(&class));
        assert!(!is_effect(&ClassInfo { subcategories: "Instrument|Synth".into(), ..class }));
    }
}
