use uuid::Uuid;

/// BLE advertised local name of the Takara Tomy Beybattle Pass (BX-09).
pub const DEVICE_NAME: &str = "BEYBLADE_TOOL01";

/// Vendor GATT service carrying both the outbound command characteristic and inbound notification stream.
pub const MAIN_SERVICE_UUID: Uuid = Uuid::from_u128(0x55c40000_f8eb_11ec_b939_0242ac120002);

/// Standard Bluetooth SIG Battery Service (0x180F) — optional fallback, absent on many retail units.
pub const BATTERY_SERVICE_UUID: Uuid = Uuid::from_u128(0x0000180f_0000_1000_8000_00805f9b34fb);

/// Standard Bluetooth SIG Battery Level characteristic (0x2A19).
pub const BATTERY_CHARACTERISTIC_UUID: Uuid =
    Uuid::from_u128(0x00002a19_0000_1000_8000_00805f9b34fb);

/// Notification byte-0 tags emitted by the Pass.
pub mod header {
    /// Spontaneous attach/detach event + undocumented 8-bit battery ADC at byte offset 4.
    pub const ATTACH_DETACH: u8 = 0xA0;
    /// First packet of the 50-slot Shoot Power ring buffer (`0xB0..=0xB6`).
    pub const LIST_FIRST: u8 = 0xB0;
    /// Final ring-buffer packet carrying slots 49-50 plus `maxSP`, `shootCount`, and `filled`.
    pub const LIST_LAST: u8 = 0xB6;
    /// Snapshot trailer carrying diagnostic 8-bit sum checksum at byte offset 16.
    pub const CHECKSUM: u8 = 0xB7;
    /// First packet of the 32-channel launch velocity curve (`0x70..=0x73`).
    pub const PROFILE_FIRST: u8 = 0x70;
    /// Final packet (`DATA_END`) of the launch velocity curve.
    pub const PROFILE_LAST: u8 = 0x73;
}

/// Outbound single-byte opcodes written to the vendor write characteristic.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u8)]
pub enum Command {
    /// `0x51` — Requests header reply and primes the Pass for a data burst.
    GetHeader = 0x51,
    /// `0x74` — Streams `0xB0..=0xB7` launch history snapshot + `0x70..=0x73` latest RPM curve.
    GetData = 0x74,
    /// `0x75` — **Destructive.** Clears the 50-slot launch ring buffer stored on the Pass.
    Clear = 0x75,
}

impl Command {
    #[inline]
    pub const fn as_byte(self) -> u8 {
        self as u8
    }

    #[inline]
    pub const fn as_bytes(self) -> [u8; 1] {
        [self as u8]
    }
}

/// Each profile channel counts 8µs hardware timer ticks for ONE launcher rotation:
/// `1 rotation / (nRefs * 8µs) * 60s = 7_500_000 / nRefs` [RPM].
pub const PROFILE_RPM_NUMERATOR: u32 = 7_500_000;

/// `nRefs * 8µs` expressed in milliseconds (`nRefs / 125.0`).
pub const PROFILE_TICKS_PER_MS: f64 = 125.0;

/// Maximum plausible Shoot Power / RPM reading reported by the Pass.
pub const MAX_VALID_SP: u16 = 32_767;

/// Capacity of the Pass's on-device launch ring buffer.
pub const MAX_RING_SLOTS: usize = 50;

/// Valid 8-bit ADC envelope at `0xA0` offset 4 (`106 * 16 = 1696 mV` .. `212 * 16 = 3392 mV`).
pub const A0_BATTERY_ADC_MIN: u8 = 106;
pub const A0_BATTERY_ADC_MAX: u8 = 212;

/// Scaling factor for the `0xA0` offset-4 battery ADC byte (`mV = adc * 16`).
pub const A0_BATTERY_MV_PER_LSB: u16 = 16;
