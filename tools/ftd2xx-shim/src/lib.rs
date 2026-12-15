#![allow(invalid_runtime_symbol_definitions, unknown_lints, static_mut_refs)]
//! Logging stand-in for FTDI's ftd2xx.dll (32-bit), for MyPlasmCNC.exe.
//!
//! Put it next to MyPlasmCNC.exe as `ftd2xx.dll`, with FTDI's real DLL
//! renamed to `ftd2xx_real.dll` in the same folder. Every call is passed to
//! the real DLL unchanged; every frame written and read is appended to
//! `usb_log.txt` in that folder:
//!
//! ```text
//! <µs since load> W|R <hex bytes>          (frames)
//! <µs> # <call and result>                 (everything else)
//! ```
//!
//! Nothing is changed on the way through. Built without the standard
//! library (only kernel32 calls), so it links with Rust's own linker and
//! needs no MinGW install.

#![no_std]

use core::ffi::c_void;
use core::fmt::Write;
use core::sync::atomic::{AtomicBool, AtomicI64, AtomicIsize, AtomicU8, Ordering};

type Status = u32;
type Handle = *mut c_void;

// ---- kernel32, found at run time ----
//
// No import libraries are available for 32-bit MinGW here, so the DLL
// imports nothing: kernel32 is found in the process's loaded-module list
// (PEB), GetProcAddress in its export table, and the rest through that.

type FnLoadLibraryW = unsafe extern "system" fn(*const u16) -> *mut c_void;
type FnGetProcAddress = unsafe extern "system" fn(*mut c_void, *const u8) -> *mut c_void;
type FnGetModuleHandleExW = unsafe extern "system" fn(u32, *const c_void, *mut *mut c_void) -> i32;
type FnGetModuleFileNameW = unsafe extern "system" fn(*mut c_void, *mut u16, u32) -> u32;
type FnCreateFileW = unsafe extern "system" fn(*const u16, u32, u32, *mut c_void, u32, u32, *mut c_void) -> *mut c_void;
type FnWriteFile = unsafe extern "system" fn(*mut c_void, *const u8, u32, *mut u32, *mut c_void) -> i32;
type FnQpc = unsafe extern "system" fn(*mut i64) -> i32;
type FnU32 = unsafe extern "system" fn() -> u32;
type FnSleep = unsafe extern "system" fn(u32);
type FnGetEnv = unsafe extern "system" fn(*const u16, *mut u16, u32) -> u32;
type FnCreateDir = unsafe extern "system" fn(*const u16, *mut c_void) -> i32;

struct K32 {
    load_library: FnLoadLibraryW,
    get_proc: FnGetProcAddress,
    module_handle_ex: FnGetModuleHandleExW,
    module_file_name: FnGetModuleFileNameW,
    create_file: FnCreateFileW,
    write_file: FnWriteFile,
    qpc: FnQpc,
    qpf: FnQpc,
    pid: FnU32,
    sleep: FnSleep,
    get_env: FnGetEnv,
    create_dir: FnCreateDir,
}
static mut K: Option<K32> = None;

fn k() -> &'static K32 {
    unsafe { (*core::ptr::addr_of!(K)).as_ref().unwrap_unchecked() }
}

unsafe fn kernel32_base() -> *const u8 {
    let peb: *const u8;
    core::arch::asm!("mov {}, fs:[0x30]", out(reg) peb, options(nostack, readonly, preserves_flags));
    let ldr = *(peb.add(0x0C) as *const *const u8);
    let head = ldr.add(0x14); // InMemoryOrderModuleList
    let mut link = *(head as *const *const u8);
    while link != head {
        let entry = link.sub(0x08); // LDR_DATA_TABLE_ENTRY
        let base = *(entry.add(0x18) as *const *const u8);
        let len = *(entry.add(0x2C) as *const u16) as usize / 2;
        let name = *(entry.add(0x30) as *const *const u16);
        let want = b"kernel32.dll";
        if len == want.len() && !name.is_null() {
            let mut same = true;
            for i in 0..len {
                let c = *name.add(i);
                let c = if (b'A' as u16..=b'Z' as u16).contains(&c) { c + 32 } else { c };
                if c != want[i] as u16 {
                    same = false;
                    break;
                }
            }
            if same {
                return base;
            }
        }
        link = *(link as *const *const u8);
    }
    core::ptr::null()
}

