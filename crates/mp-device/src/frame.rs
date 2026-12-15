//! The stock 24-byte frame and the retrying transaction (see docs/PROTOCOL.md).

use crate::transport::Transport;
use crate::{DeviceError, Result};
use std::time::Duration;

pub const FRAME_LEN: usize = 24;
pub const OFF_CMD: usize = 0x14;
pub const OFF_FLAG: usize = 0x15;
pub const OFF_SEQ: usize = 0x16;
pub const OFF_SUM: usize = 0x17;
const SUM_SEED: u8 = 0x55;
pub const MAX_ATTEMPTS: u32 = 16;

pub fn checksum(f: &[u8; FRAME_LEN]) -> u8 {
    f[..OFF_SUM].iter().fold(SUM_SEED, |a, &b| a.wrapping_add(b))
}

/// A request frame: five i32 parameters and a command byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Request {
    pub cmd: u8,
    pub p: [i32; 5],
}

impl Request {
    pub fn new(cmd: u8) -> Self {
        Self { cmd, p: [0; 5] }
    }
    pub fn with(mut self, i: usize, v: i32) -> Self {
        self.p[i] = v;
        self
    }
    pub fn encode(&self, seq: u8) -> [u8; FRAME_LEN] {
        let mut f = [0u8; FRAME_LEN];
        for (i, v) in self.p.iter().enumerate() {
            f[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        f[OFF_CMD] = self.cmd;
        f[OFF_FLAG] = 0x01; // firmware rejects requests without this
        f[OFF_SEQ] = seq;
        f[OFF_SUM] = checksum(&f);
        f
    }
    /// Used by the simulator to read what the host sent.
    pub fn decode(f: &[u8; FRAME_LEN]) -> Option<(Self, u8)> {
        if checksum(f) != f[OFF_SUM] || f[OFF_FLAG] != 0x01 {
            return None;
        }
        Some((Self { cmd: f[OFF_CMD], p: words(f) }, f[OFF_SEQ]))
    }
}

/// A reply frame: five i32 status words and the event byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reply {
    pub s: [i32; 5],
    pub event: u8,
}

impl Reply {
    pub fn encode(&self) -> [u8; FRAME_LEN] {
        let mut f = [0u8; FRAME_LEN];
        for (i, v) in self.s.iter().enumerate() {
            f[i * 4..i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        f[OFF_SEQ] = self.event;
        f[OFF_SUM] = checksum(&f);
        f
    }
    pub fn decode(f: &[u8; FRAME_LEN]) -> Result<Self> {
        if checksum(f) != f[OFF_SUM] {
            return Err(DeviceError::Other("bad reply checksum".into()));
        }
        if f[OFF_FLAG] != 0 {
            return Err(DeviceError::Rejected);
        }
        Ok(Self { s: words(f), event: f[OFF_SEQ] })
    }
}

fn words(f: &[u8; FRAME_LEN]) -> [i32; 5] {
    std::array::from_fn(|i| i32::from_le_bytes(f[i * 4..i * 4 + 4].try_into().unwrap()))
}

/// Link-quality counters, the data behind MyPlasm's "USB Interferences" gauge.
#[derive(Debug, Clone, Copy, Default)]
pub struct LinkStats {
    pub transactions: u64,
    pub retries: u64,
    pub failures: u64,
    pub max_retries_in_one: u32,
}

/// Owns the transport and the sequence counter; runs request/reply exchanges.
pub struct Link<T: Transport> {
    t: T,
    seq: u8,
    pub timeout: Duration,
    pub stats: LinkStats,
}

impl<T: Transport> Link<T> {
    pub fn new(t: T) -> Self {
        Self { t, seq: 0, timeout: Duration::from_millis(50), stats: LinkStats::default() }
    }

    pub fn transport_mut(&mut self) -> &mut T {
        &mut self.t
    }

    /// One logical transaction: new sequence number, resent unchanged on retry.
    pub fn transact(&mut self, req: Request) -> Result<Reply> {
        self.seq = self.seq.wrapping_add(1);
        let frame = req.encode(self.seq);
        self.stats.transactions += 1;
        let mut last_err = DeviceError::NoReply(MAX_ATTEMPTS);
        for attempt in 0..MAX_ATTEMPTS {
            if attempt > 0 {
                self.stats.retries += 1;
                self.stats.max_retries_in_one = self.stats.max_retries_in_one.max(attempt);
                std::thread::sleep(Duration::from_millis(2 * attempt as u64));
            }
            self.t.purge()?;
            self.t.write_all(&frame)?;
            let mut buf = [0u8; FRAME_LEN];
            match self.t.read_exact(&mut buf, self.timeout) {
                Ok(()) => match Reply::decode(&buf) {
                    Ok(r) => return Ok(r),
                    Err(e) => last_err = e,
                },
                Err(e) => last_err = e,
            }
            log::debug!("cmd {:#04x} attempt {} failed: {last_err}", req.cmd, attempt + 1);
        }
        self.stats.failures += 1;
        Err(last_err)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checksum_matches_host_algorithm() {
        // Host: sum = 'U' + bytes[0..len-1), stored at [len-1].
        let f = Request::new(0xCB).with(0, 0x01020304).encode(7);
        let manual = f[..23].iter().fold(b'U', |a, &b| a.wrapping_add(b));
        assert_eq!(f[23], manual);
        assert_eq!(f[0x14], 0xCB);
        assert_eq!(f[0x15], 1);
        assert_eq!(f[0x16], 7);
        assert_eq!(&f[0..4], &[4, 3, 2, 1]);
    }

    #[test]
    fn request_roundtrip() {
        let r = Request::new(0x1E).with(0, -5).with(4, 1234);
        let (back, seq) = Request::decode(&r.encode(9)).unwrap();
        assert_eq!((back, seq), (r, 9));
    }

    #[test]
    fn corrupted_reply_is_rejected() {
        let mut f = Reply { s: [1, 2, 3, 4, 5], event: 0 }.encode();
        f[3] ^= 0x40;
        assert!(Reply::decode(&f).is_err());
    }
}
