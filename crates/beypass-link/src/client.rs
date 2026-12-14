use std::time::Duration;

use beypass_protocol::{
    AssembledEvent, AttachEvent, Command, HeaderBatteryProbe, LaunchProfile, PacketAssembler,
    PassSnapshot,
};
use tracing::{debug, trace};

use crate::error::LinkError;
use crate::transport::Transport;

/// Result of one two-phase pull (`0x51 GET_HEADER` -> header reply -> `0x74 GET_DATA`).
#[derive(Debug, Clone)]
pub struct SyncOutcome {
    pub snapshot: PassSnapshot,
    pub profile: Option<LaunchProfile>,
    pub battery_percent: Option<u8>,
    pub battery_mv: Option<u16>,
    pub battery_source: Option<&'static str>,
}

/// High-level live event streamed while watching a connected Beybattle Pass.
#[derive(Debug, Clone)]
pub enum LiveEvent {
    AttachDetach {
        event: AttachEvent,
        is_release_edge: bool,
    },
    Snapshot {
        snapshot: PassSnapshot,
        is_new_launch: bool,
    },
    Profile(LaunchProfile),
    Battery {
        percent: u8,
        mv: Option<u16>,
        source: &'static str,
    },
}

/// Delayed re-pull intervals after a `0xA0` release edge (`+1.8s` and `+4.3s`).
///
/// The Pass writes the `0x70..=0x73` launch velocity curve after the launcher spool winds down,
/// so an immediate release-edge pull frequently returns the *previous* launch's curve.
pub const PROFILE_REPULL_EARLY: Duration = Duration::from_millis(1800);
pub const PROFILE_REPULL_LATE: Duration = Duration::from_millis(4300);

/// Protocol-level client operating over any [`Transport`].
pub struct BeybattleClient<T: Transport> {
    transport: T,
    assembler: PacketAssembler,
    battery_probe: HeaderBatteryProbe,
    awaiting_header: bool,
    last_shoot_count: Option<u16>,
    battery_percent: Option<u8>,
    battery_mv: Option<u16>,
    battery_source: Option<&'static str>,
}

impl<T: Transport> BeybattleClient<T> {
    pub fn new(transport: T) -> Self {
        Self {
            transport,
            assembler: PacketAssembler::new(),
            battery_probe: HeaderBatteryProbe::new(),
            awaiting_header: false,
            last_shoot_count: None,
            battery_percent: None,
            battery_mv: None,
            battery_source: None,
        }
    }

    pub fn device_id(&self) -> String {
        self.transport.device_id()
    }

    pub fn transport(&self) -> &T {
        &self.transport
    }

    /// Initiate a non-blocking two-phase pull (`0x51 GET_HEADER`; `0x74 GET_DATA` fires on reply).
    pub async fn start_pull(&mut self) -> Result<(), LinkError> {
        self.assembler.clear_buffers();
        self.awaiting_header = true;
        debug!("TX 0x51 GET_HEADER");
        self.transport.write_command(Command::GetHeader).await
    }