unsafe fn export(base: *const u8, want: &[u8]) -> *mut c_void {
    let nt = base.add(*(base.add(0x3C) as *const u32) as usize);
    let dir = base.add(*(nt.add(0x78) as *const u32) as usize);
    let count = *(dir.add(0x18) as *const u32) as usize;
    let funcs = base.add(*(dir.add(0x1C) as *const u32) as usize) as *const u32;
    let names = base.add(*(dir.add(0x20) as *const u32) as usize) as *const u32;
    let ords = base.add(*(dir.add(0x24) as *const u32) as usize) as *const u16;
    for i in 0..count {
        let n = base.add(*names.add(i) as usize);
        let mut j = 0;
        while j < want.len() && *n.add(j) == want[j] {
            j += 1;
        }
        if j == want.len() && *n.add(j) == 0 {
            return base.add(*funcs.add(*ords.add(i) as usize) as usize) as *mut c_void;
        }
    }
    core::ptr::null_mut()
}

/// Find kernel32's functions. False if anything is missing.
unsafe fn load_k32() -> bool {
    let base = kernel32_base();
    if base.is_null() {
        return false;
    }
    let gpa = export(base, b"GetProcAddress");
    if gpa.is_null() {
        return false;
    }
    let gpa: FnGetProcAddress = core::mem::transmute(gpa);
    let m = base as *mut c_void;
    macro_rules! f {
        ($n:literal) => {{
            let p = gpa(m, concat!($n, "\0").as_ptr());
            if p.is_null() {
                return false;
            }
            core::mem::transmute(p)
        }};
    }
    *core::ptr::addr_of_mut!(K) = Some(K32 {
        load_library: f!("LoadLibraryW"),
        get_proc: gpa,
        module_handle_ex: f!("GetModuleHandleExW"),
        module_file_name: f!("GetModuleFileNameW"),
        create_file: f!("CreateFileW"),
        write_file: f!("WriteFile"),
        qpc: f!("QueryPerformanceCounter"),
        qpf: f!("QueryPerformanceFrequency"),
        pid: f!("GetCurrentProcessId"),
        sleep: f!("Sleep"),
        get_env: f!("GetEnvironmentVariableW"),
        create_dir: f!("CreateDirectoryW"),
    });
    true
}

#[allow(non_snake_case)]
unsafe fn LoadLibraryW(n: *const u16) -> *mut c_void {
    (k().load_library)(n)
}
#[allow(non_snake_case)]
unsafe fn GetProcAddress(m: *mut c_void, n: *const u8) -> *mut c_void {
    (k().get_proc)(m, n)
}
#[allow(non_snake_case)]
unsafe fn GetModuleHandleExW(f: u32, a: *const c_void, m: *mut *mut c_void) -> i32 {
    (k().module_handle_ex)(f, a, m)
}
#[allow(non_snake_case)]
unsafe fn GetModuleFileNameW(m: *mut c_void, b: *mut u16, n: u32) -> u32 {
    (k().module_file_name)(m, b, n)
}
#[allow(non_snake_case)]
unsafe fn CreateFileW(a: *const u16, b: u32, c: u32, d: *mut c_void, e: u32, f: u32, g: *mut c_void) -> *mut c_void {
    (k().create_file)(a, b, c, d, e, f, g)
}
#[allow(non_snake_case)]
unsafe fn WriteFile(h: *mut c_void, b: *const u8, n: u32, d: *mut u32, o: *mut c_void) -> i32 {
    (k().write_file)(h, b, n, d, o)
}
#[allow(non_snake_case)]
unsafe fn QueryPerformanceCounter(t: *mut i64) -> i32 {
    (k().qpc)(t)
}
#[allow(non_snake_case)]
unsafe fn QueryPerformanceFrequency(t: *mut i64) -> i32 {
    (k().qpf)(t)
}
#[allow(non_snake_case)]
unsafe fn GetCurrentProcessId() -> u32 {
    (k().pid)()
}
#[allow(non_snake_case)]
unsafe fn Sleep(ms: u32) {
    if let Some(k) = (*core::ptr::addr_of!(K)).as_ref() {
        (k.sleep)(ms)
    }
}
// ---- tiny runtime (no libc) ----

#[panic_handler]
fn panic(_: &core::panic::PanicInfo) -> ! {
    loop {
        unsafe { Sleep(1000) }
    }
}

