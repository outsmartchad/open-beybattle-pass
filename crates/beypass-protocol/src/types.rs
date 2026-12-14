use serde::{Deserialize, Serialize};

/// One launch stored in the Pass's 50-slot ring buffer (`index` is 1-based, oldest -> newest).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LaunchSlot {
    /// 1-based ring position (`1..=50`).
    pub index: u16,
    /// Shoot Power reading recorded by the Pass.
    pub sp: u16,
}

/// Complete launch ring snapshot assembled from `0xB0..=0xB7` packets returned by `GET_DATA` (`0x74`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PassSnapshot {
    pub max_sp: u16,
    pub shoot_count: u16,
    pub launches: Vec<LaunchSlot>,
    pub checksum_matched: bool,
}

impl PassSnapshot {
    /// Most recent launch SP in the ring buffer, or `0` if empty.
    pub fn latest_sp(&self) -> u16 {
        self.launches.last().map(|l| l.sp).unwrap_or(0)
    }

    /// Computes the monotonic hardware launch ordinal for each slot in the ring.
    ///
    /// Even after the 50-slot ring fills up and `index` saturates at `1..=50`,
    /// `ordinal = shoot_count - filled + index` remains strictly monotonic across
    /// reconnects so local storage can deduplicate reliably.
    pub fn ordinal_launches(&self) -> Vec<(u32, LaunchSlot)> {
        let filled = self.launches.len() as u32;
        let base = u32::from(self.shoot_count).saturating_sub(filled);
        self.launches
            .iter()
            .copied()
            .map(|slot| (base + u32::from(slot.index), slot))
            .collect()
    }
}

/// One discrete rotation sample along the launch velocity curve (`0x70..=0x73`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct ProfilePoint {
    /// Raw `8µs` sensor tick period (`nRefs`) measured for one launcher rotation.
    pub ticks: u16,
    /// Instantaneous rotational speed (`7_500_000 / ticks`).
    pub rpm: u16,
    /// Cumulative elapsed milliseconds from the beginning of the pull (non-uniform spacing).
    pub elapsed_ms: f64,
}

/// Full decoded velocity curve for the most recent launch.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct LaunchProfile {
    pub points: Vec<ProfilePoint>,
}

impl LaunchProfile {
    pub fn initial_rpm(&self) -> u16 {
        self.points.first().map(|p| p.rpm).unwrap_or(0)
    }

    pub fn peak_rpm(&self) -> u16 {
        self.points.iter().map(|p| p.rpm).max().unwrap_or(0)
    }

    pub fn final_rpm(&self) -> u16 {
        self.points.last().map(|p| p.rpm).unwrap_or(0)
    }

    pub fn total_duration_ms(&self) -> f64 {
        self.points.last().map(|p| p.elapsed_ms).unwrap_or(0.0)
    }
}

/// Decoded `0xA0` attach/detach + live battery ADC telemetry notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct AttachEvent {
    pub raw_state_byte: u8,
    pub is_attached: bool,
    /// Raw 8-bit ADC reading at byte offset 4 (`16 mV / LSB`).
    pub raw_battery_adc: u8,
    /// Calibrated pack voltage in millivolts when `raw_battery_adc` is within `106..=212`.
    pub battery_mv: Option<u16>,
    /// Calibrated 2xAAA alkaline percentage (`0..=100`).
    pub battery_percent: Option<u8>,
}

/// Classified inbound BLE notification frame from the vendor notify characteristic.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum NotificationPacket {
    AttachDetach(AttachEvent),
    RingChunk { header: u8, raw: Vec<u8> },
    ChecksumTail { raw: Vec<u8> },
    ProfileChunk { header: u8, raw: Vec<u8> },
    HeaderReply { raw: Vec<u8> },
}
