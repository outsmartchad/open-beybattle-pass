use std::collections::BTreeMap;

use crate::constants::{
    header, A0_BATTERY_ADC_MAX, A0_BATTERY_ADC_MIN, A0_BATTERY_MV_PER_LSB, MAX_RING_SLOTS,
    MAX_VALID_SP, PROFILE_RPM_NUMERATOR, PROFILE_TICKS_PER_MS,
};
use crate::types::{
    AttachEvent, LaunchProfile, LaunchSlot, NotificationPacket, PassSnapshot, ProfilePoint,
};

/// Read an unsigned 16-bit little-endian integer at `offset`, returning `0` if out of bounds.
#[inline]
pub fn u16_le(bytes: &[u8], offset: usize) -> u16 {
    if offset + 1 >= bytes.len() {
        return 0;
    }
    u16::from_le_bytes([bytes[offset], bytes[offset + 1]])
}

/// Map 2xAAA alkaline pack voltage (`2.00 V - 3.40 V`) to `0..=100%`.
///
/// Two-point calibrated on hardware against multimeter measurements:
/// - `0xC9` (`201 * 16 = 3216 mV`) -> `86%`
/// - `0xC1` (`193 * 16 = 3088 mV`) -> `77%`
pub fn battery_percent_from_mv(mv: u16) -> u8 {
    let pct = ((i32::from(mv) - 2000) * 100) / 1400;
    pct.clamp(0, 100) as u8
}

/// Decode a `0xA0` attach/detach + live battery ADC notification packet.
pub fn parse_attach_detach(bytes: &[u8]) -> Option<AttachEvent> {
    if bytes.len() <= 9 || bytes[0] != header::ATTACH_DETACH {
        return None;
    }
    let state = bytes[3];
    let is_attached = (state & 0x0F) == 0x04;
    let adc = bytes[4];
    let battery_mv = if (A0_BATTERY_ADC_MIN..=A0_BATTERY_ADC_MAX).contains(&adc) {
        Some(u16::from(adc) * A0_BATTERY_MV_PER_LSB)
    } else {
        None
    };
    let battery_percent = battery_mv.map(battery_percent_from_mv);
    Some(AttachEvent {
        raw_state_byte: state,
        is_attached,
        raw_battery_adc: adc,
        battery_mv,
        battery_percent,
    })
}

/// Returns `true` when `previous -> current` transitions from attached (`0x_4`) to released (`0x_0`).
#[inline]
pub fn is_release_transition(previous_state: Option<u8>, current_state: u8) -> bool {
    match previous_state {
        Some(prev) => (prev & 0x0F) == 0x04 && (current_state & 0x0F) == 0x00,
        None => false,
    }
}

/// Classify a raw inbound BLE notification frame by its byte-0 tag.
pub fn decode_notification(bytes: &[u8]) -> Option<NotificationPacket> {
    let &tag = bytes.first()?;
    match tag {
        header::ATTACH_DETACH => parse_attach_detach(bytes).map(NotificationPacket::AttachDetach),
        header::LIST_FIRST..=header::LIST_LAST => Some(NotificationPacket::RingChunk {
            header: tag,
            raw: bytes.to_vec(),
        }),
        header::CHECKSUM => Some(NotificationPacket::ChecksumTail {
            raw: bytes.to_vec(),
        }),
        header::PROFILE_FIRST..=header::PROFILE_LAST => Some(NotificationPacket::ProfileChunk {
            header: tag,
            raw: bytes.to_vec(),
        }),
        _ => Some(NotificationPacket::HeaderReply {
            raw: bytes.to_vec(),
        }),
    }
}

