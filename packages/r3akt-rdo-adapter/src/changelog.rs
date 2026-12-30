//! Append-only JSON Lines change log persisted per twin at `<data_dir>/changelog.jsonl`.
//!
//! Each twin records four lifecycle events:
//! - [`ChangeEvent::ChangeMade`]: local create, update, or withdrawal committed by this owner
//! - [`ChangeEvent::AnnounceHeard`]: valid foreign `rdo.object` announce received
//! - [`ChangeEvent::RevisionVerified`]: fetched foreign record verified and stored with a new head revision
//! - [`ChangeEvent::RequestRejected`]: write or withdrawal rejected (recorded on both owner and requester)
//!
//! Entries from different twins are matched by revision digest (`old_revision` / `new_revision`),
//! because wall clocks on different machines can drift.

use std::fs::{File, OpenOptions};
use std::io::{BufRead, BufReader, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use rdo_core::{Destination, Digest};
use serde::{Deserialize, Serialize};

use crate::codec::{object_iri, twin_iri};
use crate::error::Result;

/// Default filename for a twin's append-only change log inside its `data_dir`.
pub const CHANGELOG_FILE: &str = "changelog.jsonl";

/// Kind of event recorded in a twin's permanent change log.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ChangeEvent {
    /// This twin created, updated, or withdrew a locally owned object.
    ChangeMade,
    /// This twin heard a valid `rdo.object` announce for a foreign object.
    AnnounceHeard,
    /// This twin fetched, verified, and stored a new revision of a foreign object.
    RevisionVerified,
    /// A write or withdrawal request was rejected (logged on both owner and requester).
    RequestRejected,
}

/// One JSON Lines entry in `<data_dir>/changelog.jsonl`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ChangeLogEntry {
    /// UTC ISO-8601 timestamp with millisecond precision (e.g. `"2026-12-30T22:05:00.123Z"`).
    pub time: String,
    /// IRI of the twin that recorded this entry (`urn:rdo:twin:<hex>`).
    pub twin_id: String,
    /// Human-readable label of the twin that recorded this entry.
    pub twin_label: String,
    /// Lifecycle event kind.
    pub event: ChangeEvent,
    /// Target object IRI (`urn:rdo:object:<hex>`).
    pub object: String,
    /// Previous revision digest as 64 lowercase hex characters, when applicable.
    #[serde(default)]
    pub old_revision: Option<String>,
    /// New revision digest as 64 lowercase hex characters, when applicable.
    #[serde(default)]
    pub new_revision: Option<String>,
    /// Concise human-readable context describing the event.
    #[serde(default)]
    pub detail: Option<String>,
}

/// Thread-safe handle to a twin's append-only JSON Lines change log.
///
/// Optional fields (`old_revision`, `new_revision`, `detail`) are always serialized explicitly
/// (as `null` when absent) for uniform line inspection; deserialization accepts omitted fields.
pub struct ChangeLog {
    path: PathBuf,
    twin_id: String,
    twin_label: String,
    file: Mutex<File>,
}

impl ChangeLog {
    /// Opens (or creates) an append-only change log at `path` for the given twin.
    ///
    /// # Errors
    ///
    /// Returns an error if the parent directory cannot be created or `path` cannot be opened for append.
    pub fn open(
        path: impl Into<PathBuf>,
        twin_id: Destination,
        twin_label: impl Into<String>,
    ) -> Result<Self> {
        let path = path.into();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            std::fs::create_dir_all(parent)?;
        }
        let file = OpenOptions::new().create(true).append(true).open(&path)?;
        Ok(Self {
            path,
            twin_id: twin_iri(&twin_id),
            twin_label: twin_label.into(),
            file: Mutex::new(file),
        })
    }

    /// Returns the filesystem path of the underlying JSON Lines file.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Appends a single entry to the change log and flushes immediately to disk.
    ///
    /// # Errors
    ///
    /// Returns an error if JSON serialization, writing, or flushing fails.
    pub fn record(
        &self,
        event: ChangeEvent,
        object: &Destination,
        old_revision: Option<Digest>,
        new_revision: Option<Digest>,
        detail: Option<String>,
    ) -> Result<ChangeLogEntry> {
        let entry = ChangeLogEntry {
            time: format_utc_timestamp(SystemTime::now()),
            twin_id: self.twin_id.clone(),
            twin_label: self.twin_label.clone(),
            event,
            object: object_iri(object),
            old_revision: old_revision.map(hex::encode),
            new_revision: new_revision.map(hex::encode),
            detail,
        };
        let mut line = serde_json::to_string(&entry)?;
        line.push('\n');

        let mut file = self
            .file
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        file.write_all(line.as_bytes())?;
        file.flush()?;
        Ok(entry)
    }

    /// Best-effort append for synchronous policy callbacks and background listeners.
    /// Logs a warning instead of panicking or dropping errors silently.
    pub(crate) fn record_or_warn(
        &self,
        event: ChangeEvent,
        object: &Destination,
        old_revision: Option<Digest>,
        new_revision: Option<Digest>,
        detail: Option<String>,
    ) {
        if let Err(err) = self.record(event, object, old_revision, new_revision, detail) {
            log::warn!(
                "r3akt-rdo: failed to append {event:?} entry for {} to {}: {err}",
                object_iri(object),
                self.path.display()
            );
        }
    }

    /// Reads all entries from a JSON Lines change log file.
    /// Returns an empty vector if `path` does not exist yet.
    ///
    /// # Errors
    ///
    /// Returns an error if the file cannot be read or any non-empty line is invalid JSON.
    pub fn read_all(path: &Path) -> Result<Vec<ChangeLogEntry>> {
        let file = match File::open(path) {
            Ok(file) => file,
            Err(err) if err.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
            Err(err) => return Err(err.into()),
        };
        let reader = BufReader::new(file);
        let mut entries = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            entries.push(serde_json::from_str(&line)?);
        }
        Ok(entries)
    }
}

