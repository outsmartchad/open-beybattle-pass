//! Transport-generic async BLE client for the Takara Tomy Beybattle Pass (`BX-09`).

#[cfg(feature = "ble")]
pub mod ble;
pub mod client;
pub mod error;
pub mod transport;

#[cfg(feature = "ble")]
pub use ble::{scan_passes, BtleplugTransport};
pub use client::{
    BeybattleClient, LiveEvent, SyncOutcome, PROFILE_REPULL_EARLY, PROFILE_REPULL_LATE,
};
pub use error::LinkError;
pub use transport::{DiscoveredPass, Transport};
