//! In-process model of the stock controller, speaking the real frame format.
//! Used for offline/simulation mode and to test everything above the wire.

use crate::frame::{Reply, Request, FRAME_LEN};
use crate::transport::Transport;
use crate::{DeviceError, Result};
use std::collections::VecDeque;
use std::time::Duration;

#[derive(Debug, Default)]
pub struct SimController {
    pub steps: [i32; 4],
    pub queue: VecDeque<Request>,
    pub outputs: [bool; 2],
    pub stopped: bool,
    last_seq: Option<u8>,
    pending: Option<[u8; FRAME_LEN]>,
    /// Drop the reply to every n-th frame, to exercise retries.
    pub drop_every: Option<u32>,
    frames: u32,
    /// Every command the simulator has executed, in order.
    pub log: Vec<Request>,
    /// Queued entries executed per received frame (0 = machine frozen).
    pub exec_per_frame: usize,
}

impl SimController {
    pub fn new() -> Self {
        Self { exec_per_frame: 1, ..Self::default() }
    }

    /// Execute everything queued (the real firmware does this in its stepper ISR).
    pub fn run_queue(&mut self) {
        self.step(usize::MAX);
    }

    /// Execute up to `n` queued entries, modelling the machine making progress.
    pub fn step(&mut self, n: usize) {
        for _ in 0..n {
            let Some(r) = self.queue.pop_front() else { break };
            match r.cmd {
                0x1E | 0x06 => self.steps.copy_from_slice(&r.p[..4]),
                0x01 => {
                    self.steps[0] = r.p[0];
                    self.steps[1] = r.p[1];
                }
                0x11 | 0x12 => self.outputs[0] = r.cmd == 0x11,
                0x13 | 0x14 => self.outputs[1] = r.cmd == 0x13,
                _ => {}
            }
            self.log.push(r);
        }
    }

    fn handle(&mut self, req: Request, seq: u8) -> Reply {
        let fresh = self.last_seq != Some(seq);
        self.last_seq = Some(seq);
        if fresh {
            match req.cmd {
                0x01..=0x18 | 0x1E | 0x1F | 100 if !self.stopped => {
                    if self.queue.len() < crate::command::QUEUE_SIZE as usize {
                        self.queue.push_back(req);
                    }
                }
                0xCB | 0xCC => self.stopped = false,
                // Controlled stop: the real firmware brakes first; here it is instant.
                0xC8 => {
                    self.queue.clear();
                    self.stopped = true;
                }
                0xD2 | 0xD3 => self.outputs[0] = req.cmd == 0xD2,
                0xD4 | 0xD5 => self.outputs[1] = req.cmd == 0xD4,
                _ => {}
            }
            if !matches!(req.cmd, 0x01..=0x18 | 0x1E | 0x1F | 100) {
                self.log.push(req);
            }
        }
        // The machine keeps working while the host talks to it.
        self.step(self.exec_per_frame);
        match req.cmd {
            0xFD => Reply { s: [1, 2, 49, 0, 0], event: 0 },
            _ => Reply {
                s: [self.steps[0], self.steps[1], self.steps[2], self.steps[3], self.queue.len() as i32],
                event: 0,
            },
        }
    }
}

impl Transport for SimController {
    fn write_all(&mut self, data: &[u8]) -> Result<()> {
        let f: [u8; FRAME_LEN] = data.try_into().map_err(|_| DeviceError::Other("sim: bad frame length".into()))?;
        self.frames += 1;
        let reply = match Request::decode(&f) {
            Some((req, seq)) => self.handle(req, seq).encode(),
            None => {
                let mut r = Reply::default().encode();
                r[crate::frame::OFF_FLAG] = 0xFF;
                r[crate::frame::OFF_SUM] = crate::frame::checksum(&r);
                r
            }
        };
        let drop = self.drop_every.is_some_and(|n| self.frames % n == 0);
        self.pending = if drop { None } else { Some(reply) };
        Ok(())
    }

    fn read_exact(&mut self, buf: &mut [u8], _timeout: Duration) -> Result<()> {
        let r = self.pending.take().ok_or(DeviceError::NoReply(1))?;
        buf.copy_from_slice(&r);
        Ok(())
    }

    fn purge(&mut self) -> Result<()> {
        self.pending = None;
        Ok(())
    }
}
