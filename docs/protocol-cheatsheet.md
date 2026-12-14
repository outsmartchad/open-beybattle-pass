# Beybattle Pass (`BX-09`) BLE Protocol Cheatsheet

| Property | Value |
|---|---|
| Official product name | Takara Tomy Beybattle Pass (`BX-09` / ベイバトルパス) |
| Advertised BLE name | `BEYBLADE_TOOL01` |
| Vendor GATT Service UUID | `55c40000-f8eb-11ec-b939-0242ac120002` |
| Optional Battery Service / Char | `0x180F` / `0x2A19` (often absent on retail units) |
| Bonding / Pairing | **None** — connect GATT-direct; OS bonding fails with a bogus PIN prompt |
| Endianness | Unsigned 16-bit little-endian (`u16::from_le_bytes`) |

---

## Outbound Commands (1 byte written to vendor write characteristic)

| Byte | Name | Behaviour |
|---|---|---|
| `0x51` | `GET_HEADER` | Requests device header reply; primes the Pass for `GET_DATA` |
| `0x74` | `GET_DATA` | Streams `0xB0..=0xB7` launch snapshot + `0x70..=0x73` latest RPM curve |
| `0x75` | `CLEAR` | **Destructive.** Wipes the 50-slot on-device launch ring |

---

## Inbound Notifications (Tagged by Byte `0`)

### `0xA0` — Attach / Detach + Live Battery ADC (`>= 10` bytes)

```text
Offset:   0      1      2      3          4          5..9+
        ┌──────┬──────┬──────┬──────────┬──────────┬───────┐
Byte:   │ 0xA0 │  ..  │  ..  │  state   │ bat_adc  │  ...  │
        └──────┴──────┴──────┴──────────┴──────────┴───────┘
```

- `(byte[3] & 0x0F) == 0x04`: Bey locked on launcher prongs (**attached**)
- `(byte[3] & 0x0F) == 0x00`: Bey released (**detached**)
- **Release edge** (launch event): previous `(state & 0x0F) == 0x04` → current `(state & 0x0F) == 0x00`
- `byte[4]`: 8-bit battery ADC at **`16 mV / LSB`** (valid `106..=212` = `1.70 V .. 3.39 V`)

### `0xB0..=0xB7` — 50-Slot Launch Ring Snapshot (`17` bytes each)

| Header | Payload Bytes `1..=16` |
|---|---|
| `0xB0` | Slots `1..=8` (`8 × u16_le`) |
| `0xB1` | Slots `9..=16` |
| `0xB2` | Slots `17..=24` |
| `0xB3` | Slots `25..=32` |
| `0xB4` | Slots `33..=40` |
| `0xB5` | Slots `41..=48` |
| `0xB6` | `[1..=2]` slot 49 · `[3..=4]` slot 50 · `[5..=6]` reserved · `[7..=8]` `max_sp` · `[9..=10]` `shoot_count` · `[11..=12]` `filled` (`<= 50`) |
| `0xB7` | `[16]` checksum = `(sum of bytes [1..=16] across 0xB0..=0xB6) & 0xFF` |

Slot `k` (`1 <= k <= min(filled, 50)`):
- `packet_header = ((k - 1) >> 3) + 0xB0`
- `offset = ((k - 1) & 7) * 2 + 1`

### `0x70..=0x73` — 32-Channel Launch Velocity Curve (`17` bytes each)

- Four consecutive packets (`0x70`, `0x71`, `0x72`, `0x73` = `DATA_END`), `8 × u16_le` channels per packet at offsets `1, 3, 5, ..., 15`.
- Each non-zero channel `nRefs` is the count of `8 µs` ticks for **one** rotation (`rpm = 7_500_000 / nRefs`, `dt_ms = nRefs / 125.0`).
- Zero channels denote unused tail slots and are skipped.
