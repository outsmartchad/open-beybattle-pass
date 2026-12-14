# open-beybattle-pass

Reverse-engineering the **Takara Tomy Beybattle Pass** (`BX-09`, advertised as `BEYBLADE_TOOL01`) BLE protocol — plus reusable **Rust** libraries and a small, independent, **cloud-free** CLI that reads your launches, RPM velocity curves, and battery telemetry straight from the hardware.

Looking for native **Swift (iOS / macOS CoreBluetooth)** or **Kotlin (Android `BluetoothGatt`)** mobile SDKs? See our companion repo **[`beypass-ble-sdk`](https://github.com/outsmartchad/beypass-ble-sdk)**.

Tested live on retail Takara Tomy `BX-09` Beybattle Pass hardware across tens of thousands of real launches in **[321GoShoot](https://outsmartchad.com/writing/2026-12-14-architecture-for-thirty-thousand-players)**.

---

## What you can recover (cloud-free)

Straight from the Beybattle Pass over Bluetooth Low Energy, with **no official app, no account, and no OS pairing/bonding**:

- **Live attach / detach events** (`0xA0`) with release-edge detection the instant a Bey leaves the launcher prongs
- **Live 2×AAA battery voltage & percentage** from the undocumented `0xA0` byte-4 ADC (`16 mV / LSB`) even on retail firmware that omits Bluetooth SIG Battery Service `0x180F` / `0x2A19`
- **Full 50-slot Shoot Power ring buffer** (`0xB0..=0xB7`), all-time `shootCount`, `maxSP`, and monotonic hardware ordinals (`shootCount - filled + index`) for lossless offline archiving
- **32-channel launch velocity curve** (`0x70..=0x73`) decoded from raw `8 µs` optical rotation periods into true instantaneous RPM (`7_500_000 / nRefs`) over non-uniform elapsed milliseconds, plus acceleration, decay, stability metrics, and terminal ASCII curve plots

> **Disclaimer:** Independent clean-room reverse-engineering project for hardware interoperability and personal telemetry analysis. Not affiliated with or endorsed by Takara Tomy, Hasbro, or ADK Emotions.

---

## Repository map

- **`crates/`**: five focused Rust crates separated by concern (`beypass-protocol`, `beypass-analysis`, `beypass-link`, `beypass-store`, `beypass-cli`). Start here: [`crates/README.md`](crates/README.md) and [`docs/architecture.md`](docs/architecture.md).
- **`docs/`**: complete byte-level reverse-engineering documentation (index below).
- **`captures/`**: local-only, gitignored directory for raw BLE packet dumps.

---

## Quick start (Rust CLI)

```bash
cargo build --release

# Scan nearby Beybattle Passes (BEYBLADE_TOOL01)
./target/release/beypass scan

# Read shoot count, max SP, and battery telemetry
./target/release/beypass info

# Pull the 50-slot ring + latest RPM velocity curve into local SQLite
./target/release/beypass sync

# Stay connected, capture every launch, and plot live RPM curves in your terminal
./target/release/beypass watch

# Inspect archived launches & consistency stats offline
./target/release/beypass history
./target/release/beypass analyze

# Decode raw hex notification captures offline (supports 0xA0, 0xB0..0xB7, 0x70..0x73)
./target/release/beypass decode a0000014c90000000000
```

Example terminal velocity-curve output from `beypass decode` / `beypass watch`:

```text
  -> Velocity Curve: 6 pts | peak 12000 RPM @ 21.0ms | stability 69.3%

 12000 │               ★··
       │            ···   ···
       │        ●···         ···
       │       ·                ●·····
  8500 │     ··                       ·····
       │    ·                              ●·····
       │  ··                                     ·····
       │●·                                            ·····
  5000 │                                                   ●
       └────────────────────────────────────────────────────
        10ms                       47ms (peak ★ 12000 RPM)
```

Destructive hardware commands (`clear`, which sends `0x75 CLEAR` to wipe the 50-slot on-device ring) are gated behind `--yes`. On macOS, grant Bluetooth permission to your terminal app.

---

## Documentation

- [`docs/protocol-cheatsheet.md`](docs/protocol-cheatsheet.md): complete GATT UUIDs, single-byte command table (`0x51`, `0x74`, `0x75`), and byte maps for `0xA0`, `0xB0..=0xB7`, and `0x70..=0x73`.
- [`docs/sync-orchestration.md`](docs/sync-orchestration.md): why OS bonding breaks, property-flag characteristic binding, the two-phase pull state machine, delayed `+1.8s` / `+4.3s` curve re-pulls, and hardware-ordinal deduplication.
- [`docs/velocity-curve-physics.md`](docs/velocity-curve-physics.md): reciprocal `8 µs` optical period math (`rpm = 7_500_000 / nRefs`), why the X-axis is non-uniform, and kinematic metrics.
- [`docs/battery-calibration.md`](docs/battery-calibration.md): three-tier battery recovery (`0x2A19` → `0xA0[4]` `16 mV/LSB` ADC two-point calibration → 5-hit `GET_HEADER` voltage probe).
- [`docs/architecture.md`](docs/architecture.md): how the five Rust crates separate pure protocol decoding, kinematics, transport-generic BLE, SQLite storage, and CLI UX.

---

## Ecosystem & Companion Repositories

- **[`beypass-ble-sdk`](https://github.com/outsmartchad/beypass-ble-sdk)** — Native **Swift** (CoreBluetooth + `beypass-probe` CLI) and **Kotlin** (pure JVM parser + Android `BluetoothGatt` client) mobile SDKs for iOS & Android apps.
- **[`beyblade-x-open-dataset`](https://github.com/outsmartchad/beyblade-x-open-dataset)** — Open, CC0-licensed, JSON-Schema-validated Beyblade X dataset (345 `BX / UX / CX` releases & 1,350 parts in 5 languages).
- **[`swift-kotlin-wire`](https://github.com/outsmartchad/swift-kotlin-wire)** — Single-source Swift ↔ Kotlin ↔ TypeScript wire-contract codegen & compile-time 7-language `L.swift` / `strings.xml` localization toolkit.
- **Engineering deep-dive** — [Architecture for Thirty Thousand Players](https://outsmartchad.com/writing/2026-12-14-architecture-for-thirty-thousand-players).

## Safety

- Default commands (`scan`, `info`, `sync`, `watch`, `history`, `analyze`, `decode`) are **strictly read-only** with respect to Pass launch memory.
- `clear` (`0x75`) erases on-device launch memory and requires `--yes`.
- Raw captures under `captures/` and local SQLite files (`*.sqlite`) are gitignored by default.

## License

MIT — see [LICENSE](LICENSE).
