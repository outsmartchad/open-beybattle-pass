//! Pure-Rust packet decoder and protocol constants for the Takara Tomy Beybattle Pass (`BX-09`).
//!
//! Decoupled from Bluetooth I/O so every frame parser, checksum, RPM period equation, and battery
//! calibration curve can run offline, in tests, or on embedded/WASM targets.

pub mod codec;
pub mod constants;
pub mod types;

pub use codec::{
    battery_percent_from_mv, decode_notification, is_release_transition, parse_attach_detach,
    parse_profile, parse_snapshot, u16_le, AssembledEvent, HeaderBatteryProbe, PacketAssembler,
};
pub use constants::{
    header, Command, A0_BATTERY_ADC_MAX, A0_BATTERY_ADC_MIN, A0_BATTERY_MV_PER_LSB,
    BATTERY_CHARACTERISTIC_UUID, BATTERY_SERVICE_UUID, DEVICE_NAME, MAIN_SERVICE_UUID,
    MAX_RING_SLOTS, MAX_VALID_SP, PROFILE_RPM_NUMERATOR, PROFILE_TICKS_PER_MS,
};
pub use types::{
    AttachEvent, LaunchProfile, LaunchSlot, NotificationPacket, PassSnapshot, ProfilePoint,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    #[test]
    fn attach_detach_and_adc_battery_calibration() {
        let attached = [0xA0, 0x00, 0x00, 0x14, 0xC9, 0x00, 0x00, 0x00, 0x00, 0x00];
        let ev1 = parse_attach_detach(&attached).expect("valid 0xA0 packet");
        assert!(ev1.is_attached);
        assert_eq!(ev1.raw_battery_adc, 0xC9);
        assert_eq!(ev1.battery_mv, Some(3216));
        assert_eq!(ev1.battery_percent, Some(86));

        let released = [0xA0, 0x00, 0x00, 0x10, 0xC1, 0x00, 0x00, 0x00, 0x00, 0x00];
        let ev2 = parse_attach_detach(&released).expect("valid 0xA0 packet");
        assert!(!ev2.is_attached);
        assert_eq!(ev2.battery_mv, Some(3088));
        assert_eq!(ev2.battery_percent, Some(77));
        assert!(is_release_transition(
            Some(ev1.raw_state_byte),
            ev2.raw_state_byte
        ));
        assert!(!is_release_transition(
            Some(ev2.raw_state_byte),
            ev1.raw_state_byte
        ));
    }

    #[test]
    fn adc_out_of_envelope_yields_none() {
        let pkt = [0xA0, 0x00, 0x00, 0x04, 0x10, 0x00, 0x00, 0x00, 0x00, 0x00];
        let ev = parse_attach_detach(&pkt).unwrap();
        assert_eq!(ev.battery_mv, None);
        assert_eq!(ev.battery_percent, None);
    }

    #[test]
    fn velocity_profile_reciprocal_period_math() {
        fn make_pkt(hdr: u8, channels: &[u16]) -> Vec<u8> {
            let mut out = vec![0u8; 17];
            out[0] = hdr;
            for (i, &v) in channels.iter().take(8).enumerate() {
                let le = v.to_le_bytes();
                out[1 + i * 2] = le[0];
                out[2 + i * 2] = le[1];
            }
            out
        }

        let mut packets = BTreeMap::new();
        packets.insert(
            0x70,
            make_pkt(0x70, &[1250, 750, 625, 800, 1000, 1500, 0, 0]),
        );
        packets.insert(0x71, make_pkt(0x71, &[]));
        packets.insert(0x72, make_pkt(0x72, &[]));
        packets.insert(0x73, make_pkt(0x73, &[]));

        let profile = parse_profile(&packets).expect("complete profile");
        let rpms: Vec<u16> = profile.points.iter().map(|p| p.rpm).collect();
        assert_eq!(rpms, vec![6000, 10000, 12000, 9375, 7500, 5000]);
        assert_eq!(profile.initial_rpm(), 6000);
        assert_eq!(profile.peak_rpm(), 12000);
        assert_eq!(profile.final_rpm(), 5000);
        assert!((profile.points[0].elapsed_ms - 10.0).abs() < 1e-6);
        assert!((profile.points[1].elapsed_ms - 16.0).abs() < 1e-6);
        assert!((profile.points[2].elapsed_ms - 21.0).abs() < 1e-6);

        packets.remove(&0x73);
        assert!(parse_profile(&packets).is_none());
    }

    #[test]
    fn snapshot_ring_assembly_ordinals_and_completeness_gate() {
        let mut packets = BTreeMap::new();
        for h in 0xB0..=0xB6u8 {
            let mut buf = vec![0u8; 17];
            buf[0] = h;
            packets.insert(h, buf);
        }

        let expected_sps: [u16; 9] = [7800, 8150, 9200, 10450, 8800, 9950, 11200, 10100, 12350];
        for (idx, &sp) in expected_sps.iter().enumerate() {
            let k = idx + 1;
            let h = ((k - 1) >> 3) as u8 + 0xB0;
            let off = ((k - 1) & 7) * 2 + 1;
            let le = sp.to_le_bytes();
            let pkt = packets.get_mut(&h).unwrap();
            pkt[off] = le[0];
            pkt[off + 1] = le[1];
        }

        {
            let b6 = packets.get_mut(&0xB6).unwrap();
            b6[7..9].copy_from_slice(&12350u16.to_le_bytes());
            b6[9..11].copy_from_slice(&42u16.to_le_bytes());
            b6[11..13].copy_from_slice(&(expected_sps.len() as u16).to_le_bytes());
        }

        let sum: u32 = (0xB0..=0xB6u8)
            .flat_map(|h| packets[&h][1..17].iter().copied())
            .map(u32::from)
            .sum();
        let mut b7 = vec![0u8; 17];
        b7[0] = 0xB7;
        b7[16] = (sum & 0xFF) as u8;
        packets.insert(0xB7, b7);

        let snap = parse_snapshot(&packets).expect("valid snapshot");
        assert_eq!(snap.max_sp, 12350);
        assert_eq!(snap.shoot_count, 42);
        assert_eq!(snap.latest_sp(), 12350);
        assert!(snap.checksum_matched);
        let got_sps: Vec<u16> = snap.launches.iter().map(|l| l.sp).collect();
        assert_eq!(got_sps, expected_sps);

        // Verify hardware ordinal calculation: shoot_count 42 with 9 slots -> ordinals 34..=42
        let ordinals: Vec<u32> = snap.ordinal_launches().iter().map(|(o, _)| *o).collect();
        assert_eq!(ordinals, vec![34, 35, 36, 37, 38, 39, 40, 41, 42]);

        packets.remove(&0xB1);
        assert!(parse_snapshot(&packets).is_none());
    }

    #[test]
    fn header_battery_probe_adopts_unique_stable_offset() {
        let mut probe = HeaderBatteryProbe::new();
        let samples = [3120u16, 3115, 3110, 3118, 3105];
        let mut pct = None;
        for (i, mv) in samples.into_iter().enumerate() {
            let mut reply = [0u8; 10];
            reply[0] = 0x51;
            reply[3..5].copy_from_slice(&mv.to_le_bytes());
            pct = probe.ingest(&reply);
            if i < 4 {
                assert_eq!(pct, None);
            }
        }
        assert_eq!(probe.adopted_offset(), Some(3));
        assert_eq!(pct, Some(battery_percent_from_mv(3105)));
    }

    #[test]
    fn packet_assembler_tracks_release_edge_and_streams_profile() {
        let mut asm = PacketAssembler::new();
        let attached = [0xA0, 0, 0, 0x14, 0xC9, 0, 0, 0, 0, 0];
        let released = [0xA0, 0, 0, 0x10, 0xC9, 0, 0, 0, 0, 0];

        match asm.feed(&attached) {
            Some(AssembledEvent::AttachDetach {
                is_release_edge, ..
            }) => assert!(!is_release_edge),
            other => panic!("unexpected {other:?}"),
        }
        match asm.feed(&released) {
            Some(AssembledEvent::AttachDetach {
                is_release_edge, ..
            }) => assert!(is_release_edge),
            other => panic!("unexpected {other:?}"),
        }
    }
}
