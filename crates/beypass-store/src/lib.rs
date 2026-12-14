//! Cloud-free local SQLite storage for Takara Tomy Beybattle Pass launches,
//! velocity curves, and battery telemetry.
//!
//! Uses monotonic hardware ordinals (`shoot_count - filled + ring_index`) as a composite
//! unique key per device so repeated syncs never create duplicate rows — even after the
//! 50-slot hardware ring wraps around.

use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

use beypass_protocol::{LaunchProfile, PassSnapshot};
use rusqlite::{params, Connection, OptionalExtension};
use serde::{Deserialize, Serialize};
use thiserror::Error;

#[derive(Debug, Error)]
pub enum StoreError {
    #[error("sqlite error: {0}")]
    Sqlite(#[from] rusqlite::Error),
    #[error("json serialization error: {0}")]
    Json(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredLaunch {
    pub id: i64,
    pub device_id: String,
    pub hardware_ordinal: u32,
    pub ring_index: u16,
    pub sp: u16,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredProfile {
    pub id: i64,
    pub device_id: String,
    pub hardware_ordinal: Option<u32>,
    pub peak_rpm: u16,
    pub initial_rpm: u16,
    pub final_rpm: u16,
    pub duration_ms: f64,
    pub profile: LaunchProfile,
    pub recorded_at_ms: i64,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub struct IngestReport {
    pub inserted: usize,
    pub skipped_duplicates: usize,
}

pub struct PassStore {
    conn: Connection,
}

fn now_epoch_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

impl PassStore {
    pub fn open(path: impl AsRef<Path>) -> Result<Self, StoreError> {
        if let Some(parent) = path.as_ref().parent() {
            if !parent.as_os_str().is_empty() {
                let _ = std::fs::create_dir_all(parent);
            }
        }
        let conn = Connection::open(path)?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    pub fn open_in_memory() -> Result<Self, StoreError> {
        let conn = Connection::open_in_memory()?;
        let store = Self { conn };
        store.migrate()?;
        Ok(store)
    }

    fn migrate(&self) -> Result<(), StoreError> {
        self.conn.execute_batch(
            "
            PRAGMA journal_mode = WAL;
            CREATE TABLE IF NOT EXISTS launches (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                device_id        TEXT NOT NULL,
                hardware_ordinal INTEGER NOT NULL,
                ring_index       INTEGER NOT NULL,
                sp               INTEGER NOT NULL,
                recorded_at_ms   INTEGER NOT NULL,
                UNIQUE(device_id, hardware_ordinal)
            );
            CREATE TABLE IF NOT EXISTS profiles (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                device_id        TEXT NOT NULL,
                hardware_ordinal INTEGER,
                peak_rpm         INTEGER NOT NULL,
                initial_rpm      INTEGER NOT NULL,
                final_rpm        INTEGER NOT NULL,
                duration_ms      REAL NOT NULL,
                points_json      TEXT NOT NULL,
                recorded_at_ms   INTEGER NOT NULL
            );
            CREATE TABLE IF NOT EXISTS battery_readings (
                id               INTEGER PRIMARY KEY AUTOINCREMENT,
                device_id        TEXT NOT NULL,
                percent          INTEGER NOT NULL,
                mv               INTEGER,
                source           TEXT NOT NULL,
                recorded_at_ms   INTEGER NOT NULL
            );
            ",
        )?;
        Ok(())
    }

    /// Persist all launches from a [`PassSnapshot`], deduplicating by `(device_id, hardware_ordinal)`.
    pub fn ingest_snapshot(
        &mut self,
        device_id: &str,
        snapshot: &PassSnapshot,
    ) -> Result<IngestReport, StoreError> {
        let ts = now_epoch_ms();
        let tx = self.conn.transaction()?;
        let mut inserted = 0usize;
        let mut skipped = 0usize;

        for (ordinal, slot) in snapshot.ordinal_launches() {
            let rows = tx.execute(
                "INSERT OR IGNORE INTO launches (device_id, hardware_ordinal, ring_index, sp, recorded_at_ms)
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![device_id, ordinal, slot.index, slot.sp, ts],
            )?;
            if rows > 0 {
                inserted += 1;
            } else {
                skipped += 1;
            }
        }
        tx.commit()?;
        Ok(IngestReport {
            inserted,
            skipped_duplicates: skipped,
        })
    }

    pub fn save_profile(
        &self,
        device_id: &str,
        hardware_ordinal: Option<u32>,
        profile: &LaunchProfile,
    ) -> Result<i64, StoreError> {
        let json = serde_json::to_string(&profile.points)?;
        self.conn.execute(
            "INSERT INTO profiles (device_id, hardware_ordinal, peak_rpm, initial_rpm, final_rpm, duration_ms, points_json, recorded_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                device_id,
                hardware_ordinal,
                profile.peak_rpm(),
                profile.initial_rpm(),
                profile.final_rpm(),
                profile.total_duration_ms(),
                json,
                now_epoch_ms(),
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    pub fn save_battery(
        &self,
        device_id: &str,
        percent: u8,
        mv: Option<u16>,
        source: &str,
    ) -> Result<(), StoreError> {
        self.conn.execute(
            "INSERT INTO battery_readings (device_id, percent, mv, source, recorded_at_ms)
             VALUES (?1, ?2, ?3, ?4, ?5)",
            params![device_id, percent, mv, source, now_epoch_ms()],
        )?;
        Ok(())
    }

    pub fn recent_launches(&self, limit: usize) -> Result<Vec<StoredLaunch>, StoreError> {
        let mut stmt = self.conn.prepare(
            "SELECT id, device_id, hardware_ordinal, ring_index, sp, recorded_at_ms
             FROM launches
             ORDER BY hardware_ordinal DESC, id DESC
             LIMIT ?1",
        )?;
        let rows = stmt.query_map(params![limit as i64], |r| {
            Ok(StoredLaunch {
                id: r.get(0)?,
                device_id: r.get(1)?,
                hardware_ordinal: r.get(2)?,
                ring_index: r.get(3)?,
                sp: r.get(4)?,
                recorded_at_ms: r.get(5)?,
            })
        })?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn all_launch_sps(&self) -> Result<Vec<u16>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT sp FROM launches ORDER BY id ASC")?;
        let rows = stmt.query_map([], |r| r.get::<_, u16>(0))?;
        rows.collect::<Result<Vec<_>, _>>().map_err(Into::into)
    }

    pub fn latest_profile(&self) -> Result<Option<StoredProfile>, StoreError> {
        self.query_profile(
            "SELECT id, device_id, hardware_ordinal, peak_rpm, initial_rpm, final_rpm, duration_ms, points_json, recorded_at_ms
             FROM profiles ORDER BY id DESC LIMIT 1",
            [],
        )
    }

    pub fn profile_by_id(&self, id: i64) -> Result<Option<StoredProfile>, StoreError> {
        self.query_profile(
            "SELECT id, device_id, hardware_ordinal, peak_rpm, initial_rpm, final_rpm, duration_ms, points_json, recorded_at_ms
             FROM profiles WHERE id = ?1",
            params![id],
        )
    }

    fn query_profile(
        &self,
        sql: &str,
        params: impl rusqlite::Params,
    ) -> Result<Option<StoredProfile>, StoreError> {
        let row = self
            .conn
            .query_row(sql, params, |r| {
                Ok((
                    r.get::<_, i64>(0)?,
                    r.get::<_, String>(1)?,
                    r.get::<_, Option<u32>>(2)?,
                    r.get::<_, u16>(3)?,
                    r.get::<_, u16>(4)?,
                    r.get::<_, u16>(5)?,
                    r.get::<_, f64>(6)?,
                    r.get::<_, String>(7)?,
                    r.get::<_, i64>(8)?,
                ))
            })
            .optional()?;

        match row {
            Some((id, device_id, ord, peak, init, fin, dur, json, ts)) => {
                let points = serde_json::from_str(&json)?;
                Ok(Some(StoredProfile {
                    id,
                    device_id,
                    hardware_ordinal: ord,
                    peak_rpm: peak,
                    initial_rpm: init,
                    final_rpm: fin,
                    duration_ms: dur,
                    profile: LaunchProfile { points },
                    recorded_at_ms: ts,
                }))
            }
            None => Ok(None),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use beypass_protocol::{LaunchSlot, ProfilePoint};

    #[test]
    fn snapshot_dedup_by_hardware_ordinal_and_profile_roundtrip() {
        let mut store = PassStore::open_in_memory().unwrap();
        let snap1 = PassSnapshot {
            max_sp: 11200,
            shoot_count: 102,
            launches: vec![
                LaunchSlot { index: 1, sp: 9100 },
                LaunchSlot {
                    index: 2,
                    sp: 11200,
                },
            ],
            checksum_matched: true,
        };

        let r1 = store.ingest_snapshot("pass-1", &snap1).unwrap();
        assert_eq!(r1.inserted, 2);
        assert_eq!(r1.skipped_duplicates, 0);

        // Re-syncing identical snapshot skips both rows
        let r2 = store.ingest_snapshot("pass-1", &snap1).unwrap();
        assert_eq!(r2.inserted, 0);
        assert_eq!(r2.skipped_duplicates, 2);

        // One new shot arrives (shoot_count 103)
        let snap2 = PassSnapshot {
            max_sp: 12000,
            shoot_count: 103,
            launches: vec![
                LaunchSlot { index: 1, sp: 9100 },
                LaunchSlot {
                    index: 2,
                    sp: 11200,
                },
                LaunchSlot {
                    index: 3,
                    sp: 12000,
                },
            ],
            checksum_matched: true,
        };
        let r3 = store.ingest_snapshot("pass-1", &snap2).unwrap();
        assert_eq!(r3.inserted, 1);
        assert_eq!(r3.skipped_duplicates, 2);

        let rows = store.recent_launches(10).unwrap();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0].hardware_ordinal, 103);
        assert_eq!(rows[0].sp, 12000);

        let prof = LaunchProfile {
            points: vec![
                ProfilePoint {
                    ticks: 1250,
                    rpm: 6000,
                    elapsed_ms: 10.0,
                },
                ProfilePoint {
                    ticks: 625,
                    rpm: 12000,
                    elapsed_ms: 15.0,
                },
                ProfilePoint {
                    ticks: 1000,
                    rpm: 7500,
                    elapsed_ms: 23.0,
                },
            ],
        };
        let id = store.save_profile("pass-1", Some(103), &prof).unwrap();
        let loaded = store.profile_by_id(id).unwrap().unwrap();
        assert_eq!(loaded.peak_rpm, 12000);
        assert_eq!(loaded.profile.points.len(), 3);
    }
}