    /// Perform one complete two-phase sync and wait for the snapshot (plus trailing velocity profile).
    pub async fn sync_once(&mut self, timeout: Duration) -> Result<SyncOutcome, LinkError> {
        if self.battery_percent.is_none() {
            if let Ok(Some(pct)) = self.transport.read_battery_level().await {
                self.battery_percent = Some(pct.min(100));
                self.battery_source = Some("gatt_2a19");
            }
        }

        self.start_pull().await?;

        let deadline = tokio::time::Instant::now() + timeout;
        let mut snapshot: Option<PassSnapshot> = None;
        let mut profile: Option<LaunchProfile> = None;

        loop {
            // Once the snapshot arrives, allow a brief grace window for trailing 0x70..=0x73 packets.
            let wait_until = if snapshot.is_some() {
                (tokio::time::Instant::now() + Duration::from_millis(450)).min(deadline)
            } else {
                deadline
            };

            let now = tokio::time::Instant::now();
            if now >= wait_until {
                break;
            }

            let step = tokio::time::timeout(wait_until - now, self.poll_one()).await;
            match step {
                Ok(Ok(Some(ev))) => match ev {
                    LiveEvent::Snapshot { snapshot: s, .. } => {
                        snapshot = Some(s);
                        if profile.is_some() {
                            break;
                        }
                    }
                    LiveEvent::Profile(p) => {
                        profile = Some(p);
                        if snapshot.is_some() {
                            break;
                        }
                    }
                    LiveEvent::AttachDetach { .. } | LiveEvent::Battery { .. } => {}
                },
                Ok(Ok(None)) => {}
                Ok(Err(LinkError::StreamClosed)) => {
                    if snapshot.is_some() {
                        break;
                    }
                    return Err(LinkError::StreamClosed);
                }
                Ok(Err(e)) => return Err(e),
                Err(_) => break,
            }
        }

        let snapshot = snapshot.ok_or(LinkError::Timeout(timeout))?;
        Ok(SyncOutcome {
            snapshot,
            profile,
            battery_percent: self.battery_percent,
            battery_mv: self.battery_mv,
            battery_source: self.battery_source,
        })
    }

    /// Wait for the next notification frame and advance the protocol state machine.
    pub async fn poll_one(&mut self) -> Result<Option<LiveEvent>, LinkError> {
        let raw = match self.transport.next_notification().await? {
            Some(bytes) => bytes,
            None => return Err(LinkError::StreamClosed),
        };
        trace!("RX {} bytes: {}", raw.len(), hex::encode(&raw));

        let assembled = match self.assembler.feed(&raw) {
            Some(ev) => ev,
            None => return Ok(None),
        };

        match assembled {
            AssembledEvent::HeaderReply(bytes) => {
                if self.awaiting_header {
                    self.awaiting_header = false;
                    if self.battery_percent.is_none() {
                        if let Some(pct) = self.battery_probe.ingest(&bytes) {
                            self.battery_percent = Some(pct);
                            self.battery_source = Some("header_probe");
                        }
                    }
                    debug!("RX header reply -> TX 0x74 GET_DATA");
                    self.transport.write_command(Command::GetData).await?;
                }
                Ok(None)
            }
            AssembledEvent::AttachDetach {
                event,
                is_release_edge,
            } => {
                if let Some(pct) = event.battery_percent {
                    self.battery_percent = Some(pct);
                    self.battery_mv = event.battery_mv;
                    self.battery_source = Some("a0_adc");
                }
                Ok(Some(LiveEvent::AttachDetach {
                    event,
                    is_release_edge,
                }))
            }
            AssembledEvent::Snapshot(snap) => {
                let is_new_launch = match self.last_shoot_count {
                    Some(prev) => snap.shoot_count > prev,
                    None => false,
                };
                self.last_shoot_count = Some(snap.shoot_count);
                Ok(Some(LiveEvent::Snapshot {
                    snapshot: snap,
                    is_new_launch,
                }))
            }
            AssembledEvent::Profile(profile) => Ok(Some(LiveEvent::Profile(profile))),
        }
    }

    /// Destructively clear the 50-slot launch ring stored on the Pass (`0x75 CLEAR`).
    pub async fn clear_ring(&mut self) -> Result<(), LinkError> {
        debug!("TX 0x75 CLEAR");
        self.transport.write_command(Command::Clear).await
    }

