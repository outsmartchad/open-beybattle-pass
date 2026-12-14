# Rust Workspace (`crates/`)

| Crate | Purpose | Hardware / OS Required? |
|---|---|---|
| `beypass-protocol` | Pure-Rust packet codecs (`0xA0`, `0xB0..=0xB7`, `0x70..=0x73`), GATT UUID constants, `PacketAssembler`, and `HeaderBatteryProbe`. | No |
| `beypass-analysis` | Launch kinematics (`ProfileMetrics`), session consistency statistics (`SessionSummary`), and non-uniform ASCII/Unicode RPM curve plotter. | No |
| `beypass-link` | Transport-generic async state machine (`BeybattleClient<T: Transport>`) + optional `btleplug` BLE backend (`default = ["ble"]`) supporting macOS, Linux, and Windows. | Optional (`--no-default-features` compiles headless) |
| `beypass-store` | Cloud-free local SQLite archive (`rusqlite` bundled) deduplicated by `(device_id, hardware_ordinal)`. | No |
| `beypass-cli` | `beypass` command-line tool wiring all four library crates together. | Only for live BLE commands |

## CLI Command Reference

| Command | Mode | Description |
|---|---|---|
| `beypass scan [--timeout 6]` | BLE (passive) | List advertising `BEYBLADE_TOOL01` peripherals with RSSI. |
| `beypass info [--json]` | BLE (read-only) | Connect GATT-direct and print shoot count, max SP, ring fill, checksum status, and battery. |
| `beypass sync [--db beypass.sqlite] [--json]` | BLE (read-only) | Pull 50-slot ring + latest RPM velocity curve and archive locally. |
| `beypass watch [--db beypass.sqlite]` | BLE (read-only) | Stay connected, detect release edges, schedule `+1.8s` & `+4.3s` curve re-pulls, archive every shot, and render live ASCII RPM curves. |
| `beypass history [--limit 25] [--json]` | Offline | Inspect archived launches and session consistency statistics from SQLite. |
| `beypass analyze [--id N] [--json]` | Offline | Compute kinematic metrics and plot a stored velocity curve from SQLite. |
| `beypass decode <hex...> [--json]` | Offline | Decode individual hex frames or multi-packet bursts (`0xA0`, `0xB0..0xB7`, `0x70..0x73`). |
| `beypass clear --yes` | BLE (**destructive**) | Send `0x75 CLEAR` to erase the Pass's 50-slot launch ring. |

## Development

```bash
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
cargo check -p beypass-link --no-default-features
```
