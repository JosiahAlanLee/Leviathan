// SPDX-License-Identifier: BSD-3-Clause
//! VST3 effect and instrument hosting using the raw MIT/Apache-2.0 bindings.
//!
//! This slice plays one main mono or stereo bus each way with 32-bit samples
//! (instruments may have no input; sidechains and other extra buses stay
//! silent), notes, normalized parameters, saved component/controller state,
//! sample-offset automation and CV modulation.
//! Editors open on Linux. Auxiliary routing remains follow-up work. COM activation,
//! connection and destruction stay on the owner thread; the audio stage only
//! borrows processor and preallocated queue pointers.
#![allow(non_snake_case)]

use crate::clap::Param;
use crate::stage::{Transport, BLOCK, MAX_CHANGES};
use crate::notes::{Notes, Voice, MAX_NOTES};
use crate::{Info, VST3};
use clack_host::utils::ClapId;
use std::cell::UnsafeCell;
use std::collections::BTreeMap;
use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU32, AtomicU64, AtomicU8, Ordering};
use std::sync::{Arc, Mutex};
use vst3::com_scrape_types::Interface;
use vst3::Steinberg::Vst::{
    AudioBusBuffers, AudioBusBuffers__type0, BusDirections_, BusInfo, BusTypes_, Event, Event_,
    IAudioProcessor, IAudioProcessorTrait, IComponent, IComponentHandler,
    IComponentHandler2, IComponentHandler2Trait, IComponentHandlerTrait, IComponentTrait,
    IConnectionPoint, IConnectionPointTrait, IEditController, IEditControllerTrait, IEventList,
    IEventListTrait,    IHostApplication, IHostApplicationTrait, IParameterChanges, IParameterChangesTrait,
    IParamValueQueue, IParamValueQueueTrait, BusDirection, IoModes_, MediaType, MediaTypes_,
    ParameterInfo, ParameterInfo_, ProcessContext, ProcessContext_, ProcessData, ProcessModes_,
    NoteOffEvent, NoteOnEvent, ProcessSetup, RestartFlags_, SpeakerArr, SpeakerArrangement, String128, SymbolicSampleSizes_,
};
use vst3::Steinberg::{
    FUnknown, IBStream, IBStreamTrait, IPluginBaseTrait, IPluginFactory, IPluginFactory2,
    IPluginFactory2Trait, IPluginFactoryTrait, PClassInfo, PClassInfo2, PFactoryInfo, TUID,
    kInvalidArgument, kNotImplemented, kResultFalse, kResultOk, tresult,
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
    /// Released last, after `exit`.
    #[cfg(target_os = "macos")]
    _bundle: Option<Bundle>,
}

