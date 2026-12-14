use std::path::PathBuf;
use std::process::ExitCode;
use std::time::Duration;

use beypass_analysis::{analyze_profile, render_ascii_curve, summarize_session};
use beypass_link::{
    scan_passes, BeybattleClient, BtleplugTransport, LiveEvent, PROFILE_REPULL_EARLY,
    PROFILE_REPULL_LATE,
};
use beypass_protocol::{decode_notification, AssembledEvent, PacketAssembler, DEVICE_NAME};
use beypass_store::PassStore;
use clap::{Parser, Subcommand};

#[derive(Parser)]
#[command(
    name = "beypass",
    version,
    about = "Open, cloud-free Rust CLI for the Takara Tomy Beybattle Pass (BX-09 / BEYBLADE_TOOL01)"
)]
struct Cli {
    /// Local SQLite archive path
    #[arg(long, global = true, default_value = "beypass.sqlite")]
    db: PathBuf,

    /// Emit machine-readable JSON where supported
    #[arg(long, global = true)]
    json: bool,

    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand)]
enum Commands {
    /// Passively scan for nearby Beybattle Passes (BEYBLADE_TOOL01)
    Scan {
        #[arg(long, default_value_t = 6)]
        timeout: u64,
    },
    /// Connect GATT-direct and read device shoot count, max SP, and battery telemetry
    Info {
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
    /// Pull the 50-slot launch ring and latest RPM velocity curve, saving locally to SQLite
    Sync {
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
    /// Stay connected, stream attach/detach telemetry, auto-capture every shot, and plot live RPM curves
    Watch {
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
    /// Inspect locally archived launches and consistency metrics (offline)
    History {
        #[arg(long, default_value_t = 25)]
        limit: usize,
    },
    /// Analyze launch kinematics and render an ASCII velocity curve from local SQLite (offline)
    Analyze {
        /// Specific profile row ID (defaults to the most recent captured velocity curve)
        #[arg(long)]
        id: Option<i64>,
    },
    /// Decode one or more raw hex notification frames offline (supports 0xA0, 0xB0..0xB7, 0x70..0x73)
    Decode {
        /// Raw hex packets (whitespace/colons ignored), e.g. a0000014c90000000000
        #[arg(required = true)]
        frames: Vec<String>,
    },
    /// Destructively clear the 50-slot launch ring buffer stored on the Pass (0x75 CLEAR)
    Clear {
        /// Required confirmation flag for destructive hardware erase
        #[arg(long)]
        yes: bool,
        #[arg(long, default_value_t = 10)]
        timeout: u64,
    },
}

#[tokio::main]
async fn main() -> ExitCode {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("warn")),
        )
        .with_writer(std::io::stderr)
        .init();

    let cli = Cli::parse();
    match run(cli).await {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("error: {msg}");
            ExitCode::FAILURE
        }
    }
}