// The target's start/end objects (rsbegin.o) refer to these; there is no
// unwinding here (panic = abort), so they do nothing.
#[no_mangle]
pub extern "C" fn __register_frame_info(_a: *const u8, _b: *mut u8) {}
#[no_mangle]
pub extern "C" fn __deregister_frame_info(_a: *const u8) -> *mut u8 {
    core::ptr::null_mut()
}
#[no_mangle]
pub extern "C" fn rust_eh_personality() {}

#[no_mangle]
pub extern "system" fn DllMainCRTStartup(_h: *mut c_void, _reason: u32, _r: *mut c_void) -> i32 {
    1
}

#[no_mangle]
pub unsafe extern "C" fn memcpy(d: *mut u8, s: *const u8, n: usize) -> *mut u8 {
    for i in 0..n {
        core::ptr::write_volatile(d.add(i), core::ptr::read_volatile(s.add(i)));
    }
    d
}
#[no_mangle]
pub unsafe extern "C" fn memmove(d: *mut u8, s: *const u8, n: usize) -> *mut u8 {
    if (d as usize) < (s as usize) {
        for i in 0..n {
            core::ptr::write_volatile(d.add(i), core::ptr::read_volatile(s.add(i)));
        }
    } else {
        for i in (0..n).rev() {
            core::ptr::write_volatile(d.add(i), core::ptr::read_volatile(s.add(i)));
        }
    }
    d
}
#[no_mangle]
pub unsafe extern "C" fn memset(d: *mut u8, c: i32, n: usize) -> *mut u8 {
    for i in 0..n {
        core::ptr::write_volatile(d.add(i), c as u8);
    }
    d
}
#[no_mangle]
pub unsafe extern "C" fn memcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    for i in 0..n {
        let (x, y) = (core::ptr::read_volatile(a.add(i)), core::ptr::read_volatile(b.add(i)));
        if x != y {
            return x as i32 - y as i32;
        }
    }
    0
}
#[no_mangle]
pub unsafe extern "C" fn bcmp(a: *const u8, b: *const u8, n: usize) -> i32 {
    memcmp(a, b, n)
}
#[no_mangle]
pub unsafe extern "C" fn strlen(s: *const u8) -> usize {
    let mut n = 0;
    while core::ptr::read_volatile(s.add(n)) != 0 {
        n += 1;
    }
    n
}

// ---- state ----

/// 0 = not started, 1 = starting, 2 = ready.
static INIT: AtomicU8 = AtomicU8::new(0);
static REAL: AtomicIsize = AtomicIsize::new(0);
static LOG: AtomicIsize = AtomicIsize::new(-1);
static T0: AtomicI64 = AtomicI64::new(0);
static FREQ: AtomicI64 = AtomicI64::new(1);
static LOCK: AtomicBool = AtomicBool::new(false);
static REAL_FROM: AtomicIsize = AtomicIsize::new(0);
static REAL_FROM_LEN: AtomicIsize = AtomicIsize::new(0);

/// Wide path "<this DLL's folder>\<name>" with a 0 at the end, in `buf`.
unsafe fn beside(name: &str, buf: &mut [u16; 600]) {
    let mut m = core::ptr::null_mut();
    // FROM_ADDRESS | UNCHANGED_REFCOUNT
    GetModuleHandleExW(0x4 | 0x2, beside as *const c_void, &mut m);
    let n = GetModuleFileNameW(m, buf.as_mut_ptr(), 500) as usize;
    let mut cut = 0;
    for i in 0..n {
        if buf[i] == b'\\' as u16 || buf[i] == b'/' as u16 {
            cut = i + 1;
        }
    }
    let mut k = cut;
    for c in name.encode_utf16() {
        if k < 598 {
            buf[k] = c;
            k += 1;
        }
    }
    buf[k] = 0;
}

