use async_trait::async_trait;
use beypass_protocol::Command;

use crate::error::LinkError;

/// Metadata reported for a discovered Beybattle Pass during passive BLE scanning.
#[derive(Debug, Clone)]
pub struct DiscoveredPass {
    pub id: String,
    pub name: String,
    pub rssi: Option<i16>,
}

/// Abstract GATT link to one Beybattle Pass.
///
/// Decoupling the protocol state machine ([`crate::BeybattleClient`]) from `btleplug` lets
/// deterministic integration tests replay real packet captures without hardware, and lets
/// mobile/embedded callers plug in CoreBluetooth or Android GATT directly.
#[async_trait]
pub trait Transport: Send + Sync {
    /// Human-readable device identifier (e.g. BLE address / peripheral UUID).
    fn device_id(&self) -> String;

    /// Write a single-byte command (`0x51`, `0x74`, `0x75`) to the vendor write characteristic.
    async fn write_command(&self, cmd: Command) -> Result<(), LinkError>;

    /// Await the next raw notification frame from the vendor notify characteristic.
    async fn next_notification(&mut self) -> Result<Option<Vec<u8>>, LinkError>;

    /// Optionally read the standard GATT Battery Level (`0x2A19`), returning `None` if absent.
    async fn read_battery_level(&self) -> Result<Option<u8>, LinkError>;

    /// Cleanly tear down the BLE connection.
    async fn disconnect(&mut self) -> Result<(), LinkError>;
}
