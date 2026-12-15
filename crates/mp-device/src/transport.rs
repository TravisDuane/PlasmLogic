//! Byte transports. `FtdiTransport` loads the FTDI D2XX driver (`ftd2xx.dll`)
//! at runtime, so the app builds and runs (offline/simulation) without it.

use crate::{DeviceError, Result};
use std::time::{Duration, Instant};

pub trait Transport {
    fn write_all(&mut self, data: &[u8]) -> Result<()>;
    /// Read exactly `buf.len()` bytes or fail after `timeout`.
    fn read_exact(&mut self, buf: &mut [u8], timeout: Duration) -> Result<()>;
    /// Drop any stale received bytes.
    fn purge(&mut self) -> Result<()>;
}

/// Serial settings of the stock controller (see docs/PROTOCOL.md).
pub const BAUD: u32 = 921_600;
pub const DESCRIPTION: &str = "MyPlasm CNC";

#[cfg(windows)]
mod ftdi {
    use super::*;
    use std::ffi::{c_void, CString};

    // Minimal kernel32 bindings: avoids extra crates (and the GNU `dlltool`
    // step that breaks on paths with spaces).
    #[link(name = "kernel32")]
    extern "system" {
        fn LoadLibraryW(name: *const u16) -> *mut c_void;
        fn GetProcAddress(module: *mut c_void, name: *const u8) -> *mut c_void;
        fn FreeLibrary(module: *mut c_void) -> i32;
    }

    type Handle = *mut c_void;
    type Status = u32;
    const OPEN_BY_DESCRIPTION: u32 = 2;
    const LIST_BY_INDEX: u32 = 0x4000_0000;
    const LIST_NUMBER_ONLY: u32 = 0x8000_0000;
    const BITS_8: u8 = 8;
    const STOP_BITS_2: u8 = 2;
    const PARITY_NONE: u8 = 0;
    const FLOW_NONE: u16 = 0;
    const PURGE_RX_TX: u32 = 3;