fn init() {
    if INIT.load(Ordering::Acquire) >= 2 {
        return;
    }
    if INIT.compare_exchange(0, 1, Ordering::AcqRel, Ordering::Acquire).is_ok() {
        unsafe {
            if !load_k32() {
                INIT.store(3, Ordering::Release);
                return;
            }
            let mut t = 0i64;
            let mut f = 1i64;
            QueryPerformanceCounter(&mut t);
            QueryPerformanceFrequency(&mut f);
            T0.store(t, Ordering::Relaxed);
            FREQ.store(f.max(1), Ordering::Relaxed);
            let mut p = [0u16; 600];
            // FTDI's real DLL: renamed next to this one, or FTDI's own copy
            // in the system folder (the driver installer puts it there).
            beside("ftd2xx_real.dll", &mut p);
            let mut real = LoadLibraryW(p.as_ptr());
            let mut from = "ftd2xx_real.dll next to MyPlasm";
            if real.is_null() {
                let mut s = [0u16; 600];
                let n = (k().get_env)([b'S' as u16, b'y' as u16, b's' as u16, b't' as u16, b'e' as u16, b'm' as u16, b'R' as u16, b'o' as u16, b'o' as u16, b't' as u16, 0].as_ptr(), s.as_mut_ptr(), 400) as usize;
                if n > 0 && n < 400 {
                    // A 32-bit program asking for System32 gets SysWOW64.
                    let mut i = n;
                    for c in "\\System32\\ftd2xx.dll".encode_utf16() {
                        s[i] = c;
                        i += 1;
                    }
                    s[i] = 0;
                    real = LoadLibraryW(s.as_ptr());
                    from = "system folder";
                }
            }
            REAL.store(real as isize, Ordering::Relaxed);
            REAL_FROM.store(from.as_ptr() as isize, Ordering::Relaxed);
            REAL_FROM_LEN.store(from.len() as isize, Ordering::Relaxed);
            // The log goes to %PUBLIC%\Documents\MyPlasm USB log (any user,
            // elevated or not, can write there; Program Files can't be
            // written without admin). If that fails: next to this DLL.
            let mut h = INVALID;
            if public_log_dir(&mut p) {
                h = open_append(&p);
            }
            if h == INVALID {
                beside("usb_log.txt", &mut p);
                h = open_append(&p);
            }
            LOG.store(h as isize, Ordering::Relaxed);
        }
        INIT.store(2, Ordering::Release);
        let real = REAL.load(Ordering::Relaxed) != 0;
        let from = unsafe {
            let p = REAL_FROM.load(Ordering::Relaxed) as *const u8;
            core::str::from_utf8(core::slice::from_raw_parts(p, REAL_FROM_LEN.load(Ordering::Relaxed) as usize)).unwrap_or("")
        };
        if real {
            note(format_args!("start, process {}, real DLL from {from}", unsafe { GetCurrentProcessId() }));
        } else {
            note(format_args!("start, process {}, real DLL NOT FOUND", unsafe { GetCurrentProcessId() }));
            unsafe { complain("USB logger: FTDI's real ftd2xx.dll not found.\nRename the original to ftd2xx_real.dll next to MyPlasmCNC.exe.\0") };
        }
    } else {
        while INIT.load(Ordering::Acquire) < 2 {
            core::hint::spin_loop();
        }
    }
}

const INVALID: *mut c_void = -1isize as *mut c_void;

unsafe fn open_append(p: &[u16; 600]) -> *mut c_void {
    // FILE_APPEND_DATA, share read/write, OPEN_ALWAYS
    CreateFileW(p.as_ptr(), 0x4, 0x1 | 0x2, core::ptr::null_mut(), 4, 0x80, core::ptr::null_mut())
}

/// "%PUBLIC%\Documents\MyPlasm USB log\usb_log.txt" in `buf` (folder made).
unsafe fn public_log_dir(buf: &mut [u16; 600]) -> bool {
    let k = k();
    let name: [u16; 7] = [b'P' as u16, b'U' as u16, b'B' as u16, b'L' as u16, b'I' as u16, b'C' as u16, 0];
    let n = (k.get_env)(name.as_ptr(), buf.as_mut_ptr(), 400) as usize;
    if n == 0 || n >= 400 {
        return false;
    }
    let mut i = n;
    for c in "\\Documents\\MyPlasm USB log".encode_utf16() {
        buf[i] = c;
        i += 1;
    }
    buf[i] = 0;
    (k.create_dir)(buf.as_ptr(), core::ptr::null_mut());
    for c in "\\usb_log.txt".encode_utf16() {
        buf[i] = c;
        i += 1;
    }
    buf[i] = 0;
    true
}

/// A message box (user32 is loaded only for this).
unsafe fn complain(msg: &str) {
    let u: [u16; 11] = [b'u' as u16, b's' as u16, b'e' as u16, b'r' as u16, b'3' as u16, b'2' as u16, b'.' as u16, b'd' as u16, b'l' as u16, b'l' as u16, 0];
    let m = LoadLibraryW(u.as_ptr());
    if m.is_null() {
        return;
    }
    let f = GetProcAddress(m, b"MessageBoxA\0".as_ptr());
    if f.is_null() {
        return;
    }
    let f: unsafe extern "system" fn(*mut c_void, *const u8, *const u8, u32) -> i32 = core::mem::transmute(f);
    f(core::ptr::null_mut(), msg.as_ptr(), b"USB logger\0".as_ptr(), 0x30);
}

