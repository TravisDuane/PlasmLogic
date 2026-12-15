//! Talking to machines. Layers, bottom up:
//!
//! * [`transport`] – moves bytes (FTDI D2XX, or the in-process simulator).
//! * [`frame`] – the stock MyPlasm 24-byte frame: checksum, sequence, retries.
//! * [`command`] – typed stock-firmware commands and replies.
//! * [`driver`] – the machine-level API the app uses. A different controller
//!   (open firmware, GRBL, ...) only needs a new `MachineDriver` impl.
//!
//! See `docs/PROTOCOL.md` for the protocol and how sure we are of each part.

pub mod command;
pub mod driver;
pub mod frame;
pub mod plan;
pub mod serial;
pub mod sim;
pub mod speed_table;
pub mod transport;

#[derive(Debug, thiserror::Error)]
pub enum DeviceError {
    #[error("USB device \"{0}\" not found")]
    NotFound(String),
    #[error("controller is in use by another program (close MyPlasmCNC.exe)")]
    Busy(String),
    #[error("FTDI driver: {0}")]
    Ftdi(String),
    #[error("no valid reply after {0} attempts")]
    NoReply(u32),
    #[error("controller rejected the frame (checksum/format)")]
    Rejected,
    #[error("not connected")]
    NotConnected,
    #[error("{0}")]
    Other(String),
}

pub type Result<T> = std::result::Result<T, DeviceError>;