/// Formats `time` as UTC ISO-8601 with millisecond precision (`YYYY-MM-DDTHH:MM:SS.mmmZ`).
fn format_utc_timestamp(time: SystemTime) -> String {
    let duration = time.duration_since(UNIX_EPOCH).unwrap_or(Duration::ZERO);
    let total_secs = i64::try_from(duration.as_secs()).unwrap_or(i64::MAX);
    let millis = duration.subsec_millis();
    let days = total_secs.div_euclid(86_400);
    let secs_of_day = total_secs.rem_euclid(86_400);
    let hour = secs_of_day / 3_600;
    let minute = (secs_of_day % 3_600) / 60;
    let second = secs_of_day % 60;
    let (year, month, day) = civil_from_days(days);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}.{millis:03}Z")
}

/// Howard Hinnant's civil-from-days algorithm converting days since `1970-01-01`
/// into `(year, month, day)` in the proleptic Gregorian calendar.
fn civil_from_days(days_since_unix_epoch: i64) -> (i64, u32, u32) {
    let z = days_since_unix_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = if m <= 2 { y + 1 } else { y };
    (
        year,
        u32::try_from(m).unwrap_or(1),
        u32::try_from(d).unwrap_or(1),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_timestamp_formats_known_epoch_dates() {
        assert_eq!(format_utc_timestamp(UNIX_EPOCH), "1970-01-01T00:00:00.000Z");

        // 2000-02-29T00:00:00.000Z (century leap year)
        let y2k_leap = UNIX_EPOCH + Duration::from_secs(951_782_400);
        assert_eq!(format_utc_timestamp(y2k_leap), "2000-02-29T00:00:00.000Z");

        // 2024-02-29T23:59:59.999Z (leap day with millis)
        let leap_end = UNIX_EPOCH + Duration::new(1_709_251_199, 999_000_000);
        assert_eq!(format_utc_timestamp(leap_end), "2024-02-29T23:59:59.999Z");

        // 2026-12-30T00:00:00.123Z
        let dec_2026 = UNIX_EPOCH + Duration::new(1_798_588_800, 123_456_789);
        assert_eq!(format_utc_timestamp(dec_2026), "2026-12-30T00:00:00.123Z");
    }

    #[test]
    fn jsonl_round_trip_and_append_across_reopen() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("nested").join(CHANGELOG_FILE);

        assert_eq!(ChangeLog::read_all(&path).expect("missing file"), vec![]);

        let twin: Destination = [0x11; 16];
        let obj: Destination = [0x22; 16];
        let r0: Digest = [0xaa; 32];
        let r1: Digest = [0xbb; 32];

        let log1 = ChangeLog::open(&path, twin, "Forestry Dept").expect("open log1");
        let e1 = log1
            .record(
                ChangeEvent::ChangeMade,
                &obj,
                None,
                Some(r0),
                Some("create asset Water Tanker #1 (AVAILABLE)".into()),
            )
            .expect("record e1");
        let e2 = log1
            .record(ChangeEvent::AnnounceHeard, &obj, None, None, None)
            .expect("record e2");
        drop(log1);

        let log2 = ChangeLog::open(&path, twin, "Forestry Dept").expect("reopen log2");
        let e3 = log2
            .record(
                ChangeEvent::RevisionVerified,
                &obj,
                Some(r0),
                Some(r1),
                Some("verified".into()),
            )
            .expect("record e3");
        let e4 = log2
            .record(
                ChangeEvent::RequestRejected,
                &obj,
                Some(r1),
                None,
                Some("propose rejected: NOT_AUTHORIZED".into()),
            )
            .expect("record e4");
        drop(log2);

        let entries = ChangeLog::read_all(&path).expect("read_all");
        assert_eq!(entries, vec![e1, e2, e3, e4]);
        assert_eq!(entries[0].old_revision, None);
        assert_eq!(entries[0].new_revision.as_deref(), Some(&*hex::encode(r0)));
        assert_eq!(entries[2].old_revision.as_deref(), Some(&*hex::encode(r0)));
        assert_eq!(entries[2].new_revision.as_deref(), Some(&*hex::encode(r1)));
        assert_eq!(entries[3].event, ChangeEvent::RequestRejected);

        // Ensure event names use snake_case on disk.
        let raw = std::fs::read_to_string(&path).expect("read raw jsonl");
        assert!(raw.contains("\"event\":\"change_made\""));
        assert!(raw.contains("\"event\":\"announce_heard\""));
        assert!(raw.contains("\"event\":\"revision_verified\""));
        assert!(raw.contains("\"event\":\"request_rejected\""));
    }

    #[test]
    fn deserialize_omitted_optional_fields() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(CHANGELOG_FILE);
        let line = r#"{"time":"2026-12-30T22:05:00.123Z","twin_id":"urn:rdo:twin:11","twin_label":"A","event":"announce_heard","object":"urn:rdo:object:22"}"#;
        std::fs::write(&path, format!("{line}\n\n")).expect("write minimal jsonl");

        let entries = ChangeLog::read_all(&path).expect("read minimal jsonl");
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].old_revision, None);
        assert_eq!(entries[0].new_revision, None);
        assert_eq!(entries[0].detail, None);
    }

    #[test]
    fn read_all_errors_on_corrupted_jsonl_line() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join(CHANGELOG_FILE);
        std::fs::write(&path, "{not valid json\n").expect("write corrupt");
        assert!(ChangeLog::read_all(&path).is_err());
    }
}