impl Module {
    fn open(path: &Path) -> Result<Self, String> {
        let binary = binary_path(path)?;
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
        let bundle = Bundle::open(path).filter(|_| path.is_dir());
        #[cfg(target_os = "macos")]
        {
            let entry = unsafe { library.get::<EntryFn>(b"bundleEntry\0") }.ok().map(|s| *s);
            if let Some(entry) = entry {
                // SAFETY: the symbol has the VST3 bundleEntry signature, and the
                // reference is a CFBundle, or null for a bare library.
                if !unsafe { entry(bundle.as_ref().map_or(ptr::null_mut(), |bundle| bundle.0.as_ptr())) } {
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
        Ok(Self {
            _library: library,
            exit,
            #[cfg(target_os = "macos")]
            _bundle: bundle,
        })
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
fn binary_path(path: &Path) -> Result<PathBuf, String> {
    if !path.is_dir() { return Ok(path.to_owned()); }
    // Info.plist names the executable. Without one, it shares the bundle's name.
    Ok(Bundle::open(path).and_then(|bundle| bundle.executable())
        .unwrap_or_else(|| path.join("Contents/MacOS").join(path.file_stem().unwrap_or_default())))
}

/// A macOS bundle reference, which plug-ins use to find their own resources.
#[cfg(target_os = "macos")]
struct Bundle(ptr::NonNull<c_void>);

#[cfg(target_os = "macos")]
#[link(name = "CoreFoundation", kind = "framework")]
unsafe extern "C" {
    fn CFURLCreateFromFileSystemRepresentation(allocator: *const c_void, path: *const u8, length: isize, folder: u8) -> *mut c_void;
    fn CFURLGetFileSystemRepresentation(url: *const c_void, absolute: u8, path: *mut u8, room: isize) -> u8;
    fn CFBundleCreate(allocator: *const c_void, url: *const c_void) -> *mut c_void;
    fn CFBundleCopyExecutableURL(bundle: *const c_void) -> *mut c_void;
    fn CFRelease(object: *const c_void);
}

#[cfg(target_os = "macos")]
impl Bundle {
    fn open(path: &Path) -> Option<Self> {
        use std::os::unix::ffi::OsStrExt;
        let path = path.canonicalize().ok()?;
        let bytes = path.as_os_str().as_bytes();
        // SAFETY: the path outlives the call, and what is created is released once.
        unsafe {
            let url = CFURLCreateFromFileSystemRepresentation(ptr::null(), bytes.as_ptr(), bytes.len() as isize, 1);
            if url.is_null() { return None; }
            let bundle = CFBundleCreate(ptr::null(), url);
            CFRelease(url);
            ptr::NonNull::new(bundle).map(Self)
        }
    }

    fn executable(&self) -> Option<PathBuf> {
        use std::os::unix::ffi::OsStringExt;
        let mut path = vec![0; 4096];
        // SAFETY: the buffer and its size match, and the URL is released once.
        let found = unsafe {
            let url = CFBundleCopyExecutableURL(self.0.as_ptr());
            if url.is_null() { return None; }
            let found = CFURLGetFileSystemRepresentation(url, 1, path.as_mut_ptr(), path.len() as isize);
            CFRelease(url);
            found
        };
        if found == 0 { return None; }
        path.truncate(path.iter().position(|&byte| byte == 0)?);
        Some(std::ffi::OsString::from_vec(path).into())
    }
}

#[cfg(target_os = "macos")]
impl Drop for Bundle {
    // SAFETY: this value owns one reference.
    fn drop(&mut self) { unsafe { CFRelease(self.0.as_ptr()) } }
}
#[cfg(not(target_os = "macos"))]
fn binary_path(path: &Path) -> Result<PathBuf, String> {
    bundle_binary(path, ARCH_FOLDERS, if cfg!(windows) { "vst3" } else { "so" })
}

/// The bundle folders this build can load, most specific first. The names come
/// from the VST3 bundle layout: `uname -m` on Linux, Steinberg's own on Windows.
#[cfg(not(target_os = "macos"))]
const ARCH_FOLDERS: &[&str] = if cfg!(windows) {
    if cfg!(target_arch = "x86_64") { &["x86_64-win"] }
    else if cfg!(target_arch = "aarch64") { &["arm64-win", "arm64x-win"] }
    else { &["x86-win"] }
} else if cfg!(target_arch = "x86_64") { &["x86_64-linux"] }
    else if cfg!(target_arch = "aarch64") { &["aarch64-linux"] }
    else if cfg!(target_arch = "x86") { &["i686-linux", "i386-linux"] }
    else { &["armv7l-linux"] };

/// The library inside a `.vst3` folder. A single-file plugin is its own library.
/// The library normally shares the bundle's name; if the user renamed the folder,
/// the only library of the right kind is used instead.
#[cfg(any(test, not(target_os = "macos")))]
fn bundle_binary(path: &Path, folders: &[&str], extension: &str) -> Result<PathBuf, String> {
    if !path.is_dir() { return Ok(path.to_owned()); }
    let mut name = path.file_stem().unwrap_or_default().to_owned();
    name.push(".");
    name.push(extension);
    for folder in folders {
        let folder = path.join("Contents").join(folder);
        let named = folder.join(&name);
        if named.is_file() { return Ok(named); }
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        let mut others = entries.flatten().map(|entry| entry.path()).filter(|file| {
            file.is_file() && file.extension().is_some_and(|e| e.eq_ignore_ascii_case(extension))
        });
        if let (Some(only), None) = (others.next(), others.next()) { return Ok(only); }
    }
    Err(format!("{} has no plug-in for this system ({})", path.display(), folders.join(" or ")))
}

fn text<const N: usize>(value: &[c_char; N]) -> String {
    let bytes: Vec<u8> = value.iter().take_while(|&&c| c != 0).map(|&c| c as u8).collect();
    String::from_utf8_lossy(&bytes).into_owned()
}

fn wide_text(value: &String128) -> String {
    let units: Vec<u16> = value.iter().take_while(|&&c| c != 0).copied().collect();
    String::from_utf16_lossy(&units)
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

#[path = "vst3_editor.rs"]
mod editor;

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

// The host and native editor share the producer, never the audio consumer.
// Preallocate the snapshot slots so performEdit needs no heap work.
struct EditWriter {
    changes: rtrb::Producer<(u32, f64, bool)>,
    sent: u64,
    values: BTreeMap<u32, (u64, f64)>,
}

#[derive(Default)]
struct Handler {
    writer: Mutex<Option<EditWriter>>,
    dirty: AtomicBool,
    restart: AtomicI32,
}
impl Handler {
    fn enqueue(&self, id: u32, value: f64, editor: bool) -> bool {
        // Some controllers call from their own drawing thread. Never wait
        // for the UI or invoke plug-in code while holding the producer.
        let Ok(mut guard) = self.writer.try_lock() else { return false };
        let Some(writer) = guard.as_mut() else { return false };
        let Some(slot) = writer.values.get_mut(&id) else { return false };
        if writer.changes.push((id, value, editor)).is_err() { return false; }
        writer.sent += 1;
        *slot = (writer.sent, value);
        true
    }
}
impl Class for Handler { type Interfaces = (IComponentHandler, IComponentHandler2); }
impl IComponentHandlerTrait for Handler {
    unsafe fn beginEdit(&self, _id: u32) -> tresult { kResultOk }
    unsafe fn performEdit(&self, id: u32, value: f64) -> tresult {
        if !value.is_finite() { return kInvalidArgument; }
        self.dirty.store(true, Ordering::Release);
        if self.enqueue(id, value.clamp(0.0, 1.0), true) { kResultOk } else { kResultFalse }
    }
    unsafe fn endEdit(&self, _id: u32) -> tresult { kResultOk }
    unsafe fn restartComponent(&self, flags: i32) -> tresult {
        self.restart.fetch_or(flags, Ordering::AcqRel);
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

const CURVE_CAPACITY: usize = MAX_CHANGES;
// A block can carry a full batch of edits and a full set of curves. Two extra
// queues let it restore an old route and establish a new one.
const QUEUE_CAPACITY: usize = MAX_CHANGES * 2 + 2;
// Base automation and its modulated replacement can share a sample offset.
const POINT_CAPACITY: usize = MAX_CHANGES + BLOCK * 2 + 1;
const MAX_STATE_BYTES: usize = 64 * 1024 * 1024;

#[derive(Clone, Copy, Default)]
struct Point {
    offset: i32,
    value: f64,
}

/// A fixed-capacity queue lent to the audio thread. Its ComWrapper remains in
/// `Instance`, so the final COM release and Arc drop happen on the owner thread.
struct ParamValueQueue {
    id: UnsafeCell<u32>,
    points: UnsafeCell<[Point; POINT_CAPACITY]>,
    len: UnsafeCell<usize>,
}

// SAFETY: only the single audio stage mutates these cells while processing.
// The owner does not access a queue until that stage has been retired.
unsafe impl Sync for ParamValueQueue {}

impl ParamValueQueue {
    fn new() -> Self {
        Self {
            id: UnsafeCell::new(0),
            points: UnsafeCell::new([Point { offset: 0, value: 0.0 }; POINT_CAPACITY]),
            len: UnsafeCell::new(0),
        }
    }

    fn reset(&self) {
        unsafe {
            *self.id.get() = 0;
            *self.len.get() = 0;
        }
    }

    fn push(&self, offset: i32, value: f64) -> Option<usize> {
        if offset < 0 || offset >= BLOCK as i32 || !value.is_finite() {
            return None;
        }
        unsafe {
            let len = *self.len.get();
            if len == POINT_CAPACITY {
                return None;
            }
            (*self.points.get())[len] = Point { offset, value };
            *self.len.get() = len + 1;
            Some(len)
        }
    }
}

impl Class for ParamValueQueue {
    type Interfaces = (IParamValueQueue,);
}

impl IParamValueQueueTrait for ParamValueQueue {
    unsafe fn getParameterId(&self) -> u32 {
        unsafe { *self.id.get() }
    }

    unsafe fn getPointCount(&self) -> i32 {
        unsafe { *self.len.get() as i32 }
    }

    unsafe fn getPoint(&self, index: i32, offset: *mut i32, value: *mut f64) -> tresult {
        if index < 0 || offset.is_null() || value.is_null() {
            return kInvalidArgument;
        }
        unsafe {
            let len = *self.len.get();
            if index as usize >= len {
                return kInvalidArgument;
            }
            let point = (*self.points.get())[index as usize];
            *offset = point.offset;
            *value = point.value;
        }
        kResultOk
    }

    unsafe fn addPoint(&self, offset: i32, value: f64, index: *mut i32) -> tresult {
        let Some(point) = self.push(offset, value) else {
            return kResultFalse;
        };
        if let Some(index) = unsafe { index.as_mut() } {
            *index = point as i32;
        }
        kResultOk
    }
}

struct ParameterChanges {
    queues: [ComWrapper<ParamValueQueue>; QUEUE_CAPACITY],
    len: UnsafeCell<usize>,
}

// SAFETY: as above, only the audio stage mutates the queue list and its cells.
unsafe impl Sync for ParameterChanges {}

impl ParameterChanges {
    fn new() -> Self {
        Self {
            queues: std::array::from_fn(|_| ComWrapper::new(ParamValueQueue::new())),
            len: UnsafeCell::new(0),
        }
    }

    fn reset(&self) {
        unsafe { *self.len.get() = 0; }
        for queue in &self.queues {
            queue.reset();
        }
    }

    fn queue(&self, id: u32) -> Option<(usize, &ComWrapper<ParamValueQueue>)> {
        unsafe {
            let len = *self.len.get();
            for index in 0..len {
                let queue = &self.queues[index];
                if *queue.id.get() == id {
                    return Some((index, queue));
                }
            }
            if len == QUEUE_CAPACITY {
                return None;
            }
            let queue = &self.queues[len];
            queue.reset();
            *queue.id.get() = id;
            *self.len.get() = len + 1;
            Some((len, queue))
        }
    }

    fn add_point(&self, id: u32, offset: i32, value: f64) -> bool {
        self.queue(id).and_then(|(_, queue)| queue.push(offset, value)).is_some()
    }
}

impl Class for ParameterChanges {
    type Interfaces = (IParameterChanges,);
}

impl IParameterChangesTrait for ParameterChanges {
    unsafe fn getParameterCount(&self) -> i32 {
        unsafe { *self.len.get() as i32 }
    }

    unsafe fn getParameterData(&self, index: i32) -> *mut IParamValueQueue {
        if index < 0 || index as usize >= unsafe { *self.len.get() } {
            return ptr::null_mut();
        }
        self.queues[index as usize]
            .as_com_ref::<IParamValueQueue>()
            .expect("queue interface")
            .as_ptr()
    }

    unsafe fn addParameterData(&self, id: *const u32, index: *mut i32) -> *mut IParamValueQueue {
        let Some(id) = (unsafe { id.as_ref() }) else {
            return ptr::null_mut();
        };
        let Some((queue_index, queue)) = self.queue(*id) else {
            return ptr::null_mut();
        };
        if let Some(index) = unsafe { index.as_mut() } {
            *index = queue_index as i32;
        }
        queue.as_com_ref::<IParamValueQueue>().expect("queue interface").as_ptr()
    }
}

/// This block's notes, lent to the plug-in like the parameter queues above.
struct EventList {
    events: UnsafeCell<[Event; MAX_NOTES]>,
    len: UnsafeCell<usize>,
}

// SAFETY: as above, only the audio stage mutates these cells.
unsafe impl Sync for EventList {}

impl EventList {
    fn new() -> Self {
        // SAFETY: an event is plain data, and all zeroes is a valid note-on.
        Self { events: UnsafeCell::new([unsafe { std::mem::zeroed() }; MAX_NOTES]), len: UnsafeCell::new(0) }
    }

    fn fill(&self, notes: &Notes) {
        let notes = notes.events();
        // SAFETY: only the audio stage calls this, and never during process().
        let (events, len) = unsafe { (&mut *self.events.get(), &mut *self.len.get()) };
        *len = notes.len();
        for (event, note) in events.iter_mut().zip(notes) {
            *event = unsafe { std::mem::zeroed() };
            event.sampleOffset = note.frame as i32;
            if note.on {
                event.r#type = Event_::EventTypes_::kNoteOnEvent as u16;
                event.__field0.noteOn = NoteOnEvent {
                    channel: 0, pitch: i16::from(note.key), tuning: 0.0,
                    velocity: note.velocity, length: 0, noteId: note.id,
                };
            } else {
                event.r#type = Event_::EventTypes_::kNoteOffEvent as u16;
                event.__field0.noteOff = NoteOffEvent {
                    channel: 0, pitch: i16::from(note.key), velocity: 0.0,
                    noteId: note.id, tuning: 0.0,
                };
            }
        }
    }
}

impl Class for EventList {
    type Interfaces = (IEventList,);
}

impl IEventListTrait for EventList {
    unsafe fn getEventCount(&self) -> i32 { unsafe { *self.len.get() as i32 } }
    unsafe fn getEvent(&self, index: i32, event: *mut Event) -> tresult {
        if event.is_null() || index < 0 || index as usize >= unsafe { *self.len.get() } {
            return kInvalidArgument;
        }
        unsafe { *event = (*self.events.get())[index as usize]; }
        kResultOk
    }
    // Input only.
    unsafe fn addEvent(&self, _event: *mut Event) -> tresult { kNotImplemented }
}

#[derive(Default)]
struct MemoryState {
    bytes: Vec<u8>,
    position: usize,
}

/// Owner-thread IBStream used for VST3 state calls. No stream is exposed to the
/// audio callback, so growing this Vec cannot violate the real-time contract.
#[derive(Default)]
struct MemoryStream {
    state: UnsafeCell<MemoryState>,
}

impl MemoryStream {
    fn from_bytes(bytes: &[u8]) -> Self {
        Self {
            state: UnsafeCell::new(MemoryState { bytes: bytes.to_vec(), position: 0 }),
        }
    }

    fn bytes(&self) -> Vec<u8> {
        unsafe { (*self.state.get()).bytes.clone() }
    }
}

impl Class for MemoryStream {
    type Interfaces = (IBStream,);
}

impl IBStreamTrait for MemoryStream {
    unsafe fn read(
        &self,
        buffer: *mut c_void,
        num_bytes: i32,
        num_read: *mut i32,
    ) -> tresult {
        if num_bytes < 0 || num_bytes as usize > MAX_STATE_BYTES
            || (num_bytes > 0 && buffer.is_null())
        {
            return kInvalidArgument;
        }
        unsafe {
            let state = &mut *self.state.get();
            let available = state.bytes.len().saturating_sub(state.position);
            let count = available.min(num_bytes as usize);
            if count > 0 {
                ptr::copy_nonoverlapping(
                    state.bytes[state.position..].as_ptr(),
                    buffer.cast::<u8>(),
                    count,
                );
                state.position += count;
            }
            if let Some(num_read) = num_read.as_mut() {
                *num_read = count as i32;
            }
        }
        kResultOk
    }

    unsafe fn write(
        &self,
        buffer: *mut c_void,
        num_bytes: i32,
        num_written: *mut i32,
    ) -> tresult {
        if num_bytes < 0 || num_bytes as usize > MAX_STATE_BYTES
            || (num_bytes > 0 && buffer.is_null())
        {
            return kInvalidArgument;
        }
        unsafe {
            let state = &mut *self.state.get();
            let end = state.position.saturating_add(num_bytes as usize);
            if end > MAX_STATE_BYTES {
                return kInvalidArgument;
            }
            if end > state.bytes.len() {
                state.bytes.resize(end, 0);
            }
            if num_bytes > 0 {
                ptr::copy_nonoverlapping(
                    buffer.cast::<u8>(),
                    state.bytes[state.position..].as_mut_ptr(),
                    num_bytes as usize,
                );
            }
            state.position = end;
            if let Some(num_written) = num_written.as_mut() {
                *num_written = num_bytes;
            }
        }
        kResultOk
    }

    unsafe fn seek(&self, position: i64, mode: i32, result: *mut i64) -> tresult {
        unsafe {
            let state = &mut *self.state.get();
            let base = match mode {
                0 => 0_i128,
                1 => state.position as i128,
                2 => state.bytes.len() as i128,
                _ => return kInvalidArgument,
            };
            let next = base + i128::from(position);
            if next < 0 || next > MAX_STATE_BYTES as i128 {
                return kInvalidArgument;
            }
            state.position = next as usize;
            if let Some(result) = result.as_mut() {
                *result = next as i64;
            }
        }
        kResultOk
    }

    unsafe fn tell(&self, position: *mut i64) -> tresult {
        let Some(position) = (unsafe { position.as_mut() }) else {
            return kInvalidArgument;
        };
        *position = unsafe { (*self.state.get()).position as i64 };
        kResultOk
    }
}

fn stream_ptr(stream: &ComWrapper<MemoryStream>) -> *mut IBStream {
    stream.as_com_ref::<IBStream>().expect("stream interface").as_ptr()
}

const STATE_MAGIC: &[u8; 8] = b"LEVVST3\0";
const STATE_VERSION: u32 = 1;
const COMPONENT_STATE: u32 = 1;
const CONTROLLER_STATE: u32 = 2;
const STATE_HEADER: usize = 24;

fn encode_state(
    component: Option<Vec<u8>>,
    controller: Option<Vec<u8>>,
) -> Result<Option<Vec<u8>>, String> {
    if component.is_none() && controller.is_none() {
        return Ok(None);
    }
    let component_len = component.as_ref().map_or(0, Vec::len);
    let controller_len = controller.as_ref().map_or(0, Vec::len);
    let total = STATE_HEADER.checked_add(component_len).and_then(|n| n.checked_add(controller_len))
        .ok_or("VST3 state is too large")?;
    if total > MAX_STATE_BYTES || component_len > u32::MAX as usize || controller_len > u32::MAX as usize {
        return Err("VST3 state is too large".into());
    }
    let mut bytes = Vec::with_capacity(total);
    bytes.extend_from_slice(STATE_MAGIC);
    bytes.extend_from_slice(&STATE_VERSION.to_le_bytes());
    let flags = u32::from(component.is_some()) * COMPONENT_STATE
        + u32::from(controller.is_some()) * CONTROLLER_STATE;
    bytes.extend_from_slice(&flags.to_le_bytes());
    bytes.extend_from_slice(&(component_len as u32).to_le_bytes());
    bytes.extend_from_slice(&(controller_len as u32).to_le_bytes());
    if let Some(component) = component {
        bytes.extend_from_slice(&component);
    }
    if let Some(controller) = controller {
        bytes.extend_from_slice(&controller);
    }
    Ok(Some(bytes))
}

fn decode_state(bytes: &[u8]) -> Result<(Option<&[u8]>, Option<&[u8]>), String> {
    if bytes.len() < STATE_HEADER || &bytes[..8] != STATE_MAGIC {
        return Err("invalid VST3 state envelope".into());
    }
    let word = |offset: usize| u32::from_le_bytes(bytes[offset..offset + 4].try_into().expect("word"));
    if word(8) != STATE_VERSION {
        return Err("unsupported VST3 state version".into());
    }
    let flags = word(12);
    if flags & !(COMPONENT_STATE | CONTROLLER_STATE) != 0 {
        return Err("invalid VST3 state flags".into());
    }
    let component_len = word(16) as usize;
    let controller_len = word(20) as usize;
    if (flags & COMPONENT_STATE == 0 && component_len != 0)
        || (flags & CONTROLLER_STATE == 0 && controller_len != 0)
    {
        return Err("invalid VST3 state lengths".into());
    }
    let component_end = STATE_HEADER.checked_add(component_len).ok_or("invalid VST3 state")?;
    let end = component_end.checked_add(controller_len).ok_or("invalid VST3 state")?;
    if end != bytes.len() || end > MAX_STATE_BYTES {
        return Err("invalid VST3 state length".into());
    }
    let component = (flags & COMPONENT_STATE != 0)
        .then_some(&bytes[STATE_HEADER..component_end]);
    let controller = (flags & CONTROLLER_STATE != 0).then_some(&bytes[component_end..end]);
    Ok((component, controller))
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

fn is_instrument(class: &ClassInfo) -> bool {
    class.category == "Audio Module Class"
        && class.subcategories.split('|').any(|part| part.eq_ignore_ascii_case("Instrument"))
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
        let (effect, instrument) = (is_effect(&class), is_instrument(&class));
        Info {
            id: cid_hex(&class.cid),
            name: class.name,
            vendor,
            format: VST3.into(),
            path: path.to_owned(),
            effect,
            instrument,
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

fn read_params(controller: Option<&ComPtr<IEditController>>) -> Result<Vec<Param>, String> {
    let Some(controller) = controller else { return Ok(Vec::new()) };
    let count = unsafe { controller.getParameterCount() };
    if !(0..=4096).contains(&count) {
        return Err("the VST3 controller returned an invalid parameter count".into());
    }
    let mut params = Vec::new();
    for index in 0..count {
        let mut raw: ParameterInfo = unsafe { std::mem::zeroed() };
        if unsafe { controller.getParameterInfo(index, &mut raw) } != kResultOk {
            return Err(format!("the VST3 controller did not describe parameter {index}"));
        }
        if raw.flags & ParameterInfo_::ParameterFlags_::kIsHidden != 0 {
            continue;
        }
        let id = ClapId::from_raw(raw.id)
            .ok_or("a VST3 parameter uses the host's reserved ID")?;
        // Some shipping plug-ins report defaults outside the normalized range.
        // The default only serves the slider's reset, so keep the plug-in.
        let default = if raw.defaultNormalizedValue.is_finite() {
            raw.defaultNormalizedValue.clamp(0.0, 1.0)
        } else {
            0.0
        };
        let title = wide_text(&raw.title);
        let read_only = raw.flags & ParameterInfo_::ParameterFlags_::kIsReadOnly != 0;
        params.push(Param {
            id,
            // VST3 has no separate modulation flag or modulation event. The
            // host adds CV to automatable, writable normalized values instead.
            modulatable: raw.flags & ParameterInfo_::ParameterFlags_::kCanAutomate != 0 && !read_only,
            per_voice: false,
            name: if title.is_empty() { wide_text(&raw.shortTitle) } else { title },
            group: String::new(),
            min: 0.0,
            max: 1.0,
            default,
            stepped: raw.stepCount > 0,
            read_only,
        });
    }
    Ok(params)
}

struct Instance {
    component: ComPtr<IComponent>,
    processor: ComPtr<IAudioProcessor>,
    controller: Option<ComPtr<IEditController>>,
    separate_controller: bool,
    _host: ComWrapper<HostApplication>,
    handler: ComWrapper<Handler>,
    parameter_changes: ComWrapper<ParameterChanges>,
    /// Only for a plug-in that has an event input.
    events: Option<ComWrapper<EventList>>,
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

    fn restore_state(&mut self, bytes: &[u8]) -> Result<(), String> {
        let (component_bytes, controller_bytes) = decode_state(bytes)?;
        if let Some(bytes) = component_bytes {
            let stream = ComWrapper::new(MemoryStream::from_bytes(bytes));
            let result = unsafe { self.component.setState(stream_ptr(&stream)) };
            if result != kResultOk {
                return Err(format!("VST3 component state restore failed (0x{result:08x})"));
            }
            // The controller learns the processor's settings from the component
            // state, whether or not it has a state of its own. Many save none.
            self.sync_controller(bytes)?;
        }
        if let Some(bytes) = controller_bytes {
            let controller = self.controller.as_ref()
                .ok_or("the VST3 state has controller data but no controller")?;
            let controller_state = ComWrapper::new(MemoryStream::from_bytes(bytes));
            let result = unsafe { controller.setState(stream_ptr(&controller_state)) };
            if result != kResultOk {
                return Err(format!("VST3 controller state restore failed (0x{result:08x})"));
            }
        }
        Ok(())
    }

    /// Show the controller the processor's settings. Support is optional.
    fn sync_controller(&self, component_state: &[u8]) -> Result<(), String> {
        let Some(controller) = &self.controller else { return Ok(()) };
        let stream = ComWrapper::new(MemoryStream::from_bytes(component_state));
        let result = unsafe { controller.setComponentState(stream_ptr(&stream)) };
        if ![kResultOk, kResultFalse, kNotImplemented].contains(&result) {
            return Err(format!("VST3 controller component-state restore failed (0x{result:08x})"));
        }
        Ok(())
    }

    fn save_state(&self) -> Result<Option<Vec<u8>>, String> {
        let component_stream = ComWrapper::new(MemoryStream::default());
        let component_result = unsafe { self.component.getState(stream_ptr(&component_stream)) };
        let component = if component_result == kResultOk {
            Some(component_stream.bytes())
        } else if component_result == kNotImplemented {
            None
        } else {
            return Err(format!("VST3 component state save failed (0x{component_result:08x})"));
        };
        let controller = if let Some(controller) = &self.controller {
            let stream = ComWrapper::new(MemoryStream::default());
            let result = unsafe { controller.getState(stream_ptr(&stream)) };
            if result == kResultOk {
                Some(stream.bytes())
            } else if result == kNotImplemented {
                None
            } else {
                return Err(format!("VST3 controller state save failed (0x{result:08x})"));
            }
        } else {
            None
        };
        encode_state(component, controller)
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

    fn configure(&mut self, rate: u32, offline: bool) -> Result<(u32, [Vec<usize>; 2], bool), String> {
        if rate == 0 { return Err("the sample rate must be nonzero".into()); }
        if offline {
            unsafe { self.component.setIoMode(IoModes_::kOfflineProcessing as i32) };
        }
        let input_direction = BusDirections_::kInput as BusDirection;
        let output_direction = BusDirections_::kOutput as BusDirection;
        let audio = MediaTypes_::kAudio as MediaType;
        // Ask for stereo on the main buses and leave sidechains and other extra
        // buses as they are. Whatever a refusal leaves behind is checked below.
        let mut arrangements = [Vec::new(), Vec::new()];
        for (direction, list) in [input_direction, output_direction].into_iter().zip(&mut arrangements) {
            let count = unsafe { self.component.getBusCount(audio, direction) };
            // Instruments usually have no audio input at all.
            let least = i32::from(direction == output_direction);
            if !(least..=MAX_BUSES).contains(&count) {
                return Err("the VST3 plug-in has no audio output, or too many buses".into());
            }
            for index in 0..count {
                let mut current: SpeakerArrangement = SpeakerArr::kEmpty;
                unsafe { self.processor.getBusArrangement(direction, index, &mut current) };
                let main = index == 0 && self.bus(audio, direction, index)?.busType == BusTypes_::kMain as i32;
                list.push(if main { SpeakerArr::kStereo } else { current });
            }
        }
        let [inputs, outputs] = &mut arrangements;
        unsafe {
            self.processor.setBusArrangements(
                inputs.as_mut_ptr(), inputs.len() as i32, outputs.as_mut_ptr(), outputs.len() as i32,
            )
        };
        let mut channels = [Vec::new(), Vec::new()];
        let mut main_input = false;
        for ((direction, list), requested) in [input_direction, output_direction].into_iter()
            .zip(&mut channels).zip(&arrangements)
        {
            for index in 0..requested.len() {
                let bus = self.bus(audio, direction, index as i32)?;
                let main = index == 0 && bus.busType == BusTypes_::kMain as i32;
                if index == 0 && direction == output_direction && !main {
                    return Err("the VST3 plug-in has no main audio output".into());
                }
                if main && !(1..=2).contains(&bus.channelCount) {
                    return Err(format!("the VST3 plug-in has {} channels on a main bus; only mono and stereo are supported", bus.channelCount));
                }
                // An instrument's only input may be a sidechain, which stays silent.
                if direction == input_direction { main_input |= main; }
                if !(0..=MAX_BUS_CHANNELS).contains(&bus.channelCount) {
                    return Err("a VST3 audio bus has an unsupported channel count".into());
                }
                list.push(bus.channelCount as usize);
            }
        }
        if unsafe { self.processor.canProcessSampleSize(SymbolicSampleSizes_::kSample32 as i32) } != kResultOk {
            return Err("the VST3 plug-in does not accept 32-bit samples".into());
        }
        let mut setup: ProcessSetup = unsafe { std::mem::zeroed() };
        setup.processMode = if offline { ProcessModes_::kOffline as i32 } else { ProcessModes_::kRealtime as i32 };
        setup.symbolicSampleSize = SymbolicSampleSizes_::kSample32 as i32;
        setup.maxSamplesPerBlock = BLOCK as i32;
        setup.sampleRate = f64::from(rate);
        let result = unsafe { self.processor.setupProcessing(&mut setup) };
        if result != kResultOk { return Err("VST3 setupProcessing failed".into()); }
        for (direction, list) in [input_direction, output_direction].into_iter().zip(&channels) {
            let main = usize::from(direction == output_direction || main_input);
            if main == 1 && unsafe { self.component.activateBus(audio, direction, 0, 1) } != kResultOk {
                return Err("the VST3 plug-in refused its main audio bus".into());
            }
            for index in main..list.len() {
                // Extra buses are not routed. Refusing to switch one off is harmless:
                // the stage gives every bus valid, silent buffers.
                unsafe { self.component.activateBus(audio, direction, index as i32, 0) };
            }
        }
        let events = MediaTypes_::kEvent as MediaType;
        if unsafe { self.component.getBusCount(events, input_direction) } > 0 {
            // Some plug-ins listen without implementing the switch.
            unsafe { self.component.activateBus(events, input_direction, 0, 1) };
            self.events = Some(ComWrapper::new(EventList::new()));
        }
        let result = unsafe { self.component.setActive(1) };
        if result != kResultOk { return Err("VST3 setActive(true) failed".into()); }
        self.active = true;
        // Only a notification: many plug-ins leave it unimplemented.
        unsafe { self.processor.setProcessing(1) };
        self.processing = true;
        Ok((unsafe { self.processor.getLatencySamples() }, channels, main_input))
    }

    fn bus(&self, media: MediaType, direction: BusDirection, index: i32) -> Result<BusInfo, String> {
        let mut bus: BusInfo = unsafe { std::mem::zeroed() };
        if unsafe { self.component.getBusInfo(media, direction, index, &mut bus) } != kResultOk {
            return Err("the VST3 plug-in did not describe its audio bus".into());
        }
        Ok(bus)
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
    /// First, so that a window closes before its plug-in does.
    editor: Option<editor::Editor>,
    plugin_loop: bool,
    instance: Instance,
    retired: rtrb::Consumer<Box<Stage>>,
    pub(crate) updates: crate::curve_update::Writer<u32>,
    pub(crate) feedback: rtrb::Consumer<(f64, u32, f64)>,
    applied: Arc<AtomicU64>,
    modulation: Arc<AtomicU64>,
    audition: Arc<AtomicU64>,
    audition_hz: Arc<AtomicU32>,
    params: Vec<Param>,
    pub(crate) takes_notes: bool,
    pub(crate) lanes: Arc<AtomicU8>,
    failed: Arc<AtomicBool>,
    alive: Arc<()>,
    latency: u32,
}

impl Plugin {
    pub fn load(path: &Path, id: &str, state: Option<&[u8]>, edits: &[(u32, f64)], rate: u32, offline: bool) -> Result<(Self, Stage), String> {
        let cid = parse_cid(id)?;
        let module = Module::open(path)?;
        let factory = module.factory()?;
        let class = classes(&factory)?.into_iter().find(|class| class.cid == cid)
            .ok_or_else(|| "the VST3 class ID is not present in this file".to_string())?;
        if class.category != "Audio Module Class" { return Err("the VST3 class is not an audio plug-in".into()); }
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
            parameter_changes: ComWrapper::new(ParameterChanges::new()),
            events: None,
            _module: module,
            component_initialized: false,
            controller_initialized: false,
            active: false,
            processing: false,
        };
        instance.initialize()?;
        if let Some(state) = state {
            instance.restore_state(state)?;
        } else if instance.separate_controller {
            // A new pair should agree before its first edit. Nothing is being
            // restored, so a refusal only leaves the controller's own defaults.
            let stream = ComWrapper::new(MemoryStream::default());
            if unsafe { instance.component.getState(stream_ptr(&stream)) } == kResultOk {
                let _ = instance.sync_controller(&stream.bytes());
            }
        }
        let params = read_params(instance.controller.as_ref())?;
        for &(raw, value) in edits {
            ClapId::from_raw(raw).ok_or("invalid VST3 parameter ID")?;
            if !value.is_finite() {
                return Err("invalid VST3 parameter value".into());
            }
            let controller = instance.controller.as_ref()
                .ok_or("this VST3 plug-in has no controller for parameter restore")?;
            let result = unsafe { controller.setParamNormalized(raw, value.clamp(0.0, 1.0)) };
            if result != kResultOk {
                return Err(format!("VST3 parameter restore failed for {raw} (0x{result:08x})"));
            }
        }
        let (latency, channels, main_input) = instance.configure(rate, offline)?;
        // Loading is over, so requests made during it are already satisfied.
        instance.handler.restart.store(0, Ordering::Release);
        let failed = Arc::new(AtomicBool::new(false));
        let alive = Arc::new(());
        let applied = Arc::new(AtomicU64::new(0));
        let (mut changes, receiver) = rtrb::RingBuffer::new(MAX_CHANGES + edits.len());
        let (sender, retired) = rtrb::RingBuffer::new(1);
        let mut stage = Stage::new(
            &instance, channels, main_input, &params, rate, offline, latency, receiver, Arc::clone(&applied),
            Arc::clone(&failed), Arc::clone(&alive),
        );
        stage.retirement = Some(sender);
        let (updates, rx) = crate::curve_update::pair();
        stage.updates = Some(rx);
        let (tx, feedback) = rtrb::RingBuffer::new(1024);
        stage.feedback = Some(tx);
        // The controller has these values already; the processor only hears of
        // them through parameter changes, so they stay pending until played.
        let sent = edits.len() as u64;
        let mut values: BTreeMap<_, _> = edits.iter().zip(1..).map(|(&(id, value), sequence)| {
            let value = value.clamp(0.0, 1.0);
            changes.push((id, value, false)).expect("the queue has room for every saved edit");
            (id, (sequence, value))
        }).collect();
        for param in params.iter().filter(|p| !p.read_only) {
            values.entry(param.id.get()).or_insert((0, 0.0));
        }
        *instance.handler.writer.lock().map_err(|_| "VST3 edit queue unavailable")? =
            Some(EditWriter { changes, sent, values });
        Ok((Self {
            editor: None,
            plugin_loop: cfg!(target_os = "linux") && id.eq_ignore_ascii_case("ABCDEF019182FAEB43686F774A646F78"),
            updates, feedback,
            instance, retired, applied,
            modulation: stage.modulation.clone(),
            audition: stage.audition.clone(),
            audition_hz: stage.audition_hz.clone(),
            takes_notes: stage.takes_notes(), lanes: stage.lanes.clone(),
            params, failed, alive, latency,
        }, stage))
    }

    pub fn params(&self) -> &[Param] { &self.params }

    pub fn value(&mut self, index: usize) -> Option<f64> {
        let id = self.params.get(index)?.id.get();
        let controller = self.instance.controller.as_ref()?;
        let value = unsafe { controller.getParamNormalized(id) };
        value.is_finite().then_some(value)
    }

    pub fn value_text(&mut self, index: usize, value: f64) -> Option<String> {
        let id = self.params.get(index)?.id.get();
        if !value.is_finite() { return None; }
        let controller = self.instance.controller.as_ref()?;
        let mut buffer = [0_u16; 128];
        let result = unsafe { controller.getParamStringByValue(id, value.clamp(0.0, 1.0), &mut buffer) };
        (result == kResultOk).then(|| wide_text(&buffer))
    }

    /// Queue a normalized value for the next audio block and update the
    /// controller on the owner thread. False means the edit was not accepted.
    pub fn set(&mut self, index: usize, value: f64) -> bool {
        let Some(param) = self.params.get(index).cloned() else { return false };
        if !value.is_finite() || param.read_only { return false; }
        let value = value.clamp(param.min, param.max);
        let Some(controller) = self.instance.controller.as_ref() else { return false };
        let id = param.id.get();
        let previous = unsafe { controller.getParamNormalized(id) };
        if unsafe { controller.setParamNormalized(id, value) } != kResultOk { return false; }
        if !self.instance.handler.enqueue(id, value, false) {
            unsafe { controller.setParamNormalized(id, previous) };
            return false;
        }
        true
    }

    /// Temporary normalized modulation (zero Hz holds the offset, otherwise
    /// sine) on this instance. None restores the patch route.
    pub fn audition(&self, target: Option<(u32, f32, f32)>) -> bool {
        let route = target.and_then(|(id, depth, hz)| {
            let param = self.params.iter().find(|p| p.id.get() == id && p.modulatable)?;
            let span = (param.max - param.min) as f32 * depth.clamp(-1., 1.);
            if !span.is_finite() || !hz.is_finite() { return None; }
            self.audition_hz.store(
                (if hz == 0. { 0. } else { hz.clamp(0.05, 12.) }).to_bits(),
                Ordering::Relaxed,
            );
            Some((u64::from(id) << 32) | u64::from(span.to_bits()))
        });
        self.audition.store(route.unwrap_or(u64::MAX), Ordering::Release);
        target.is_none() || route.is_some()
    }

    /// Publish one stable parameter ID and signed normalized depth together.
    /// A full-scale (10 V) input adds depth to the normalized base value.
    pub fn modulate(&self, target: Option<(u32, f32)>) -> bool {
        let route = target.and_then(|(id, depth)| {
            let param = self.params.iter().find(|p| p.id.get() == id && p.modulatable)?;
            let span = (param.max - param.min) as f32 * depth.clamp(-1., 1.);
            span.is_finite().then_some((u64::from(id) << 32) | u64::from(span.to_bits()))
        });
        self.modulation.store(route.unwrap_or(u64::MAX), Ordering::Release);
        target.is_none() || route.is_some()
    }

    /// Sample the acknowledgement BEFORE reading state. If a block completes
    /// during save, replaying the same absolute value on load is harmless.
    pub fn snapshot(&mut self) -> Result<(Option<Vec<u8>>, Vec<(u32, f64)>), String> {
        let applied = self.applied.load(Ordering::Acquire);
        let state = self.instance.save_state()?;
        let cutoff = if state.is_some() { applied } else { 0 };
        let guard = self.instance.handler.writer.lock().map_err(|_| "VST3 edit queue unavailable")?;
        let writer = guard.as_ref().ok_or("VST3 edit queue missing")?;
        let pending = writer.values.iter().filter_map(|(&id, &(seq, value))|
            (seq > cutoff).then_some((id, value))).collect();
        Ok((state, pending))
    }

    #[cfg(test)]
    pub(crate) fn save(&mut self) -> Result<Option<Vec<u8>>, String> {
        self.instance.save_state()
    }

    pub fn collect_retired(&mut self) -> bool {
        if !self.retired.is_abandoned() { return false; }
        drop(self.retired.pop());
        !self.stage_alive()
    }
    /// Pump the native editor. Processor edits can also arrive between calls.
    pub fn idle(&mut self) -> bool {
        if self.editor.as_ref().is_some_and(|editor| !editor.run()) {
            self.close_editor();
        }
        self.instance.handler.dirty.swap(false, Ordering::AcqRel)
    }

    pub fn has_editor(&self) -> bool { crate::window::AVAILABLE && self.instance.controller.is_some() }

    pub fn open_editor(&mut self, title: &str) -> Result<(), String> {
        if self.editor.is_none() {
            let controller = self.instance.controller.as_ref().ok_or("this plug-in has no window of its own")?;
            self.editor = Some(editor::Editor::open(controller, title, self.plugin_loop)?);
        }
        Ok(())
    }
    pub fn editor_open(&self) -> bool { self.editor.is_some() }
    pub fn close_editor(&mut self) { self.editor = None; }

    /// Value and title changes need no reload; the inspector reads those live.
    pub fn wants_restart(&self) -> bool {
        const RELOAD: i32 = (RestartFlags_::kReloadComponent | RestartFlags_::kIoChanged
            | RestartFlags_::kLatencyChanged) as i32;
        self.instance.handler.restart.load(Ordering::Acquire) & RELOAD != 0
    }
    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    pub fn latency(&self) -> u32 { self.latency.saturating_add(BLOCK as u32) }
    pub fn stage_alive(&self) -> bool { Arc::strong_count(&self.alive) > 1 }
}

/// A borrowed COM pointer whose owner remains alive until after this stage.
struct AudioPtr<T>(*mut T);
// SAFETY: `Instance` outlives the stage by the same retirement contract as the
// CLAP backend. No pointer is released or dereferenced after the stage stops.
unsafe impl<T> Send for AudioPtr<T> {}

type Curve = (u32, Vec<(f64, f64)>, Option<usize>);
type ModRoute = (u32, f32);

fn base_value(values: &[(u32, f64)], id: u32) -> Option<f64> {
    values.binary_search_by_key(&id, |&(candidate, _)| candidate)
        .ok().map(|index| values[index].1)
}

fn set_base_value(values: &mut [(u32, f64)], id: u32, value: f64) {
    if let Ok(index) = values.binary_search_by_key(&id, |&(candidate, _)| candidate) {
        values[index].1 = value;
    }
}

/// Queue one absolute base point, adding this frame's CV offset when the
/// parameter is the active modulation target. All storage is borrowed.
fn queue_base_point(
    queues: &ParameterChanges,
    values: &mut [(u32, f64)],
    written: &mut [bool; BLOCK],
    id: u32,
    offset: i32,
    value: f64,
    route: Option<ModRoute>,
    cv: &[f32; BLOCK],
) -> bool {
    if offset < 0 || offset >= BLOCK as i32 || !value.is_finite() {
        return false;
    }
    let value = value.clamp(0.0, 1.0);
    set_base_value(values, id, value);
    let frame = offset as usize;
    let value = if let Some((_, span)) = route.filter(|(target, _)| *target == id) {
        written[frame] = true;
        value + f64::from(cv[frame] * span / 10.0)
    } else {
        value
    };
    queues.add_point(id, offset, value.clamp(0.0, 1.0))
}

/// Schedule base automation and modulation in frame order. The transport for
/// every frame is retained by `push_with_cv`, so points within a block keep
/// their exact sample offset. This function performs no allocation or locking.
fn queue_curves(
    queues: &ParameterChanges,
    curves: &mut [Curve],
    values: &mut [(u32, f64)],
    transports: &[Transport; BLOCK],
    start: Transport,
    route: Option<ModRoute>,
    cv: &[f32; BLOCK],
    previous_target: Option<u32>,
    written: &mut [bool; BLOCK],
) -> bool {
    let mut next = [0_usize; CURVE_CAPACITY];
    for (index, (_, points, last)) in curves.iter_mut().enumerate() {
        if index == CURVE_CAPACITY {
            return false;
        }
        if points.is_empty() {
            *last = None;
        } else {
            next[index] = points.partition_point(|point| point.0 <= start.beat);
        }
    }
    for frame in 0..BLOCK {
        for (index, (id, points, last)) in curves.iter_mut().enumerate() {
            if frame == 0 && next[index] > 0 && *last != Some(next[index] - 1) {
                let value = points[next[index] - 1].1;
                if !queue_base_point(queues, values, written, *id, 0, value, route, cv) {
                    return false;
                }
                *last = Some(next[index] - 1);
            }
            while next[index] < points.len()
                && points[next[index]].0 <= transports[frame].beat
            {
                let value = points[next[index]].1;
                if !queue_base_point(
                    queues, values, written, *id, frame as i32, value, route, cv,
                ) {
                    return false;
                }
                *last = Some(next[index]);
                next[index] += 1;
            }
        }
        if frame == 0 {
            if let Some(old) = previous_target.filter(|old| Some(*old) != route.map(|route| route.0)) {
                let Some(base) = base_value(values, old) else { return false };
                if !queues.add_point(old, 0, base) {
                    return false;
                }
            }
        }
        if let Some((id, span)) = route {
            if !written[frame] && (frame == 0 || cv[frame] != cv[frame - 1]) {
                let Some(base) = base_value(values, id) else { return false };
                let value = base + f64::from(cv[frame] * span / 10.0);
                if !queues.add_point(id, frame as i32, value.clamp(0.0, 1.0)) {
                    return false;
                }
            }
        }
    }
    true
}

const MAX_BUSES: i32 = 64;
const MAX_BUS_CHANNELS: i32 = 64;

/// Every channel of one direction, main bus first, with the descriptors
/// that point at them. Nothing here is resized after construction.
struct Buses {
    samples: Vec<Vec<f32>>,
    pointers: Vec<*mut f32>,
    channels: Vec<usize>,
    descriptors: Vec<AudioBusBuffers>,
}
// SAFETY: every pointer refers to heap storage owned by this same value, which
// moves with it and is only used by the thread holding the stage.
unsafe impl Send for Buses {}

impl Buses {
    fn new(channels: &[usize]) -> Self {
        let total = channels.iter().sum();
        let mut buses = Self {
            samples: vec![vec![0.0; BLOCK]; total],
            pointers: vec![ptr::null_mut(); total],
            channels: channels.to_vec(),
            // SAFETY: a zeroed descriptor is a bus with no channels.
            descriptors: channels.iter().map(|_| unsafe { std::mem::zeroed() }).collect(),
        };
        buses.reset_descriptors();
        buses
    }

    /// Plug-ins may write to these, so they are rebuilt for each block.
    fn reset_descriptors(&mut self) {
        for (pointer, samples) in self.pointers.iter_mut().zip(&mut self.samples) {
            *pointer = samples.as_mut_ptr();
        }
        let mut first = 0;
        for (index, (bus, &count)) in self.descriptors.iter_mut().zip(&self.channels).enumerate() {
            *bus = AudioBusBuffers {
                numChannels: count as i32,
                silenceFlags: if index == 0 || count == 0 { 0 } else { u64::MAX >> (64 - count) },
                __field0: AudioBusBuffers__type0 {
                    channelBuffers32: self.pointers[first..first + count].as_mut_ptr(),
                },
            };
            first += count;
        }
    }
}

/// The audio-thread half of a VST3 instance.
pub struct Stage {
    processor: AudioPtr<IAudioProcessor>,
    parameter_changes: AudioPtr<ParameterChanges>,
    parameter_changes_com: AudioPtr<IParameterChanges>,
    /// Null for a plug-in without an event input.
    events: AudioPtr<EventList>,
    events_com: AudioPtr<IEventList>,
    notes: Notes,
    pub(crate) lanes: Arc<AtomicU8>,
    input: Buses,
    /// Channels of the main input: none, mono or stereo.
    main_input: usize,
    output: Buses,
    ready: [[f32; 2]; BLOCK],
    filled: usize,
    changes: rtrb::Consumer<(u32, f64, bool)>,
    applied: Arc<AtomicU64>,
    modulation: Arc<AtomicU64>,
    audition: Arc<AtomicU64>,
    audition_hz: Arc<AtomicU32>,
    curves: Vec<Curve>,
    updates: Option<crate::curve_update::Reader<u32>>,
    feedback: Option<rtrb::Producer<(f64, u32, f64)>>,
    /// Sorted normalized base values, prepared before the stage moves threads.
    values: Vec<(u32, f64)>,
    transports: [Transport; BLOCK],
    block_start: Transport,
    steady_time: u64,
    sample_rate: f64,
    phase: f32,
    /// Prepared off the audio thread. None restores the patch CV route.
    motion: Vec<(f64, Option<(u32, f32, f32)>)>,
    amount: f32,
    previous_target: Option<u32>,
    cv: [f32; BLOCK],
    process_mode: i32,
    running: bool,
    failed: Arc<AtomicBool>,
    _alive: Arc<()>,
    latency: u32,
    retirement: Option<rtrb::Producer<Box<Stage>>>,
}

impl Stage {
    fn new(
        instance: &Instance,
        channels: [Vec<usize>; 2],
        main_input: bool,
        params: &[Param],
        rate: u32,
        offline: bool,
        latency: u32,
        changes: rtrb::Consumer<(u32, f64, bool)>,
        applied: Arc<AtomicU64>,
        failed: Arc<AtomicBool>,
        alive: Arc<()>,
    ) -> Self {
        // Stage construction still runs on the owner thread. Later lookups only
        // binary-search this preallocated table on the audio thread.
        let mut values: Vec<(u32, f64)> = params.iter().map(|param| {
            let value = instance.controller.as_ref().map_or(param.default, |controller| {
                unsafe { controller.getParamNormalized(param.id.get()) }
            });
            (param.id.get(), if value.is_finite() { value.clamp(0.0, 1.0) } else { param.default })
        }).collect();
        values.sort_unstable_by_key(|&(id, _)| id);
        Self {
            processor: AudioPtr(instance.processor.as_ptr()),
            parameter_changes: AudioPtr(&*instance.parameter_changes as *const ParameterChanges as *mut ParameterChanges),
            parameter_changes_com: AudioPtr(
                instance.parameter_changes.as_com_ref::<IParameterChanges>()
                    .expect("parameter changes interface").as_ptr(),
            ),
            events: AudioPtr(instance.events.as_ref().map_or(ptr::null_mut(), |e| &**e as *const EventList as *mut EventList)),
            events_com: AudioPtr(instance.events.as_ref().map_or(ptr::null_mut(), |events| {
                events.as_com_ref::<IEventList>().expect("event list interface").as_ptr()
            })),
            notes: Notes::new(),
            lanes: Arc::default(),
            input: Buses::new(&channels[0]),
            main_input: if main_input { channels[0][0] } else { 0 },
            output: Buses::new(&channels[1]),
            ready: [[0.0; 2]; BLOCK],
            filled: 0,
            changes,
            applied,
            modulation: Arc::new(AtomicU64::new(u64::MAX)),
            audition: Arc::new(AtomicU64::new(u64::MAX)),
            audition_hz: Arc::default(),
            curves: Vec::new(), updates: None, feedback: None,
            values,
            transports: [Transport::default(); BLOCK],
            block_start: Transport::default(),
            steady_time: 0,
            sample_rate: f64::from(rate),
            phase: 0.0,
            motion: Vec::new(),
            amount: 0.0,
            previous_target: None,
            cv: [0.0; BLOCK],
            process_mode: if offline { ProcessModes_::kOffline as i32 } else { ProcessModes_::kRealtime as i32 },
            running: true,
            failed,
            _alive: alive,
            latency: latency.saturating_add(BLOCK as u32),
            retirement: None,
        }
    }

    pub fn output(&self) -> [f32; 2] { self.ready[self.filled] }

    pub fn takes_notes(&self) -> bool { !self.events.0.is_null() }

    /// Report one voice for the frame about to be pushed.
    pub fn play(&mut self, index: usize, voice: Voice) {
        self.notes.step(self.filled, index, voice);
    }

    pub fn push_with_cv(&mut self, input: [f32; 2], transport: Transport, volts: f32) {
        self.cv[self.filled] = if volts.is_finite() { volts.clamp(-10.0, 10.0) } else { 0.0 };
        if self.filled == 0 { self.block_start = transport; }
        self.transports[self.filled] = transport;
        match &mut self.input.samples[..self.main_input] {
            [mono] => mono[self.filled] = (input[0] + input[1]) * 0.5,
            [left, right] => {
                left[self.filled] = input[0];
                right[self.filled] = input[1];
            }
            _ => {}
        }
        self.filled += 1;
        if self.filled == BLOCK {
            self.filled = 0;
            self.run();
        }
    }

    /// Install validated beat positions and normalized modulation spans.
    pub fn set_motion(&mut self, points: Vec<(f64, Option<(u32, f32, f32)>)>) -> Result<(), String> {
        if points.windows(2).any(|pair| pair[0].0 >= pair[1].0)
            || points.iter().any(|(beat, route)| !beat.is_finite() || *beat < 0.0
                || route.is_some_and(|(id, span, hz)| id == u32::MAX
                    || base_value(&self.values, id).is_none() || !span.is_finite()
                    || !hz.is_finite() || (hz != 0.0 && !(0.05..=12.0).contains(&hz))))
        {
            return Err("VST3 motion needs finite, strictly increasing beats and valid routes".into());
        }
        self.motion = points;
        Ok(())
    }

    pub fn add_curve(&mut self, id: ClapId, points: Vec<(f64, f64)>) -> Result<(), String> {
        if points.iter().any(|&(beat, value)| !beat.is_finite() || beat < 0.0 || !value.is_finite())
            || points.windows(2).any(|pair| pair[0].0 >= pair[1].0)
        {
            return Err("VST3 automation needs finite, strictly increasing beat positions".into());
        }
        if self.curves.iter().any(|(existing, _, _)| *existing == id.get()) {
            return Err("a VST3 parameter has more than one automation curve".into());
        }
        if self.curves.len() == CURVE_CAPACITY {
            return Err("too many VST3 automation curves".into());
        }
        self.curves.push((id.get(), points, None));
        Ok(())
    }

    fn run(&mut self) {
        self.ready = [[0.0; 2]; BLOCK];
        if self.failed.load(Ordering::Relaxed) || !self.running { self.notes.clear(); return; }
        if let Some(rx) = &mut self.updates { rx.swap(&mut self.curves); }
        let queues = unsafe { &*self.parameter_changes.0 };
        queues.reset();

        // Temporary audition supersedes patch CV only on this instance. The
        // generated buffer already includes the native span, so its route uses
        // a unit multiplier just like the CLAP stage.
        let mut preview = self.audition.load(Ordering::Acquire);
        let mut hz = f32::from_bits(self.audition_hz.load(Ordering::Relaxed));
        if preview == u64::MAX && !self.motion.is_empty() {
            let end = self.motion.partition_point(|(beat, _)| *beat <= self.block_start.beat);
            if let Some((id, span, rate)) = end.checked_sub(1).and_then(|index| self.motion[index].1) {
                preview = (u64::from(id) << 32) | u64::from(span.to_bits());
                hz = rate;
            }
        }
        let encoded = if preview == u64::MAX {
            self.amount = 0.0;
            self.phase = 0.0;
            self.modulation.load(Ordering::Acquire)
        } else {
            let sample_rate = self.sample_rate as f32;
            let speed = hz / sample_rate;
            let span = f32::from_bits(preview as u32);
            if self.previous_target != Some((preview >> 32) as u32) {
                self.amount = 0.0;
            }
            let slew = 1.0 / (0.010 * sample_rate);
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
        let route = if encoded == u64::MAX {
            None
        } else {
            let id = (encoded >> 32) as u32;
            let span = f32::from_bits(encoded as u32);
            (id != u32::MAX && span.is_finite()).then_some((id, span))
        };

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
                if let Some(tx) = &mut self.feedback {
                    let _ = tx.push((self.block_start.beat, id, value));
                }
            }
            if !queue_base_point(
                queues, &mut self.values, &mut written, id, 0, value, route, &self.cv,
            ) {
                self.failed.store(true, Ordering::Relaxed);
                return;
            }
            count += 1;
        }
        if !queue_curves(
            queues, &mut self.curves, &mut self.values, &self.transports,
            self.block_start, route, &self.cv, self.previous_target, &mut written,
        ) {
            self.failed.store(true, Ordering::Relaxed);
            return;
        }
        self.previous_target = route.map(|route| route.0);
        // A plug-in may scribble on an unused input, so silence those every block.
        for channel in &mut self.input.samples[self.main_input..] { channel.fill(0.0); }
        for channel in &mut self.output.samples { channel.fill(0.0); }
        self.input.reset_descriptors();
        self.output.reset_descriptors();
        if let Some(events) = unsafe { self.events.0.as_ref() } { events.fill(&self.notes); }
        self.notes.clear();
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
            numInputs: self.input.descriptors.len() as i32,
            numOutputs: self.output.descriptors.len() as i32,
            inputs: self.input.descriptors.as_mut_ptr(),
            outputs: self.output.descriptors.as_mut_ptr(),
            inputParameterChanges: self.parameter_changes_com.0,
            outputParameterChanges: ptr::null_mut::<IParameterChanges>(),
            inputEvents: self.events_com.0,
            outputEvents: ptr::null_mut::<IEventList>(),
            processContext: &mut context,
        };
        // SAFETY: all descriptors, queue storage and channel pointers remain
        // valid for this synchronous call. The owner keeps every COM object alive.
        let result = unsafe {
            ComRef::from_raw(self.processor.0).expect("processor pointer").process(&mut data)
        };
        self.steady_time += BLOCK as u64;
        if result != kResultOk {
            self.failed.store(true, Ordering::Relaxed);
            return;
        }
        if count > 0 {
            self.applied.fetch_add(count, Ordering::Release);
        }
        // A mono main output plays on both sides.
        let right = usize::from(self.output.channels[0] > 1);
        for (index, out) in self.ready.iter_mut().enumerate() {
            *out = [self.output.samples[0][index], self.output.samples[right][index]]
                .map(|sample| if sample.is_finite() { sample } else { 0.0 });
        }
    }

    pub fn failed(&self) -> bool { self.failed.load(Ordering::Relaxed) }
    pub fn latency(&self) -> u32 { self.latency }

    pub fn reset(&mut self) {
        // Activation itself remains owned by `Instance` on the control thread.
        // VST3 has no call that silences a plug-in, so let go of its keys instead.
        self.notes.release_all();
        self.filled = 0;
        self.steady_time = 0;
        self.running = true;
        self.ready.fill([0.0; 2]);
        self.transports.fill(Transport::default());
        self.phase = 0.0;
        self.amount = 0.0;
        self.cv.fill(0.0);
        // Keep previous_target so removing a route across a seek still restores
        // the old parameter's unmodulated base value at the next block's zero.
        for (_, _, last) in &mut self.curves { *last = None; }
        unsafe { &*self.parameter_changes.0 }.reset();
        for channel in &mut self.input.samples { channel.fill(0.0); }
        for channel in &mut self.output.samples { channel.fill(0.0); }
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
    fn bundle_folders_resolve_to_this_systems_library() {
        let root = std::env::temp_dir().join(format!("leviathan-vst3-bundle-{}", std::process::id()));
        let touch = |path: &Path| {
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, b"").unwrap();
        };
        let find = |bundle: &Path| bundle_binary(bundle, &["x86_64-linux"], "so");

        // Dots in the name must survive, and a sibling library must not win.
        let bundle = root.join("Tape 1.2.vst3");
        let library = bundle.join("Contents/x86_64-linux/Tape 1.2.so");
        touch(&library);
        touch(&bundle.join("Contents/x86_64-linux/helper.so"));
        assert_eq!(find(&bundle), Ok(library));

        let renamed = root.join("Renamed.vst3");
        let library = renamed.join("Contents/x86_64-linux/Original.so");
        touch(&library);
        touch(&renamed.join("Contents/x86_64-linux/notes.txt"));
        assert_eq!(find(&renamed), Ok(library));

        let foreign = root.join("Foreign.vst3");
        touch(&foreign.join("Contents/x86_64-win/Foreign.vst3"));
        assert!(find(&foreign).unwrap_err().contains("x86_64-linux"));

        let single = root.join("Single.vst3");
        touch(&single);
        assert_eq!(find(&single), Ok(single.clone()));
        std::fs::remove_dir_all(&root).unwrap();
    }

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
        assert!(!is_instrument(&class));
        let synth = ClassInfo { subcategories: "Instrument|Synth".into(), ..class };
        assert!(!is_effect(&synth) && is_instrument(&synth));
    }
}