/// Fixed-size line buffer.
struct Line {
    b: [u8; 512],
    n: usize,
}
impl Write for Line {
    fn write_str(&mut self, s: &str) -> core::fmt::Result {
        for &c in s.as_bytes() {
            if self.n < self.b.len() - 2 {
                self.b[self.n] = c;
                self.n += 1;
            }
        }
        Ok(())
    }
}

fn micros() -> i64 {
    if INIT.load(Ordering::Acquire) != 2 {
        return 0;
    }
    let mut t = 0i64;
    unsafe { QueryPerformanceCounter(&mut t) };
    let d = t - T0.load(Ordering::Relaxed);
    let f = FREQ.load(Ordering::Relaxed);
    d / f * 1_000_000 + d % f * 1_000_000 / f
}

fn emit(l: &mut Line) {
    l.b[l.n] = b'\r';
    l.b[l.n + 1] = b'\n';
    let h = LOG.load(Ordering::Relaxed);
    if h == -1 || h == 0 {
        return;
    }
    while LOCK.compare_exchange(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        core::hint::spin_loop();
    }
    let mut done = 0u32;
    unsafe { WriteFile(h as *mut c_void, l.b.as_ptr(), (l.n + 2) as u32, &mut done, core::ptr::null_mut()) };
    LOCK.store(false, Ordering::Release);
}

fn note(a: core::fmt::Arguments) {
    let mut l = Line { b: [0; 512], n: 0 };
    let _ = write!(l, "{} # ", micros());
    let _ = l.write_fmt(a);
    emit(&mut l);
}

fn frame(dir: char, p: *const u8, n: u32) {
    let mut l = Line { b: [0; 512], n: 0 };
    let _ = write!(l, "{} {}", micros(), dir);
    let n = (n as usize).min(150);
    for i in 0..n {
        let _ = write!(l, " {:02X}", unsafe { *p.add(i) });
    }
    emit(&mut l);
}

fn real(name: &[u8]) -> *mut c_void {
    let m = REAL.load(Ordering::Relaxed);
    if m == 0 || INIT.load(Ordering::Acquire) != 2 {
        return core::ptr::null_mut();
    }
    unsafe { GetProcAddress(m as *mut c_void, name.as_ptr()) }
}

/// FT_OTHER_ERROR, returned when the real DLL or function is missing.
const NO_REAL: Status = 4;

macro_rules! real {
    ($name:literal, fn($($t:ty),*)) => {{
        init();
        let p = real(concat!($name, "\0").as_bytes());
        if p.is_null() {
            note(format_args!(concat!($name, ": not in the real DLL")));
            None
        } else {
            Some(unsafe { core::mem::transmute::<*mut c_void, extern "system" fn($($t),*) -> Status>(p) })
        }
    }};
}

// ---- the FTDI functions ----

#[no_mangle]
pub extern "system" fn FT_ListDevices(a1: *mut c_void, a2: *mut c_void, flags: u32) -> Status {
    let Some(f) = real!("FT_ListDevices", fn(*mut c_void, *mut c_void, u32)) else { return NO_REAL };
    let r = f(a1, a2, flags);
    if flags == 0x8000_0000 && r == 0 && !a1.is_null() {
        note(format_args!("FT_ListDevices count {} -> {r}", unsafe { *(a1 as *const u32) }));
    } else {
        note(format_args!("FT_ListDevices flags {flags:#X} -> {r}"));
    }
    r
}

#[no_mangle]
pub extern "system" fn FT_OpenEx(a1: *mut c_void, flags: u32, h: *mut Handle) -> Status {
    let Some(f) = real!("FT_OpenEx", fn(*mut c_void, u32, *mut Handle)) else { return NO_REAL };
    let r = f(a1, flags, h);
    if (flags == 1 || flags == 2) && !a1.is_null() {
        let p = a1 as *const u8;
        let n = unsafe { strlen(p) }.min(64);
        let s = core::str::from_utf8(unsafe { core::slice::from_raw_parts(p, n) }).unwrap_or("?");
        note(format_args!("FT_OpenEx flags {flags} \"{s}\" -> {r}"));
    } else {
        note(format_args!("FT_OpenEx flags {flags} -> {r}"));
    }
    r
}