    /// Disconnect the underlying transport.
    pub async fn disconnect(mut self) -> Result<(), LinkError> {
        self.transport.disconnect().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;
    use std::sync::{Arc, Mutex};

    struct FakeTransport {
        sent: Arc<Mutex<Vec<Command>>>,
        rx: VecDeque<Vec<u8>>,
        battery: Option<u8>,
    }

    impl FakeTransport {
        fn with_full_sync_burst() -> (Self, Arc<Mutex<Vec<Command>>>) {
            let sent = Arc::new(Mutex::new(Vec::new()));
            let mut rx = VecDeque::new();

            // 1. Header reply after 0x51
            rx.push_back(vec![0x51, 0x01, 0x02, 0x03, 0x04]);

            // 2. Ring packets 0xB0..=0xB6 with 2 launches (8500, 11200)
            let mut b0 = vec![0u8; 17];
            b0[0] = 0xB0;
            b0[1..3].copy_from_slice(&8500u16.to_le_bytes());
            b0[3..5].copy_from_slice(&11200u16.to_le_bytes());
            rx.push_back(b0.clone());

            let mut all_b = vec![b0];
            for h in 0xB1..=0xB5u8 {
                let mut pkt = vec![0u8; 17];
                pkt[0] = h;
                all_b.push(pkt.clone());
                rx.push_back(pkt);
            }
            let mut b6 = vec![0u8; 17];
            b6[0] = 0xB6;
            b6[7..9].copy_from_slice(&11200u16.to_le_bytes());
            b6[9..11].copy_from_slice(&12u16.to_le_bytes());
            b6[11..13].copy_from_slice(&2u16.to_le_bytes());
            all_b.push(b6.clone());
            rx.push_back(b6);

            let sum: u32 = all_b
                .iter()
                .flat_map(|p| &p[1..17])
                .map(|&b| u32::from(b))
                .sum();
            let mut b7 = vec![0u8; 17];
            b7[0] = 0xB7;
            b7[16] = (sum & 0xFF) as u8;
            rx.push_back(b7);

            // 3. Velocity curve 0x70..=0x73
            let mut p70 = vec![0u8; 17];
            p70[0] = 0x70;
            for (i, v) in [1250u16, 750, 625, 900].into_iter().enumerate() {
                p70[1 + i * 2..3 + i * 2].copy_from_slice(&v.to_le_bytes());
            }
            rx.push_back(p70);
            for h in 0x71..=0x73u8 {
                let mut pkt = vec![0u8; 17];
                pkt[0] = h;
                rx.push_back(pkt);
            }

            (
                Self {
                    sent: Arc::clone(&sent),
                    rx,
                    battery: Some(84),
                },
                sent,
            )
        }
    }

    #[async_trait::async_trait]
    impl Transport for FakeTransport {
        fn device_id(&self) -> String {
            "mock-pass-01".to_string()
        }

        async fn write_command(&self, cmd: Command) -> Result<(), LinkError> {
            self.sent.lock().unwrap().push(cmd);
            Ok(())
        }

        async fn next_notification(&mut self) -> Result<Option<Vec<u8>>, LinkError> {
            Ok(self.rx.pop_front())
        }

        async fn read_battery_level(&self) -> Result<Option<u8>, LinkError> {
            Ok(self.battery)
        }

        async fn disconnect(&mut self) -> Result<(), LinkError> {
            Ok(())
        }
    }

    #[tokio::test]
    async fn two_phase_sync_decodes_snapshot_and_profile() {
        let (transport, sent) = FakeTransport::with_full_sync_burst();
        let mut client = BeybattleClient::new(transport);

        let out = client
            .sync_once(Duration::from_secs(2))
            .await
            .expect("sync ok");
        assert_eq!(out.snapshot.shoot_count, 12);
        assert_eq!(out.snapshot.max_sp, 11200);
        assert_eq!(out.snapshot.launches.len(), 2);
        assert!(out.snapshot.checksum_matched);
        assert_eq!(out.battery_percent, Some(84));

        let prof = out.profile.expect("profile decoded");
        assert_eq!(prof.peak_rpm(), 12000);
        assert_eq!(prof.points.len(), 4);

        let cmds = sent.lock().unwrap().clone();
        assert_eq!(cmds, vec![Command::GetHeader, Command::GetData]);
    }
}
