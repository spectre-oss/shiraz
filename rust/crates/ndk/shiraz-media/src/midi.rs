// SPDX-License-Identifier: GPL-3.0-only
//! One virtual, timestamped MIDI loopback pair per device.
use crate::{Error, Result, now_ns};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Opcode {
    Data = 1,
    Flush = 2,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Packet {
    pub opcode: Opcode,
    pub timestamp: u64,
    pub data: Vec<u8>,
}
#[derive(Default)]
struct Queue {
    packets: VecDeque<Packet>,
    bytes: usize,
}
#[derive(Clone, Default)]
pub struct Device(Arc<Mutex<Queue>>);
pub struct InputPort(Device);
pub struct OutputPort(Device);

impl Device {
    pub const DEVICE_TYPE_VIRTUAL: i32 = 2;
    pub const DEFAULT_PROTOCOL: i32 = 1;
    pub const INPUT_PORTS: usize = 1;
    pub const OUTPUT_PORTS: usize = 1;
    pub fn input(&self, index: usize) -> Result<InputPort> {
        if index >= Self::INPUT_PORTS {
            return Err(Error::Invalid);
        }
        Ok(InputPort(self.clone()))
    }
    pub fn output(&self, index: usize) -> Result<OutputPort> {
        if index >= Self::OUTPUT_PORTS {
            return Err(Error::Invalid);
        }
        Ok(OutputPort(self.clone()))
    }
}
impl InputPort {
    pub fn send(&self, data: &[u8]) -> Result<usize> {
        self.send_at(data, now_ns())
    }
    pub fn send_at(&self, data: &[u8], timestamp: u64) -> Result<usize> {
        let mut q = self.0.0.lock().unwrap();
        if q.packets.len() >= 4096 || data.len() > 16 * 1024 * 1024 - q.bytes {
            return Err(Error::WouldBlock);
        }
        let timestamp = if timestamp == 0 { now_ns() } else { timestamp };
        q.packets.push_back(Packet {
            opcode: Opcode::Data,
            timestamp,
            data: data.to_vec(),
        });
        q.bytes += data.len();
        Ok(data.len())
    }
    pub fn flush(&self) {
        let mut q = self.0.0.lock().unwrap();
        q.packets.clear();
        q.bytes = 0;
        q.packets.push_back(Packet {
            opcode: Opcode::Flush,
            timestamp: now_ns(),
            data: Vec::new(),
        });
    }
}
impl OutputPort {
    pub fn receive(&self) -> Option<Packet> {
        let mut q = self.0.0.lock().unwrap();
        let packet = q.packets.pop_front()?;
        q.bytes -= packet.data.len();
        Some(packet)
    }
    pub fn receive_into(&self, buffer: &mut [u8]) -> Option<(Opcode, u64, usize)> {
        let packet = self.receive()?;
        let n = packet.data.len().min(buffer.len());
        buffer[..n].copy_from_slice(&packet.data[..n]);
        Some((packet.opcode, packet.timestamp, n))
    }
}
