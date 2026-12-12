//! FSEvents 기록 재생 (상주 데몬 없음). CoreServices/CoreFoundation 을 직접 FFI.
//!
//! 사용: 저장해 둔 event id 이후 변경된 디렉터리 경로를 받는다.
//! 재생 시작 전 `FSEventsGetCurrentEventId()` 를 잡고, HistoryDone 뒤 FlushSync 로
//! 그 이전 이벤트를 모두 받은 다음 그 id 를 저장 → 놓치는 구간 없음.

use std::ffi::{c_void, CStr};
use std::os::raw::c_char;
use std::time::{Duration, Instant};

type CFRef = *const c_void;

#[repr(C)]
struct Ctx {
    version: isize,
    info: *mut c_void,
    retain: *const c_void,
    release: *const c_void,
    copy_desc: *const c_void,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct UuidBytes([u8; 16]);

type Callback =
    extern "C" fn(*const c_void, *mut c_void, usize, *mut c_void, *const u32, *const u64);

#[link(name = "CoreServices", kind = "framework")]
extern "C" {
    fn FSEventStreamCreate(
        a: CFRef,
        cb: Callback,
        ctx: *mut Ctx,
        paths: CFRef,
        since: u64,
        latency: f64,
        flags: u32,
    ) -> *mut c_void;
    fn FSEventStreamScheduleWithRunLoop(s: *mut c_void, rl: CFRef, mode: CFRef);
    fn FSEventStreamStart(s: *mut c_void) -> u8;
    fn FSEventStreamFlushSync(s: *mut c_void);
    fn FSEventStreamStop(s: *mut c_void);
    fn FSEventStreamInvalidate(s: *mut c_void);
    fn FSEventStreamRelease(s: *mut c_void);
    fn FSEventsGetCurrentEventId() -> u64;
    fn FSEventsCopyUUIDForDevice(dev: i32) -> CFRef;
}

#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFRunLoopDefaultMode: CFRef;
    static kCFTypeArrayCallBacks: [usize; 5];
    fn CFRunLoopGetCurrent() -> CFRef;
    fn CFRunLoopRunInMode(mode: CFRef, secs: f64, ret_after: u8) -> i32;
    fn CFStringCreateWithBytes(a: CFRef, b: *const u8, n: isize, enc: u32, ext: u8) -> CFRef;
    fn CFArrayCreate(a: CFRef, v: *const CFRef, n: isize, cb: *const c_void) -> CFRef;
    fn CFUUIDGetUUIDBytes(u: CFRef) -> UuidBytes;
    fn CFRelease(x: CFRef);
}

pub mod flag {
    pub const MUST_SCAN_SUBDIRS: u32 = 0x1;
    pub const USER_DROPPED: u32 = 0x2;
    pub const KERNEL_DROPPED: u32 = 0x4;
    pub const IDS_WRAPPED: u32 = 0x8;
    pub const HISTORY_DONE: u32 = 0x10;
    pub const ROOT_CHANGED: u32 = 0x20;
    pub const MOUNT: u32 = 0x40;
    pub const UNMOUNT: u32 = 0x80;
}

pub fn current_event_id() -> u64 {
    unsafe { FSEventsGetCurrentEventId() }
}

/// 장치의 FSEvents DB UUID. 기록이 초기화되면 바뀐다.
pub fn uuid_for_device(dev: u64) -> Option<[u8; 16]> {
    let u = unsafe { FSEventsCopyUUIDForDevice(dev as i32) };
    if u.is_null() {
        return None;
    }
    let b = unsafe { CFUUIDGetUUIDBytes(u) };
    unsafe { CFRelease(u) };
    Some(b.0)
}

#[derive(Debug, Default)]
pub struct Replay {
    /// (디렉터리 경로, flags) — 받은 순서
    pub events: Vec<(Vec<u8>, u32)>,
    /// 재생으로 보장된 최신 id (다음 sinceWhen)
    pub upto: u64,
    pub history_done: bool,
}

struct State {
    events: Vec<(Vec<u8>, u32)>,
    done: bool,
}

extern "C" fn on_events(
    _s: *const c_void,
    info: *mut c_void,
    n: usize,
    paths: *mut c_void,
    fl: *const u32,
    _ids: *const u64,
) {
    let st = unsafe { &mut *(info as *mut State) };
    let paths = paths as *const *const c_char;
    for i in 0..n {
        let f = unsafe { *fl.add(i) };
        if f & flag::HISTORY_DONE != 0 {
            st.done = true;
            continue;
        }
        let p = unsafe { CStr::from_ptr(*paths.add(i)) }.to_bytes();
        let p = if p.len() > 1 && p.ends_with(b"/") {
            &p[..p.len() - 1]
        } else {
            p
        };
        st.events.push((p.to_vec(), f));
    }
}

/// root 아래 since 이후 변경 디렉터리. timeout 안에 HistoryDone 이 안 오면 Err.
pub fn replay(root: &[u8], since: u64, timeout: Duration) -> Result<Replay, String> {
    let upto = current_event_id();
    let mut st = State {
        events: Vec::new(),
        done: false,
    };
    unsafe {
        let s = CFStringCreateWithBytes(
            std::ptr::null(),
            root.as_ptr(),
            root.len() as isize,
            0x0800_0100,
            0,
        );
        if s.is_null() {
            return Err("CFString failed".into());
        }
        let arr = CFArrayCreate(
            std::ptr::null(),
            &s,
            1,
            kCFTypeArrayCallBacks.as_ptr() as *const c_void,
        );
        CFRelease(s);
        let mut ctx = Ctx {
            version: 0,
            info: &mut st as *mut State as *mut c_void,
            retain: std::ptr::null(),
            release: std::ptr::null(),
            copy_desc: std::ptr::null(),
        };
        // NoDefer(0x2): 지연 없이 전달
        let stream =
            FSEventStreamCreate(std::ptr::null(), on_events, &mut ctx, arr, since, 0.0, 0x2);
        CFRelease(arr);
        if stream.is_null() {
            return Err("FSEventStreamCreate failed".into());
        }
        FSEventStreamScheduleWithRunLoop(stream, CFRunLoopGetCurrent(), kCFRunLoopDefaultMode);
        if FSEventStreamStart(stream) == 0 {
            FSEventStreamInvalidate(stream);
            FSEventStreamRelease(stream);
            return Err("FSEventStreamStart failed".into());
        }
        let t0 = Instant::now();
        while !st.done && t0.elapsed() < timeout {
            CFRunLoopRunInMode(kCFRunLoopDefaultMode, 0.05, 1);
        }
        FSEventStreamFlushSync(stream);
        FSEventStreamStop(stream);
        FSEventStreamInvalidate(stream);
        FSEventStreamRelease(stream);
    }
    if !st.done {
        return Err(format!("FSEvents replay timeout ({}s)", timeout.as_secs()));
    }
    Ok(Replay {
        events: st.events,
        upto,
        history_done: true,
    })
}
