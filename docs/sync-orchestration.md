# Sync Orchestration & Field Pitfalls

## 1. GATT-Direct Connection (No OS Bonding)

Never initiate OS-level BLE pairing/bonding with `BEYBLADE_TOOL01`. The Pass exposes an unauthenticated GATT surface; requesting bonding causes iOS/macOS and Android to display a pairing PIN dialog that cannot succeed.

## 2. Property-Flag Characteristic Binding

Never hardcode `characteristics[0] = write` and `characteristics[1] = notify`. Across units and OS BLE stacks, characteristics inside `55c40000-f8eb-11ec-b939-0242ac120002` can enumerate in either order. Always bind by GATT property flags:

- **Write**: `WRITE_WITHOUT_RESPONSE | WRITE` (prefer `WRITE_WITHOUT_RESPONSE` when supported; fall back to `WRITE_WITH_RESPONSE` so firmwares that disallow write-without-response don't drop commands silently).
- **Notify**: `NOTIFY | INDICATE`.

## 3. Two-Phase Pull State Machine

```text
Host                                      BEYBLADE_TOOL01
────                                      ───────────────
  │ ─── write 0x51 (GET_HEADER) ────────▶ │
  │ ◀── notify header reply ───────────── │
  │ ─── write 0x74 (GET_DATA) ──────────▶ │
  │ ◀── notify 0xB0..0xB6 (ring) ──────── │
  │ ◀── notify 0xB7 (checksum tail) ───── │
  │ ◀── notify 0x70..0x73 (RPM curve) ─── │
```

Writing `0x51` and `0x74` back-to-back without waiting for the header reply causes the Pass to drop `0x74`.

## 4. Completeness Gate & Diagnostic Checksum

- Always verify that every populated slot `1..=min(filled, 50)` has its backing packet present with full bytes before emitting a `PassSnapshot`. A mid-burst disconnect otherwise truncates history.
- Verify `0xB7[16] == (sum(bytes[1..17] for 0xB0..=0xB6) & 0xFF)`, but surface mismatch as a diagnostic flag (`checksum_matched`) instead of throwing away valid readings across minor firmware revisions.

## 5. Monotonic Hardware Ordinals Beyond 50 Slots

The Pass holds at most 50 launches in RAM, so `ring_index` saturates at `1..=50`. However, `shoot_count` in `0xB6[9..=10]` keeps incrementing across every shot. Computing:

```text
hardware_ordinal = shoot_count - filled + ring_index
```

produces a strictly monotonic per-device launch ID that lets `beypass-store` deduplicate repeated syncs indefinitely without losing a single launch after the ring wraps.