/// Reassemble the 4 velocity-curve packets (`0x70..=0x73`) into a [`LaunchProfile`].
///
/// Each of the 32 `uint16_le` channels is `nRefs`, the count of `8µs` ticks for one launcher
/// rotation (a **period**, not speed):
/// - `dt_ms = nRefs / 125.0`
/// - `rpm   = 7_500_000 / nRefs`
///
/// Returns `None` if any packet in `0x70..=0x73` is missing/short or fewer than 3 valid points exist.
pub fn parse_profile(packets: &BTreeMap<u8, Vec<u8>>) -> Option<LaunchProfile> {
    let mut points = Vec::with_capacity(32);
    let mut elapsed_ms = 0.0_f64;

    for hdr in header::PROFILE_FIRST..=header::PROFILE_LAST {
        let pkt = packets.get(&hdr)?;
        if pkt.len() < 17 {
            return None;
        }
        let mut offset = 1;
        while offset <= 15 {
            let ticks = u16_le(pkt, offset);
            if ticks > 0 {
                let rpm_u32 = PROFILE_RPM_NUMERATOR / u32::from(ticks);
                if (1..=u32::from(MAX_VALID_SP)).contains(&rpm_u32) {
                    elapsed_ms += f64::from(ticks) / PROFILE_TICKS_PER_MS;
                    points.push(ProfilePoint {
                        ticks,
                        rpm: rpm_u32 as u16,
                        elapsed_ms,
                    });
                }
            }
            offset += 2;
        }
    }

    if points.len() < 3 {
        return None;
    }
    Some(LaunchProfile { points })
}

/// Reassemble `0xB0..=0xB7` packets returned by `GET_DATA` (`0x74`) into a [`PassSnapshot`].
///
/// Enforces a strict completeness gate: every populated ring slot (`1..=min(filled, 50)`) must
/// have its backing packet present with full bytes. Checksum (`0xB7[16]`) is surfaced as a
/// diagnostic boolean rather than discarding otherwise valid data across firmware revisions.
pub fn parse_snapshot(packets: &BTreeMap<u8, Vec<u8>>) -> Option<PassSnapshot> {
    let b7 = packets.get(&header::CHECKSUM)?;
    if b7.len() <= 16 {
        return None;
    }
    let b6 = packets.get(&header::LIST_LAST)?;
    if b6.len() <= 11 {
        return None;
    }

    let mut sum: u32 = 0;
    for hdr in header::LIST_FIRST..=header::LIST_LAST {
        if let Some(pkt) = packets.get(&hdr) {
            let limit = pkt.len().min(17);
            for &b in &pkt[1..limit] {
                sum += u32::from(b);
            }
        }
    }
    let checksum_matched = (sum & 0xFF) as u8 == b7[16];

    let max_sp = u16_le(b6, 7);
    let shoot_count = u16_le(b6, 9);
    let filled = usize::from(u16_le(b6, 11)).min(MAX_RING_SLOTS);

    let mut launches = Vec::with_capacity(filled);
    for k in 1..=filled {
        let pkt_header = ((k - 1) >> 3) as u8 + header::LIST_FIRST;
        let offset = ((k - 1) & 7) * 2 + 1;
        let pkt = packets.get(&pkt_header)?;
        if pkt.len() <= offset + 1 {
            return None;
        }
        launches.push(LaunchSlot {
            index: k as u16,
            sp: u16_le(pkt, offset),
        });
    }

    Some(PassSnapshot {
        max_sp,
        shoot_count,
        launches,
        checksum_matched,
    })
}

/// Stateful stream assembler that buffers multi-packet bursts (`0xB0..=0xB7` and `0x70..=0x73`)
/// and yields complete domain events as notifications arrive.
#[derive(Debug, Default)]
pub struct PacketAssembler {
    ring_packets: BTreeMap<u8, Vec<u8>>,
    profile_packets: BTreeMap<u8, Vec<u8>>,
    last_attach_state: Option<u8>,
}

/// High-level event produced by [`PacketAssembler::feed`].
#[derive(Debug, Clone, PartialEq)]
pub enum AssembledEvent {
    AttachDetach {
        event: AttachEvent,
        is_release_edge: bool,
    },
    Snapshot(PassSnapshot),
    Profile(LaunchProfile),
    HeaderReply(Vec<u8>),
}

