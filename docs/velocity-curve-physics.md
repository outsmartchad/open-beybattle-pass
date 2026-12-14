# Launch Velocity Curve Physics (`0x70..=0x73`)

When the Pass streams `0x70..=0x73`, it reports up to **32 consecutive launcher rotations** from the most recent launch.

## Period, Not Speed

The single easiest mistake when reverse-engineering `0x70..=0x73` is treating each `u16_le` value directly as speed — doing so produces an upside-down curve that dips during peak ripcord pull and rises during spool spin-down.

Each channel value `nRefs` is actually a **period**: the number of **`8 µs`** hardware timer ticks elapsed during **one full rotation** of the launcher's optical interrupter wheel.

```text
period_s(i)  = nRefs(i) * 8e-6
dt_ms(i)     = period_s(i) * 1000        = nRefs(i) / 125.0
rpm(i)       = 60.0 / period_s(i)        = 7_500_000 / nRefs(i)
elapsed_ms(k)= sum_{i=0..=k} dt_ms(i)
```

### Example Verification

| `nRefs` (ticks) | `dt_ms` (`nRefs / 125.0`) | Cumulative `elapsed_ms` | Instantaneous RPM (`7_500_000 / nRefs`) |
|---:|---:|---:|---:|
| `1250` | `10.0 ms` | `10.0 ms` | `6,000 RPM` |
| `750` | `6.0 ms` | `16.0 ms` | `10,000 RPM` |
| `625` | `5.0 ms` | `21.0 ms` | `12,000 RPM` (peak) |
| `800` | `6.4 ms` | `27.4 ms` | `9,375 RPM` |
| `1000` | `8.0 ms` | `35.4 ms` | `7,500 RPM` |
| `1500` | `12.0 ms` | `47.4 ms` | `5,000 RPM` |

## Why the X-Axis Is Non-Uniform

Notice that sample 3 spans `5.0 ms` while sample 6 spans `12.0 ms`. Because the hardware records **one sample per physical rotation** rather than sampling on a fixed clock:
- Plotting `rpm[i]` against channel index `i` visually stretches the high-RPM peak and compresses the low-RPM tail.
- Plotting `rpm[i]` against cumulative `elapsed_ms[i]` (as `beypass-analysis::render_ascii_curve` does) restores true launch kinematics, making acceleration (`dRPM/dt`) and spool decay slopes physically accurate.

## Release-Edge Write Race (`+1.8 s` and `+4.3 s`)

The Pass fires `0xA0` (`0x_4 -> 0x_0`) the instant the Bey disconnects from the prongs, **while the internal launcher spool is still spinning down**. The Pass only commits the new `0x70..=0x73` profile after spin-down completes. An immediate pull on the release edge therefore frequently returns the *previous* launch's curve.

`beypass watch` follows the production pattern proven in `321GoShoot`: issue an immediate pull on release to grab the updated `shootCount` quickly, then schedule two follow-up pulls at **`+1.8 s`** and **`+4.3 s`** so the completed curve cleanly replaces any stale buffer.
