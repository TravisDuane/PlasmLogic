//! Plain COM ports (USB serial boards such as an Arduino or ESP32 running the
//! I/O expander sketch). Win32 directly: no extra crates.

use std::io;

/// Non-blocking byte port.
pub trait Port: Send {
    /// Read what has arrived (0 bytes if nothing).
    fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize>;
    fn write_all(&mut self, data: &[u8]) -> io::Result<()>;
}

#[cfg(windows)]
mod win {
    use super::*;
    use std::ffi::c_void;

    type Handle = *mut c_void;
    const INVALID: Handle = -1isize as Handle;
    const GENERIC_RW: u32 = 0x8000_0000 | 0x4000_0000;
    const OPEN_EXISTING: u32 = 3;
    const PURGE_ALL: u32 = 0x0F;

    #[repr(C)]
    #[derive(Default)]
    struct Dcb {
        len: u32,
        baud: u32,
        bits: u32,
        reserved: u16,
        xon_lim: u16,
        xoff_lim: u16,
        byte_size: u8,
        parity: u8,
        stop_bits: u8,
        xon: i8,
        xoff: i8,
        error: i8,
        eof: i8,
        evt: i8,
        reserved1: u16,
    }

    #[repr(C)]
    struct Timeouts {
        read_interval: u32,
        read_multiplier: u32,
        read_constant: u32,
        write_multiplier: u32,
        write_constant: u32,
    }

    #[link(name = "kernel32")]
    extern "system" {
        fn CreateFileW(name: *const u16, access: u32, share: u32, sec: *mut c_void, disp: u32, flags: u32, tmpl: Handle) -> Handle;
        fn CloseHandle(h: Handle) -> i32;
        fn ReadFile(h: Handle, buf: *mut u8, n: u32, read: *mut u32, ov: *mut c_void) -> i32;
        fn WriteFile(h: Handle, buf: *const u8, n: u32, written: *mut u32, ov: *mut c_void) -> i32;
        fn GetCommState(h: Handle, dcb: *mut Dcb) -> i32;
        fn SetCommState(h: Handle, dcb: *const Dcb) -> i32;
        fn SetCommTimeouts(h: Handle, t: *const Timeouts) -> i32;
        fn PurgeComm(h: Handle, flags: u32) -> i32;
        fn QueryDosDeviceW(name: *const u16, target: *mut u16, max: u32) -> u32;
    }

    pub struct ComPort {
        h: Handle,
    }

    // SAFETY: the handle is only used by the thread that owns the port.
    unsafe impl Send for ComPort {}

    impl ComPort {
        pub fn open(name: &str, baud: u32) -> io::Result<Self> {
            let path: Vec<u16> = format!(r"\\.\{name}").encode_utf16().chain(Some(0)).collect();
            // SAFETY: null-terminated path; plain Win32 calls on our own handle.
            unsafe {
                let h = CreateFileW(path.as_ptr(), GENERIC_RW, 0, std::ptr::null_mut(), OPEN_EXISTING, 0, std::ptr::null_mut());
                if h == INVALID {
                    return Err(io::Error::last_os_error());
                }
                let port = ComPort { h };
                let mut dcb = Dcb { len: std::mem::size_of::<Dcb>() as u32, ..Default::default() };
                if GetCommState(h, &mut dcb) == 0 {
                    return Err(io::Error::last_os_error());
                }
                dcb.baud = baud;
                // fBinary, DTR on (USB boards such as the Leonardo only send
                // while DTR is set), RTS off (keeps ESP32 boards out of reset).
                dcb.bits = 0x0001 | 0x0010;
                dcb.byte_size = 8;
                dcb.parity = 0;
                dcb.stop_bits = 0;
                if SetCommState(h, &dcb) == 0 {
                    return Err(io::Error::last_os_error());
                }
                // Reads return at once with what is there.
                let t = Timeouts { read_interval: u32::MAX, read_multiplier: 0, read_constant: 0, write_multiplier: 0, write_constant: 200 };
                if SetCommTimeouts(h, &t) == 0 {
                    return Err(io::Error::last_os_error());
                }
                PurgeComm(h, PURGE_ALL);
                Ok(port)
            }
        }
    }

    impl Drop for ComPort {
        fn drop(&mut self) {
            // SAFETY: our handle, closed once.
            unsafe {
                CloseHandle(self.h);
            }
        }
    }

    impl Port for ComPort {
        fn read_some(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            let mut n = 0u32;
            // SAFETY: buffer and length match.
            if unsafe { ReadFile(self.h, buf.as_mut_ptr(), buf.len() as u32, &mut n, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(n as usize)
        }

        fn write_all(&mut self, data: &[u8]) -> io::Result<()> {
            let mut n = 0u32;
            // SAFETY: buffer and length match.
            if unsafe { WriteFile(self.h, data.as_ptr(), data.len() as u32, &mut n, std::ptr::null_mut()) } == 0 {
                return Err(io::Error::last_os_error());
            }
            if (n as usize) < data.len() {
                return Err(io::Error::new(io::ErrorKind::TimedOut, "serial write timed out"));
            }
            Ok(())
        }
    }

    /// COM ports Windows knows about now (without opening them, which would
    /// reset an Arduino).
    pub fn list_ports() -> Vec<String> {
        let mut buf = vec![0u16; 1 << 16];
        // SAFETY: null name lists every DOS device into the buffer.
        let n = unsafe { QueryDosDeviceW(std::ptr::null(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
        let mut out: Vec<String> = String::from_utf16_lossy(&buf[..n.min(buf.len())])
            .split('\0')
            .filter(|s| s.len() > 3 && s.starts_with("COM") && s[3..].chars().all(|c| c.is_ascii_digit()))
            .map(String::from)
            .collect();
        out.sort_by_key(|s| s[3..].parse::<u32>().unwrap_or(0));
        out.dedup();
        out
    }
}

#[cfg(windows)]
pub use win::{list_ports, ComPort};

#[cfg(not(windows))]
pub fn list_ports() -> Vec<String> {
    vec![]
}

#[cfg(not(windows))]
pub struct ComPort;

#[cfg(not(windows))]
impl ComPort {
    pub fn open(_name: &str, _baud: u32) -> io::Result<Self> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "COM ports need Windows"))
    }
}

#[cfg(not(windows))]
impl Port for ComPort {
    fn read_some(&mut self, _buf: &mut [u8]) -> io::Result<usize> {
        Ok(0)
    }
    fn write_all(&mut self, _data: &[u8]) -> io::Result<()> {
        Ok(())
    }
}
