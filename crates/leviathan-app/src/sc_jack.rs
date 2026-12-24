//! SC-only full-duplex backend. A single JACK callback pulls each stereo
//! return and drives the regular worker, mixer, recorder and master outputs.
use super::*;
use libloading::Library;
use std::ffi::{c_char, c_int, c_void, CString};
type Ptr = *mut c_void;
type Buffer = unsafe extern "C" fn(Ptr, u32) -> Ptr;
type Process = unsafe extern "C" fn(u32, Ptr) -> c_int;
struct Context {
    worker: Box<RtAudioWorker>,
    ports: [Ptr; NUM_LANES * 2 + 2],
    buffer: Buffer,
}
pub struct Stream {
    client: Ptr,
    close: unsafe extern "C" fn(Ptr) -> c_int,
    _context: Option<Box<Context>>,
    _lib: Library,
}
impl Drop for Stream {
    fn drop(&mut self) {
        // jack_client_close deactivates and joins before releasing callback state.
        unsafe {
            (self.close)(self.client);
        }
    }
}
unsafe extern "C" fn process(n: u32, arg: Ptr) -> c_int {
    // Only JACK's process thread accesses this pinned context while active.
    let ctx = unsafe { &mut *arg.cast::<Context>() };
    let start = Instant::now();
    let ports = ctx
        .ports
        .map(|p| unsafe { (ctx.buffer)(p, n).cast::<f32>() });
    if ports.iter().any(|p| p.is_null()) {
        return 1;
    }
    let w = &mut ctx.worker;
    w.begin_block_timed(n as usize, start, None);
    for frame in 0..n as usize {
        if let Some(sc) = w.sc.as_mut() {
            for (i, stereo) in sc.inputs.iter_mut().enumerate() {
                for ch in 0..2 {
                    // JACK provides n contiguous float samples for this process call.
                    let v = unsafe { *ports[i * 2 + ch].add(frame) };
                    stereo[ch] = if v.is_finite() { v.clamp(-8., 8.) } else { 0. };
                }
            }
        }
        let ((l, r), _) = w.next_output();
        unsafe {
            *ports[NUM_LANES * 2].add(frame) = l;
            *ports[NUM_LANES * 2 + 1].add(frame) = r;
        }
    }
    w.render_health.observe(
        n as usize,
        w.player.evaluator.config.sample_rate as u32,
        start.elapsed(),
    );
    0
}
// Keep the callback exclusively owned by the startup thread until the
// initial project and its processor stages have been installed.
pub(crate) type PendingJack = Box<dyn FnOnce() -> Result<AudioStream, String>>;

pub(super) fn start(
    make: impl FnOnce(u32, u32) -> Result<Box<RtAudioWorker>, String>,
) -> Result<(AudioStream, String, u32), String> {
    // Resolve JACK only on explicit opt-in. No additional runtime dependency for CPAL.
    unsafe {
        let lib = Library::new("libjack.so.0").map_err(|e| e.to_string())?;
        macro_rules! sym {
            ($name:literal,$ty:ty) => {
                *lib.get::<$ty>($name.as_bytes())
                    .map_err(|e| e.to_string())?
            };
        }
        let open = sym!(
            "jack_client_open",
            unsafe extern "C" fn(*const c_char, u32, *mut u32, ...) -> Ptr
        );
        let close = sym!("jack_client_close", unsafe extern "C" fn(Ptr) -> c_int);
        let rate = sym!("jack_get_sample_rate", unsafe extern "C" fn(Ptr) -> u32);
        let quantum = sym!("jack_get_buffer_size", unsafe extern "C" fn(Ptr) -> u32);
        let register = sym!(
            "jack_port_register",
            unsafe extern "C" fn(Ptr, *const c_char, *const c_char, usize, usize) -> Ptr
        );
        let callback = sym!(
            "jack_set_process_callback",
            unsafe extern "C" fn(Ptr, Process, Ptr) -> c_int
        );
        let activate = sym!("jack_activate", unsafe extern "C" fn(Ptr) -> c_int);
        let buffer = sym!("jack_port_get_buffer", Buffer);
        let mut status = 0;
        let client = open(c"LevReturn".as_ptr(), 3, &mut status);
        if client.is_null() {
            return Err(format!("JACK open failed ({status})"));
        }
        let mut stream = Stream {
            client,
            close,
            _context: None,
            _lib: lib,
        };
        let sr = rate(client);
        let size = quantum(client);
        if sr == 0 || size == 0 {
            return Err("Invalid JACK clock".into());
        }
        let worker = make(sr, size)?;
        let mut ctx = Box::new(Context {
            worker,
            ports: [std::ptr::null_mut(); NUM_LANES * 2 + 2],
            buffer,
        });
        let pending: PendingJack = Box::new(move || {
            ctx.worker.drain_commands_inner(None);
            for (i, p) in ctx.ports.iter_mut().enumerate() {
                let input = i < NUM_LANES * 2;
                let name = CString::new(if input {
                    format!("sc_{}", i + 1)
                } else {
                    format!("mix_{}", i + 1 - NUM_LANES * 2)
                })
                .unwrap();
                *p = register(
                    client,
                    name.as_ptr(),
                    c"32 bit float mono audio".as_ptr(),
                    if input { 1 } else { 2 },
                    0,
                );
                if p.is_null() {
                    return Err("JACK port registration failed".into());
                }
            }
            stream._context = Some(ctx);
            let arg = std::ptr::from_mut(stream._context.as_deref_mut().unwrap()).cast();
            if callback(client, process, arg) != 0 || activate(client) != 0 {
                return Err("JACK process setup failed".into());
            }
            eprintln!("SC return JACK {sr} Hz / {size} frames");
            Ok(Box::new(stream) as AudioStream)
        });
        Ok((
            Box::new(pending),
            format!("JACK {sr} Hz · {size} frames · SC returns"),
            sr,
        ))
    }
}