async fn run(cli: Cli) -> Result<(), String> {
    match cli.command {
        Commands::Scan { timeout } => {
            let found = scan_passes(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            if cli.json {
                let rows: Vec<_> = found
                    .iter()
                    .map(|d| serde_json::json!({ "id": d.id, "name": d.name, "rssi": d.rssi }))
                    .collect();
                println!("{}", serde_json::to_string_pretty(&rows).unwrap());
                return Ok(());
            }
            if found.is_empty() {
                println!("No {DEVICE_NAME} devices found within {timeout}s.");
            } else {
                println!("Found {} Beybattle Pass device(s):", found.len());
                for d in found {
                    let rssi = d
                        .rssi
                        .map(|r| format!("{r} dBm"))
                        .unwrap_or_else(|| "n/a".into());
                    println!("  {}  id={}  rssi={}", d.name, d.id, rssi);
                }
            }
            Ok(())
        }

        Commands::Info { timeout } => {
            let transport = BtleplugTransport::connect(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            let mut client = BeybattleClient::new(transport);
            let dev_id = client.device_id();
            let out = client
                .sync_once(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            let _ = client.disconnect().await;

            if cli.json {
                let payload = serde_json::json!({
                    "device_id": dev_id,
                    "shoot_count": out.snapshot.shoot_count,
                    "max_sp": out.snapshot.max_sp,
                    "latest_sp": out.snapshot.latest_sp(),
                    "ring_filled": out.snapshot.launches.len(),
                    "checksum_matched": out.snapshot.checksum_matched,
                    "battery_percent": out.battery_percent,
                    "battery_mv": out.battery_mv,
                    "battery_source": out.battery_source,
                    "has_profile": out.profile.is_some(),
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }

            println!("Beybattle Pass ({DEVICE_NAME})");
            println!("  Device ID:   {dev_id}");
            println!("  Shoot Count: {}", out.snapshot.shoot_count);
            println!("  Max SP:      {}", out.snapshot.max_sp);
            println!("  Latest SP:   {}", out.snapshot.latest_sp());
            println!(
                "  Ring Slots:  {}/50 (checksum: {})",
                out.snapshot.launches.len(),
                if out.snapshot.checksum_matched {
                    "ok"
                } else {
                    "mismatch"
                }
            );
            if let Some(pct) = out.battery_percent {
                let mv = out
                    .battery_mv
                    .map(|m| format!(" ({m} mV)"))
                    .unwrap_or_default();
                let src = out.battery_source.unwrap_or("unknown");
                println!("  Battery:     {pct}%{mv} [{src}]");
            } else {
                println!("  Battery:     unavailable (attach a Bey to sample 0xA0 ADC)");
            }
            Ok(())
        }

        Commands::Sync { timeout } => {
            let transport = BtleplugTransport::connect(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            let mut client = BeybattleClient::new(transport);
            let dev_id = client.device_id();
            let out = client
                .sync_once(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            let _ = client.disconnect().await;

            let mut store = PassStore::open(&cli.db).map_err(|e| e.to_string())?;
            let ingest = store
                .ingest_snapshot(&dev_id, &out.snapshot)
                .map_err(|e| e.to_string())?;
            let profile_id = if let Some(ref prof) = out.profile {
                Some(
                    store
                        .save_profile(&dev_id, Some(u32::from(out.snapshot.shoot_count)), prof)
                        .map_err(|e| e.to_string())?,
                )
            } else {
                None
            };
            if let Some(pct) = out.battery_percent {
                let _ = store.save_battery(
                    &dev_id,
                    pct,
                    out.battery_mv,
                    out.battery_source.unwrap_or("unknown"),
                );
            }

            if cli.json {
                let payload = serde_json::json!({
                    "device_id": dev_id,
                    "db": cli.db,
                    "inserted": ingest.inserted,
                    "skipped_duplicates": ingest.skipped_duplicates,
                    "shoot_count": out.snapshot.shoot_count,
                    "max_sp": out.snapshot.max_sp,
                    "profile_id": profile_id,
                    "profile_metrics": out.profile.as_ref().and_then(analyze_profile),
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }

            println!(
                "Synced {} -> {} new launch(es), {} already archived (shootCount={}, maxSP={}).",
                dev_id,
                ingest.inserted,
                ingest.skipped_duplicates,
                out.snapshot.shoot_count,
                out.snapshot.max_sp
            );
            if let Some(ref prof) = out.profile {
                if let Some(m) = analyze_profile(prof) {
                    println!(
                        "Captured velocity curve #{}: peak {} RPM @ {:.1} ms ({} rotations, stability {:.0}%)\n",
                        profile_id.unwrap_or(0),
                        m.peak_rpm,
                        m.time_to_peak_ms,
                        m.sample_count,
                        m.stability_ratio * 100.0
                    );
                    print!("{}", render_ascii_curve(prof, 52, 10));
                }
            }
            Ok(())
        }

        Commands::Watch { timeout } => {
            let transport = BtleplugTransport::connect(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            let mut client = BeybattleClient::new(transport);
            let dev_id = client.device_id();
            let mut store = PassStore::open(&cli.db).map_err(|e| e.to_string())?;

            println!(
                "Connected to {DEVICE_NAME} ({dev_id}). Watching launches (Ctrl-C to stop)..."
            );
            client.start_pull().await.map_err(|e| e.to_string())?;

            let mut pending_repulls: Vec<tokio::time::Instant> = Vec::new();
            let mut last_shoot_count: Option<u32> = None;

            loop {
                let next_repull = pending_repulls.iter().copied().min();
                let sleep_fut = async {
                    match next_repull {
                        Some(at) => tokio::time::sleep_until(at).await,
                        None => std::future::pending::<()>().await,
                    }
                };

                tokio::select! {
                    _ = tokio::signal::ctrl_c() => {
                        println!("\nDisconnecting...");
                        let _ = client.disconnect().await;
                        break;
                    }
                    _ = sleep_fut => {
                        let now = tokio::time::Instant::now();
                        pending_repulls.retain(|&at| at > now);
                        let _ = client.start_pull().await;
                    }
                    step = client.poll_one() => {
                        match step {
                            Ok(Some(LiveEvent::AttachDetach { event, is_release_edge })) => {
                                let bat = event
                                    .battery_percent
                                    .map(|p| format!(" | battery {p}% ({} mV)", event.battery_mv.unwrap_or(0)))
                                    .unwrap_or_default();
                                if let Some(p) = event.battery_percent {
                                    let _ = store.save_battery(&dev_id, p, event.battery_mv, "a0_adc");
                                }
                                if is_release_edge {
                                    println!("[RELEASE] Bey launched! Pulling snapshot + delayed +1.8s / +4.3s curves{bat}");
                                    let _ = client.start_pull().await;
                                    let now = tokio::time::Instant::now();
                                    pending_repulls.clear();
                                    pending_repulls.push(now + PROFILE_REPULL_EARLY);
                                    pending_repulls.push(now + PROFILE_REPULL_LATE);
                                } else {
                                    let state = if event.is_attached { "ATTACHED" } else { "DETACHED" };
                                    println!("[{state}] raw=0x{:02X}{bat}", event.raw_state_byte);
                                }
                            }
                            Ok(Some(LiveEvent::Snapshot { snapshot, is_new_launch })) => {
                                last_shoot_count = Some(u32::from(snapshot.shoot_count));
                                let report = store.ingest_snapshot(&dev_id, &snapshot).map_err(|e| e.to_string())?;
                                if is_new_launch || report.inserted > 0 {
                                    println!(
                                        "[LAUNCH] #{} latest={} SP | max={} SP (+{} saved)",
                                        snapshot.shoot_count,
                                        snapshot.latest_sp(),
                                        snapshot.max_sp,
                                        report.inserted
                                    );
                                }
                            }
                            Ok(Some(LiveEvent::Profile(profile))) => {
                                let _ = store.save_profile(&dev_id, last_shoot_count, &profile);
                                if let Some(m) = analyze_profile(&profile) {
                                    println!(
                                        "[CURVE] peak={} RPM @ {:.1}ms | init={} | final={} | stability={:.0}%",
                                        m.peak_rpm,
                                        m.time_to_peak_ms,
                                        m.initial_rpm,
                                        m.final_rpm,
                                        m.stability_ratio * 100.0
                                    );
                                    print!("{}", render_ascii_curve(&profile, 52, 9));
                                }
                            }
                            Ok(Some(LiveEvent::Battery { percent, mv, source })) => {
                                let _ = store.save_battery(&dev_id, percent, mv, source);
                                println!("[BATTERY] {percent}% [{source}]");
                            }
                            Ok(None) => {}
                            Err(e) => {
                                println!("Link closed: {e}");
                                break;
                            }
                        }
                    }
                }
            }
            Ok(())
        }

        Commands::History { limit } => {
            let store = PassStore::open(&cli.db).map_err(|e| e.to_string())?;
            let launches = store.recent_launches(limit).map_err(|e| e.to_string())?;
            let all_sps = store.all_launch_sps().map_err(|e| e.to_string())?;
            let summary = summarize_session(&all_sps);

            if cli.json {
                let payload = serde_json::json!({
                    "summary": summary,
                    "launches": launches,
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }

            if launches.is_empty() {
                println!(
                    "No archived launches found in {}. Run `beypass sync` first.",
                    cli.db.display()
                );
                return Ok(());
            }

            if let Some(s) = summary {
                println!(
                    "Archive Summary ({} launches): min={} | mean={:.0} | median={:.0} | p90={} | max={} | consistency={:.1}%\n",
                    s.count, s.min_sp, s.mean_sp, s.median_sp, s.p90_sp, s.max_sp, s.consistency_pct
                );
            }
            println!("{:<10} {:<8} {:<10} DEVICE", "ORDINAL", "SLOT", "SP");
            for l in launches {
                println!(
                    "{:<10} {:<8} {:<10} {}",
                    format!("#{}", l.hardware_ordinal),
                    l.ring_index,
                    l.sp,
                    l.device_id
                );
            }
            Ok(())
        }

        Commands::Analyze { id } => {
            let store = PassStore::open(&cli.db).map_err(|e| e.to_string())?;
            let stored = match id {
                Some(row_id) => store.profile_by_id(row_id).map_err(|e| e.to_string())?,
                None => store.latest_profile().map_err(|e| e.to_string())?,
            };
            let Some(stored) = stored else {
                return Err(format!("no velocity curves stored in {}", cli.db.display()));
            };
            let metrics = analyze_profile(&stored.profile)
                .ok_or_else(|| "stored profile contains no valid samples".to_string())?;

            if cli.json {
                let payload = serde_json::json!({
                    "profile_id": stored.id,
                    "hardware_ordinal": stored.hardware_ordinal,
                    "metrics": metrics,
                    "points": stored.profile.points,
                });
                println!("{}", serde_json::to_string_pretty(&payload).unwrap());
                return Ok(());
            }

            println!(
                "Profile #{} (ordinal={}) — {} rotation samples over {:.1} ms",
                stored.id,
                stored
                    .hardware_ordinal
                    .map(|o| format!("#{o}"))
                    .unwrap_or_else(|| "n/a".into()),
                metrics.sample_count,
                metrics.total_duration_ms
            );
            println!(
                "  Initial: {} RPM | Peak: {} RPM @ {:.1} ms | Final: {} RPM | Mean: {:.0} RPM",
                metrics.initial_rpm,
                metrics.peak_rpm,
                metrics.time_to_peak_ms,
                metrics.final_rpm,
                metrics.mean_rpm
            );
            println!(
                "  Peak Accel: +{:.1} RPM/ms | Decay: -{:.1} RPM/ms | Stability: {:.1}%\n",
                metrics.peak_acceleration_rpm_per_ms,
                metrics.decay_rate_rpm_per_ms,
                metrics.stability_ratio * 100.0
            );
            print!("{}", render_ascii_curve(&stored.profile, 56, 11));
            Ok(())
        }

        Commands::Decode { frames } => {
            let mut asm = PacketAssembler::new();
            let mut decoded_events = Vec::new();

            for raw_hex in &frames {
                let cleaned: String = raw_hex.chars().filter(|c| c.is_ascii_hexdigit()).collect();
                let bytes =
                    hex::decode(&cleaned).map_err(|e| format!("invalid hex '{raw_hex}': {e}"))?;
                let pkt = decode_notification(&bytes)
                    .ok_or_else(|| format!("empty or invalid frame '{raw_hex}'"))?;

                if !cli.json {
                    println!(
                        "Frame 0x{:02X} ({} bytes): {:?}",
                        bytes[0],
                        bytes.len(),
                        pkt
                    );
                }

                if let Some(ev) = asm.feed(&bytes) {
                    decoded_events.push(ev);
                }
            }

            if cli.json {
                let out: Vec<_> = decoded_events
                    .iter()
                    .map(|ev| match ev {
                        AssembledEvent::AttachDetach {
                            event,
                            is_release_edge,
                        } => serde_json::json!({
                            "type": "attach_detach",
                            "is_release_edge": is_release_edge,
                            "event": event,
                        }),
                        AssembledEvent::Snapshot(s) => serde_json::json!({
                            "type": "snapshot",
                            "snapshot": s,
                        }),
                        AssembledEvent::Profile(p) => serde_json::json!({
                            "type": "profile",
                            "metrics": analyze_profile(p),
                            "profile": p,
                        }),
                        AssembledEvent::HeaderReply(raw) => serde_json::json!({
                            "type": "header_reply",
                            "hex": hex::encode(raw),
                        }),
                    })
                    .collect();
                println!("{}", serde_json::to_string_pretty(&out).unwrap());
                return Ok(());
            }

            for ev in decoded_events {
                match ev {
                    AssembledEvent::AttachDetach {
                        event,
                        is_release_edge,
                    } => {
                        println!(
                            "  -> {} (state=0x{:02X}, release_edge={}) | battery={:?}% ({:?} mV)",
                            if event.is_attached {
                                "ATTACHED"
                            } else {
                                "DETACHED"
                            },
                            event.raw_state_byte,
                            is_release_edge,
                            event.battery_percent,
                            event.battery_mv
                        );
                    }
                    AssembledEvent::Snapshot(s) => {
                        println!(
                            "  -> Snapshot: shootCount={}, maxSP={}, filled={}, latestSP={}, checksum_ok={}",
                            s.shoot_count,
                            s.max_sp,
                            s.launches.len(),
                            s.latest_sp(),
                            s.checksum_matched
                        );
                    }
                    AssembledEvent::Profile(p) => {
                        if let Some(m) = analyze_profile(&p) {
                            println!(
                                "  -> Velocity Curve: {} pts | peak {} RPM @ {:.1}ms | stability {:.1}%\n",
                                m.sample_count,
                                m.peak_rpm,
                                m.time_to_peak_ms,
                                m.stability_ratio * 100.0
                            );
                            print!("{}", render_ascii_curve(&p, 52, 9));
                        }
                    }
                    AssembledEvent::HeaderReply(raw) => {
                        println!("  -> Header reply: {}", hex::encode(raw));
                    }
                }
            }
            Ok(())
        }

        Commands::Clear { yes, timeout } => {
            if !yes {
                return Err(
                    "refusing to erase Pass launch memory without `--yes` (sends destructive 0x75 CLEAR)".into(),
                );
            }
            let transport = BtleplugTransport::connect(Duration::from_secs(timeout))
                .await
                .map_err(|e| e.to_string())?;
            let mut client = BeybattleClient::new(transport);
            client.clear_ring().await.map_err(|e| e.to_string())?;
            tokio::time::sleep(Duration::from_millis(350)).await;
            let _ = client.disconnect().await;
            println!("Cleared 50-slot launch ring on {DEVICE_NAME} (0x75 CLEAR).");
            Ok(())
        }
    }
}
