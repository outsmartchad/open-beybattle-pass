use thiserror::Error;

#[derive(Debug, Error)]
pub enum LinkError {
    #[error("no Bluetooth adapter available on this host")]
    NoAdapter,
    #[error("no Beybattle Pass (BEYBLADE_TOOL01) found within {0:?}")]
    DeviceNotFound(std::time::Duration),
    #[error("vendor GATT service 55c40000-f8eb-11ec-b939-0242ac120002 not found on peripheral")]
    MissingService,
    #[error("missing required write or notify characteristic on vendor GATT service")]
    MissingCharacteristics,
    #[error("timed out waiting for Pass response after {0:?}")]
    Timeout(std::time::Duration),
    #[error("BLE notification stream closed unexpectedly")]
    StreamClosed,
    #[error("transport error: {0}")]
    Transport(String),
}

#[cfg(feature = "ble")]
impl From<btleplug::Error> for LinkError {
    fn from(err: btleplug::Error) -> Self {
        Self::Transport(err.to_string())
    }
}
