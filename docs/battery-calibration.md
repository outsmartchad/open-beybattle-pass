# Battery Voltage Calibration (`0xA0[4]` ADC)

The Beybattle Pass runs on **2 × AAA alkaline cells** (fresh pack ≈ `3.2–3.3 V`, practical radio cutoff ≈ `2.0 V`). Many retail units omit the standard Bluetooth SIG Battery Service (`0x180F` / `0x2A19`), leaving generic BLE scanners unable to display battery state.

## Three-Tier Recovery Cascade

`open-beybattle-pass` recovers live battery telemetry in priority order:

1. **Standard GATT `0x2A19` (`gatt_2a19`)** — read once on connect when present on the peripheral.
2. **Undocumented `0xA0` offset-4 ADC (`a0_adc`)** — embedded in every spontaneous attach/detach notification:
   - Raw 8-bit unsigned ADC value at `bytes[4]`.
   - Resolution: **`16 mV / LSB`** (`mV = adc * 16`).
   - Valid envelope: `106..=212` (`1,696 mV .. 3,392 mV`) — filters out uninitialized `0x00` or flag bytes on non-conforming firmware.
   - Linear alkaline calibration (`2.00 V = 0%`, `3.40 V = 100%`):
     ```text
     battery_percent = clamp(((mV - 2000) * 100) / 1400, 0, 100)
     ```
   - Two-point hardware verification against multimeter reference readings:
     - `0xC9` (`201 × 16 = 3,216 mV`) → **`86%`**
     - `0xC1` (`193 × 16 = 3,088 mV`) → **`77%`**
3. **Speculative `GET_HEADER` voltage probe (`header_probe`)** — implemented in `beypass_protocol::HeaderBatteryProbe`: scans `u16_le` offsets `1..=6` across consecutive `GET_HEADER` replies and adopts an offset only if a **single unique** offset remains inside `1,700..=3,400 mV` across **5** consecutive pulls within `±60 mV` jitter.
