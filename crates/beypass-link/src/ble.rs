use std::pin::Pin;
use std::time::Duration;

use async_trait::async_trait;
use beypass_protocol::{Command, BATTERY_CHARACTERISTIC_UUID, DEVICE_NAME, MAIN_SERVICE_UUID};
use btleplug::api::{
    Central, CharPropFlags, Characteristic, Manager as _, Peripheral as _, ScanFilter,
    ValueNotification, WriteType,
};
use btleplug::platform::{Adapter, Manager, Peripheral};
use futures::{Stream, StreamExt};
use tracing::{debug, info};

use crate::error::LinkError;
use crate::transport::{DiscoveredPass, Transport};

async fn default_adapter() -> Result<Adapter, LinkError> {
    let manager = Manager::new().await?;
    let adapters = manager.adapters().await?;
    adapters.into_iter().next().ok_or(LinkError::NoAdapter)
}

/// Passively scan for nearby Takara Tomy Beybattle Passes (`BEYBLADE_TOOL01`).
pub async fn scan_passes(timeout: Duration) -> Result<Vec<DiscoveredPass>, LinkError> {
    let adapter = default_adapter().await?;
    adapter.start_scan(ScanFilter::default()).await?;
    tokio::time::sleep(timeout).await;
    let _ = adapter.stop_scan().await;

    let mut found = Vec::new();
    for p in adapter.peripherals().await? {
        if let Some(props) = p.properties().await? {
            if props.local_name.as_deref() == Some(DEVICE_NAME) {
                found.push(DiscoveredPass {
                    id: p.id().to_string(),
                    name: DEVICE_NAME.to_string(),
                    rssi: props.rssi,
                });
            }
        }
    }
    Ok(found)
}

/// Cross-platform `btleplug` BLE transport (CoreBluetooth on macOS, BlueZ on Linux, WinRT on Windows).
pub struct BtleplugTransport {
    peripheral: Peripheral,
    device_id: String,
    write_char: Characteristic,
    write_type: WriteType,
    notify_char: Characteristic,
    battery_char: Option<Characteristic>,
    notifications: tokio::sync::Mutex<Pin<Box<dyn Stream<Item = ValueNotification> + Send>>>,
}

impl BtleplugTransport {
    /// Scan for the first `BEYBLADE_TOOL01` peripheral, connect GATT-direct (no OS bonding),
    /// bind write/notify characteristics by GATT property flags, and enable notifications.
    pub async fn connect(scan_timeout: Duration) -> Result<Self, LinkError> {
        let adapter = default_adapter().await?;
        adapter.start_scan(ScanFilter::default()).await?;

        let deadline = tokio::time::Instant::now() + scan_timeout;
        let peripheral = 'scan: loop {
            for p in adapter.peripherals().await? {
                if let Some(props) = p.properties().await? {
                    if props.local_name.as_deref() == Some(DEVICE_NAME) {
                        let _ = adapter.stop_scan().await;
                        break 'scan p;
                    }
                }
            }
            if tokio::time::Instant::now() >= deadline {
                let _ = adapter.stop_scan().await;
                return Err(LinkError::DeviceNotFound(scan_timeout));
            }
            tokio::time::sleep(Duration::from_millis(200)).await;
        };

        let device_id = peripheral.id().to_string();
        info!("connecting GATT-direct to {} ({})", DEVICE_NAME, device_id);
        peripheral.connect().await?;
        peripheral.discover_services().await?;

        let chars = peripheral.characteristics();
        let main_chars: Vec<Characteristic> = chars
            .iter()
            .filter(|c| c.service_uuid == MAIN_SERVICE_UUID)
            .cloned()
            .collect();

        if main_chars.len() < 2 {
            let _ = peripheral.disconnect().await;
            return Err(LinkError::MissingService);
        }

        // Bind strictly by GATT property flags, never discovery order.
        let notify_char = main_chars
            .iter()
            .find(|c| {
                c.properties
                    .intersects(CharPropFlags::NOTIFY | CharPropFlags::INDICATE)
            })
            .cloned()
            .ok_or(LinkError::MissingCharacteristics)?;

        let write_char = main_chars
            .iter()
            .find(|c| {
                c.properties
                    .intersects(CharPropFlags::WRITE_WITHOUT_RESPONSE | CharPropFlags::WRITE)
            })
            .cloned()
            .ok_or(LinkError::MissingCharacteristics)?;

        let write_type = if write_char
            .properties
            .contains(CharPropFlags::WRITE_WITHOUT_RESPONSE)
        {
            WriteType::WithoutResponse
        } else {
            WriteType::WithResponse
        };

        let battery_char = chars
            .iter()
            .find(|c| {
                c.uuid == BATTERY_CHARACTERISTIC_UUID
                    && c.uuid != write_char.uuid
                    && c.uuid != notify_char.uuid
            })
            .cloned();

        debug!(
            "bound write={} ({:?}), notify={}, battery={}",
            write_char.uuid,
            write_type,
            notify_char.uuid,
            battery_char.is_some()
        );

        peripheral.subscribe(&notify_char).await?;
        let notifications = tokio::sync::Mutex::new(peripheral.notifications().await?);

        Ok(Self {
            peripheral,
            device_id,
            write_char,
            write_type,
            notify_char,
            battery_char,
            notifications,
        })
    }
}

#[async_trait]
impl Transport for BtleplugTransport {
    fn device_id(&self) -> String {
        self.device_id.clone()
    }

    async fn write_command(&self, cmd: Command) -> Result<(), LinkError> {
        self.peripheral
            .write(&self.write_char, &cmd.as_bytes(), self.write_type)
            .await?;
        Ok(())
    }

    async fn next_notification(&mut self) -> Result<Option<Vec<u8>>, LinkError> {
        let mut stream = self.notifications.lock().await;
        while let Some(note) = stream.next().await {
            if note.uuid == self.notify_char.uuid {
                return Ok(Some(note.value));
            }
        }
        Ok(None)
    }

    async fn read_battery_level(&self) -> Result<Option<u8>, LinkError> {
        let Some(ref bat) = self.battery_char else {
            return Ok(None);
        };
        let bytes = self.peripheral.read(bat).await?;
        Ok(bytes.first().copied())
    }

    async fn disconnect(&mut self) -> Result<(), LinkError> {
        let _ = self.peripheral.unsubscribe(&self.notify_char).await;
        let _ = self.peripheral.disconnect().await;
        Ok(())
    }
}