#[no_mangle]
pub extern "system" fn FT_Close(h: Handle) -> Status {
    let Some(f) = real!("FT_Close", fn(Handle)) else { return NO_REAL };
    let r = f(h);
    note(format_args!("FT_Close -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_Write(h: Handle, buf: *const u8, n: u32, done: *mut u32) -> Status {
    let Some(f) = real!("FT_Write", fn(Handle, *const u8, u32, *mut u32)) else { return NO_REAL };
    let r = f(h, buf, n, done);
    if !buf.is_null() && n > 0 {
        frame('W', buf, n);
    }
    if r != 0 {
        note(format_args!("FT_Write -> {r}"));
    }
    r
}

#[no_mangle]
pub extern "system" fn FT_Read(h: Handle, buf: *mut u8, n: u32, got: *mut u32) -> Status {
    let Some(f) = real!("FT_Read", fn(Handle, *mut u8, u32, *mut u32)) else { return NO_REAL };
    let r = f(h, buf, n, got);
    let k = if got.is_null() { 0 } else { unsafe { *got } };
    if !buf.is_null() && k > 0 {
        frame('R', buf, k);
    }
    if r != 0 || k != n {
        note(format_args!("FT_Read asked {n} got {k} -> {r}"));
    }
    r
}

#[no_mangle]
pub extern "system" fn FT_GetQueueStatus(h: Handle, rx: *mut u32) -> Status {
    // Called in a tight loop: not logged.
    let Some(f) = real!("FT_GetQueueStatus", fn(Handle, *mut u32)) else { return NO_REAL };
    f(h, rx)
}

#[no_mangle]
pub extern "system" fn FT_SetBaudRate(h: Handle, baud: u32) -> Status {
    let Some(f) = real!("FT_SetBaudRate", fn(Handle, u32)) else { return NO_REAL };
    let r = f(h, baud);
    note(format_args!("FT_SetBaudRate {baud} -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_SetDataCharacteristics(h: Handle, bits: u8, stop: u8, parity: u8) -> Status {
    let Some(f) = real!("FT_SetDataCharacteristics", fn(Handle, u8, u8, u8)) else { return NO_REAL };
    let r = f(h, bits, stop, parity);
    note(format_args!("FT_SetDataCharacteristics bits {bits} stop {stop} parity {parity} -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_SetFlowControl(h: Handle, flow: u16, xon: u8, xoff: u8) -> Status {
    let Some(f) = real!("FT_SetFlowControl", fn(Handle, u16, u8, u8)) else { return NO_REAL };
    let r = f(h, flow, xon, xoff);
    note(format_args!("FT_SetFlowControl {flow:#X} -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_SetLatencyTimer(h: Handle, ms: u8) -> Status {
    let Some(f) = real!("FT_SetLatencyTimer", fn(Handle, u8)) else { return NO_REAL };
    let r = f(h, ms);
    note(format_args!("FT_SetLatencyTimer {ms} -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_SetBitMode(h: Handle, mask: u8, mode: u8) -> Status {
    let Some(f) = real!("FT_SetBitMode", fn(Handle, u8, u8)) else { return NO_REAL };
    let r = f(h, mask, mode);
    note(format_args!("FT_SetBitMode mask {mask:#04X} mode {mode:#04X} -> {r}"));
    r
}

// Not imported by MyPlasmCNC.exe today; passed through in case another
// version uses them.
#[no_mangle]
pub extern "system" fn FT_Purge(h: Handle, mask: u32) -> Status {
    let Some(f) = real!("FT_Purge", fn(Handle, u32)) else { return NO_REAL };
    let r = f(h, mask);
    note(format_args!("FT_Purge {mask} -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_SetTimeouts(h: Handle, rd: u32, wr: u32) -> Status {
    let Some(f) = real!("FT_SetTimeouts", fn(Handle, u32, u32)) else { return NO_REAL };
    let r = f(h, rd, wr);
    note(format_args!("FT_SetTimeouts read {rd} write {wr} -> {r}"));
    r
}

#[no_mangle]
pub extern "system" fn FT_ResetDevice(h: Handle) -> Status {
    let Some(f) = real!("FT_ResetDevice", fn(Handle)) else { return NO_REAL };
    let r = f(h);
    note(format_args!("FT_ResetDevice -> {r}"));
    r
}