impl PacketAssembler {
    pub fn new() -> Self {
        Self::default()
    }

    /// Clear in-flight ring and profile buffers (call at the start of every pull or disconnect).
    pub fn clear_buffers(&mut self) {
        self.ring_packets.clear();
        self.profile_packets.clear();
    }

    /// Feed one raw notification packet from the Pass; returns an event once a packet or burst completes.
    pub fn feed(&mut self, bytes: &[u8]) -> Option<AssembledEvent> {
        match decode_notification(bytes)? {
            NotificationPacket::AttachDetach(event) => {
                let is_release_edge =
                    is_release_transition(self.last_attach_state, event.raw_state_byte);
                self.last_attach_state = Some(event.raw_state_byte);
                Some(AssembledEvent::AttachDetach {
                    event,
                    is_release_edge,
                })
            }
            NotificationPacket::RingChunk { header, raw } => {
                self.ring_packets.insert(header, raw);
                None
            }
            NotificationPacket::ChecksumTail { raw } => {
                self.ring_packets.insert(header::CHECKSUM, raw);
                parse_snapshot(&self.ring_packets).map(AssembledEvent::Snapshot)
            }
            NotificationPacket::ProfileChunk { header, raw } => {
                self.profile_packets.insert(header, raw);
                if header == header::PROFILE_LAST {
                    parse_profile(&self.profile_packets).map(AssembledEvent::Profile)
                } else {
                    None
                }
            }
            NotificationPacket::HeaderReply { raw } => Some(AssembledEvent::HeaderReply(raw)),
        }
    }
}

/// Speculative fallback voltage detector on `GET_HEADER` replies for firmware revisions
/// that expose neither GATT `0x2A19` nor `0xA0` offset-4 ADC.
#[derive(Debug, Default)]
pub struct HeaderBatteryProbe {
    candidates: BTreeMap<usize, (u16, usize)>,
    adopted_offset: Option<usize>,
}

impl HeaderBatteryProbe {
    pub const VALID_MV_MIN: u16 = 1700;
    pub const VALID_MV_MAX: u16 = 3400;
    pub const REQUIRED_STABLE_HITS: usize = 5;
    pub const MAX_JITTER_MV: u16 = 60;

    pub fn new() -> Self {
        Self::default()
    }

    pub fn adopted_offset(&self) -> Option<usize> {
        self.adopted_offset
    }

    pub fn reset_candidates(&mut self) {
        self.candidates.clear();
    }

    pub fn ingest(&mut self, bytes: &[u8]) -> Option<u8> {
        if let Some(off) = self.adopted_offset {
            if off + 1 >= bytes.len() {
                return None;
            }
            let mv = u16_le(bytes, off);
            if !(Self::VALID_MV_MIN..=Self::VALID_MV_MAX).contains(&mv) {
                self.adopted_offset = None;
                self.candidates.clear();
                return None;
            }
            return Some(battery_percent_from_mv(mv));
        }

        for off in 1..=6 {
            if off + 1 >= bytes.len() {
                break;
            }
            let mv = u16_le(bytes, off);
            if !(Self::VALID_MV_MIN..=Self::VALID_MV_MAX).contains(&mv) {
                self.candidates.remove(&off);
                continue;
            }
            match self.candidates.get(&off).copied() {
                Some((prev_mv, hits)) if prev_mv.abs_diff(mv) <= Self::MAX_JITTER_MV => {
                    self.candidates.insert(off, (mv, hits + 1));
                }
                _ => {
                    self.candidates.insert(off, (mv, 1));
                }
            }
        }

        let mut survivors = self
            .candidates
            .iter()
            .filter(|(_, (_, hits))| *hits >= Self::REQUIRED_STABLE_HITS);
        let first = survivors.next();
        let second = survivors.next();
        if let (Some((&off, &(mv, _))), None) = (first, second) {
            self.adopted_offset = Some(off);
            return Some(battery_percent_from_mv(mv));
        }
        None
    }
}