    /// The D2XX entry points we use, resolved once.
    struct Api {
        module: *mut c_void,
        list: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) -> Status,
        open: unsafe extern "system" fn(*mut c_void, u32, *mut Handle) -> Status,
        close: unsafe extern "system" fn(Handle) -> Status,
        read: unsafe extern "system" fn(Handle, *mut u8, u32, *mut u32) -> Status,
        write: unsafe extern "system" fn(Handle, *const u8, u32, *mut u32) -> Status,
        baud: unsafe extern "system" fn(Handle, u32) -> Status,
        data: unsafe extern "system" fn(Handle, u8, u8, u8) -> Status,
        flow: unsafe extern "system" fn(Handle, u16, u8, u8) -> Status,
        latency: unsafe extern "system" fn(Handle, u8) -> Status,
        timeouts: unsafe extern "system" fn(Handle, u32, u32) -> Status,
        queue: unsafe extern "system" fn(Handle, *mut u32) -> Status,
        purge: unsafe extern "system" fn(Handle, u32) -> Status,
    }

    impl Api {
        fn load() -> Result<Self> {
            // A 64-bit build needs the 64-bit D2XX DLL (System32, installed by
            // FTDI's CDM driver). The 32-bit copy shipped with MyPlasm won't load.
            let name: Vec<u16> = "ftd2xx.dll".encode_utf16().chain(Some(0)).collect();
            let module = unsafe { LoadLibraryW(name.as_ptr()) };
            if module.is_null() {
                return Err(DeviceError::Ftdi("cannot load ftd2xx.dll (FTDI driver not installed?)".into()));
            }
            unsafe fn sym<F: Copy>(m: *mut c_void, n: &str) -> Result<F> {
                let c = CString::new(n).unwrap();
                let p = GetProcAddress(m, c.as_ptr() as *const u8);
                if p.is_null() {
                    return Err(DeviceError::Ftdi(format!("ftd2xx.dll has no {n}")));
                }
                Ok(std::mem::transmute_copy::<*mut c_void, F>(&p))
            }
            unsafe {
                Ok(Self {
                    module,
                    list: sym(module, "FT_ListDevices")?,
                    open: sym(module, "FT_OpenEx")?,
                    close: sym(module, "FT_Close")?,
                    read: sym(module, "FT_Read")?,
                    write: sym(module, "FT_Write")?,
                    baud: sym(module, "FT_SetBaudRate")?,
                    data: sym(module, "FT_SetDataCharacteristics")?,
                    flow: sym(module, "FT_SetFlowControl")?,
                    latency: sym(module, "FT_SetLatencyTimer")?,
                    timeouts: sym(module, "FT_SetTimeouts")?,
                    queue: sym(module, "FT_GetQueueStatus")?,
                    purge: sym(module, "FT_Purge")?,
                })
            }
        }
    }

    impl Drop for Api {
        fn drop(&mut self) {
            unsafe { FreeLibrary(self.module) };
        }
    }

    fn ok(st: Status, what: &str) -> Result<()> {
        if st == 0 {
            Ok(())
        } else {
            Err(DeviceError::Ftdi(format!("{what} failed (FT_STATUS {st})")))
        }
    }

    pub struct FtdiTransport {
        api: Api,
        h: Handle,
    }

    // The handle is only used by whichever thread owns the transport.
    unsafe impl Send for FtdiTransport {}

    impl FtdiTransport {
        /// FTDI description strings of all attached devices.
        pub fn list() -> Result<Vec<String>> {
            let api = Api::load()?;
            let mut n: u32 = 0;
            unsafe {
                ok((api.list)(&mut n as *mut u32 as *mut c_void, std::ptr::null_mut(), LIST_NUMBER_ONLY), "FT_ListDevices")?;
            }
            let mut out = Vec::new();
            for i in 0..n {
                let mut buf = [0u8; 64];
                // With FT_LIST_BY_INDEX the first argument is the index itself.
                let st = unsafe {
                    (api.list)(i as usize as *mut c_void, buf.as_mut_ptr() as *mut c_void, LIST_BY_INDEX | OPEN_BY_DESCRIPTION)
                };
                if st == 0 {
                    let end = buf.iter().position(|&b| b == 0).unwrap_or(buf.len());
                    out.push(String::from_utf8_lossy(&buf[..end]).into_owned());
                }
            }
            Ok(out)
        }

        pub fn open(description: &str) -> Result<Self> {
            let api = Api::load()?;
            let mut h: Handle = std::ptr::null_mut();
            let desc = CString::new(description).unwrap();
            if unsafe { (api.open)(desc.as_ptr() as *mut c_void, OPEN_BY_DESCRIPTION, &mut h) } != 0 {
                // An FTDI chip that is attached but already open elsewhere
                // (e.g. the original MyPlasmCNC.exe) can't be opened or named.
                let mut n: u32 = 0;
                let listed = unsafe {
                    (api.list)(&mut n as *mut u32 as *mut c_void, std::ptr::null_mut(), LIST_NUMBER_ONLY)
                };
                if listed == 0 && n > 0 {
                    return Err(DeviceError::Busy(description.into()));
                }
                return Err(DeviceError::NotFound(description.into()));
            }
            let t = Self { api, h };
            unsafe {
                ok((t.api.baud)(t.h, BAUD), "FT_SetBaudRate")?;
                ok((t.api.data)(t.h, BITS_8, STOP_BITS_2, PARITY_NONE), "FT_SetDataCharacteristics")?;
                ok((t.api.flow)(t.h, FLOW_NONE, 0, 0), "FT_SetFlowControl")?;
                ok((t.api.latency)(t.h, 2), "FT_SetLatencyTimer")?;
                ok((t.api.timeouts)(t.h, 5, 100), "FT_SetTimeouts")?;
            }
            Ok(t)
        }

        fn queue(&self) -> Result<u32> {
            let mut n = 0u32;
            ok(unsafe { (self.api.queue)(self.h, &mut n) }, "FT_GetQueueStatus")?;
            Ok(n)
        }
    }

    impl Transport for FtdiTransport {
        fn write_all(&mut self, data: &[u8]) -> Result<()> {
            let mut written = 0u32;
            ok(unsafe { (self.api.write)(self.h, data.as_ptr(), data.len() as u32, &mut written) }, "FT_Write")?;
            if written as usize != data.len() {
                return Err(DeviceError::Ftdi(format!("short write {written}/{}", data.len())));
            }
            Ok(())
        }

        fn read_exact(&mut self, buf: &mut [u8], timeout: Duration) -> Result<()> {
            let start = Instant::now();
            while (self.queue()? as usize) < buf.len() {
                if start.elapsed() > timeout {
                    return Err(DeviceError::NoReply(1));
                }
                std::thread::sleep(Duration::from_micros(200));
            }
            let mut got = 0u32;
            ok(unsafe { (self.api.read)(self.h, buf.as_mut_ptr(), buf.len() as u32, &mut got) }, "FT_Read")?;
            if got as usize != buf.len() {
                return Err(DeviceError::NoReply(1));
            }
            Ok(())
        }

        fn purge(&mut self) -> Result<()> {
            ok(unsafe { (self.api.purge)(self.h, PURGE_RX_TX) }, "FT_Purge")
        }
    }

    impl Drop for FtdiTransport {
        fn drop(&mut self) {
            unsafe { (self.api.close)(self.h) };
        }
    }
}

#[cfg(windows)]
pub use ftdi::FtdiTransport;
