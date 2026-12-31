use std::fs::{self, File, OpenOptions};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};

use chrono::Utc;
use serde::{Deserialize, Serialize};

use crate::error::PlumeResult;

/// A single persisted write-ahead log entry for crash recovery.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct WalRecord {
    pub seq: u64,
    pub timestamp_ms: i64,
    pub doc_id: String,
    pub op: String,
    pub payload: serde_json::Value,
}

/// Append-only local WAL journal stored as newline-delimited JSON.
#[derive(Debug)]
pub struct WalJournal {
    path: PathBuf,
    next_seq: u64,
}

impl WalJournal {
    pub fn open(path: impl Into<PathBuf>) -> PlumeResult<Self> {
        let path = path.into();
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let existing_count = if path.exists() {
            Self::read_records_from(&path)?.len() as u64
        } else {
            0
        };
        Ok(Self {
            path,
            next_seq: existing_count + 1,
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn append(
        &mut self,
        doc_id: impl Into<String>,
        op: impl Into<String>,
        payload: serde_json::Value,
    ) -> PlumeResult<WalRecord> {
        let record = WalRecord {
            seq: self.next_seq,
            timestamp_ms: Utc::now().timestamp_millis(),
            doc_id: doc_id.into(),
            op: op.into(),
            payload,
        };
        let mut file = OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.path)?;
        let line = serde_json::to_string(&record)?;
        writeln!(file, "{line}")?;
        file.flush()?;
        self.next_seq += 1;
        Ok(record)
    }

    pub fn read_all(&self) -> PlumeResult<Vec<WalRecord>> {
        Self::read_records_from(&self.path)
    }

    fn read_records_from(path: &Path) -> PlumeResult<Vec<WalRecord>> {
        if !path.exists() {
            return Ok(Vec::new());
        }
        let file = File::open(path)?;
        let reader = BufReader::new(file);
        let mut records = Vec::new();
        for line in reader.lines() {
            let line = line?;
            if line.trim().is_empty() {
                continue;
            }
            if let Ok(rec) = serde_json::from_str::<WalRecord>(&line) {
                records.push(rec);
            }
        }
        Ok(records)
    }

    /// Truncates the WAL after the document has been durably saved.
    pub fn checkpoint_clear(&mut self) -> PlumeResult<()> {
        if self.path.exists() {
            File::create(&self.path)?;
        }
        self.next_seq = 1;
        Ok(())
    }
}
