# Architecture

`open-beybattle-pass` splits hardware reverse-engineering into four clean library layers plus a thin CLI binary, inspired by the layered design of [`open_oura`](https://github.com/Th0rgal/open_oura):

```text
                    ┌─────────────────────────┐
                    │       beypass-cli       │  clap UX, terminal plots, --json
                    └───────────┬─────────────┘
          ┌─────────────────────┼──────────────────────┐
          ▼                     ▼                      ▼
┌──────────────────┐  ┌──────────────────┐  ┌──────────────────┐
│   beypass-link   │  │ beypass-analysis │  │  beypass-store   │
│  Transport trait │  │  kinematics +    │  │  local SQLite    │
│  btleplug (opt.) │  │  ASCII plotter   │  │  ordinal dedup   │
└────────┬─────────┘  └────────┬─────────┘  └────────┬─────────┘
         └─────────────────────┼─────────────────────┘
                               ▼
                    ┌─────────────────────┐
                    │  beypass-protocol   │  pure-Rust codec, zero BLE deps
                    │  0xA0 · B0..B7 · 70 │  PacketAssembler, HeaderBatteryProbe
                    └─────────────────────┘
```

## Design Boundaries

1. **Zero Bluetooth inside `beypass-protocol`**: Every byte offset, checksum, period-to-RPM equation, and battery ADC conversion takes `&[u8]` and returns plain structs. You can embed it in WASM, FFI, or fuzz harnesses with zero OS dependencies.
2. **Transport-generic state machine in `beypass-link`**: `BeybattleClient<T: Transport>` owns the two-phase pull (`0x51 -> reply -> 0x74`) and battery fallback cascade without knowing about `btleplug`. Disable `default-features` (`--no-default-features`) to compile `beypass-link` headless and plug in CoreBluetooth or Android GATT directly.
3. **Offline-first persistence in `beypass-store`**: Every launch is keyed by `(device_id, hardware_ordinal)` where `hardware_ordinal = shoot_count - filled + ring_index`, so re-syncing the 50-slot ring is always idempotent.
4. **Native mobile parity**: For production Swift (iOS/macOS) and Kotlin (Android) apps, [`beypass-ble-sdk`](https://github.com/outsmartchad/beypass-ble-sdk) mirrors the exact same protocol rules and test vectors natively.
