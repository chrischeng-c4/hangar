//! The scheduler is the only writer. Each durable transition replaces the
//! entire snapshot and its lightweight list entry in one SQLite statement.
use rusqlite::{params, Connection, OptionalExtension};
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::Path;

use super::config::private_dir;
use super::run::{Run, Summary};
use super::{error, Result};

pub struct Store {
    db: Connection,
    _lock: File,
}

impl Store {
    pub fn open(home: &Path) -> Result<Self> {
        private_dir(home)?;
        let lock = OpenOptions::new()
            .mode(0o600)
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(home.join("owner.lock"))
            .map_err(error)?;
        lock.try_lock().map_err(|_| {
            concat!(
                "Another ",
                crate::names::daemon!(),
                " owns this Hive directory"
            )
            .to_owned()
        })?;
        let db = Connection::open(home.join("runs.sqlite3")).map_err(error)?;
        db.execute_batch("PRAGMA synchronous=FULL;
            CREATE TABLE IF NOT EXISTS runs (
              id TEXT PRIMARY KEY, project TEXT NOT NULL, request_key TEXT NOT NULL, fingerprint TEXT NOT NULL,
              status TEXT NOT NULL, summary TEXT NOT NULL, body TEXT NOT NULL, UNIQUE(project,request_key)
            );").map_err(error)?;
        Ok(Self { db, _lock: lock })
    }

    pub fn duplicate(&self, project: &Path, key: &str, fingerprint: &str) -> Result<Option<Run>> {
        let row: Option<(String, String)> = self
            .db
            .query_row(
                "SELECT id,fingerprint FROM runs WHERE project=? AND request_key=?",
                params![project.to_string_lossy(), key],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()
            .map_err(error)?;
        match row {
            Some((id, f)) if f == fingerprint => self.get(&id).map(Some),
            Some(_) => Err("Submission key already used for a different pipeline".into()),
            None => Ok(None),
        }
    }

    pub fn create(&self, run: &Run, key: &str, fingerprint: &str) -> Result<()> {
        self.db.execute("INSERT INTO runs(id,project,request_key,fingerprint,status,summary,body) VALUES (?,?,?,?,?,?,?)",
            params![run.id,run.project.to_string_lossy(),key,fingerprint,run.status.label(),
                serde_json::to_string(&run.summary()).map_err(error)?,serde_json::to_string(run).map_err(error)?]).map_err(error)?;
        Ok(())
    }

    pub fn save(&self, run: &Run) -> Result<()> {
        self.db
            .execute(
                "UPDATE runs SET status=?,summary=?,body=? WHERE id=?",
                params![
                    run.status.label(),
                    serde_json::to_string(&run.summary()).map_err(error)?,
                    serde_json::to_string(run).map_err(error)?,
                    run.id
                ],
            )
            .map_err(error)?;
        Ok(())
    }

    pub fn get(&self, id: &str) -> Result<Run> {
        let raw: String = self
            .db
            .query_row("SELECT body FROM runs WHERE id=?", [id], |r| r.get(0))
            .optional()
            .map_err(error)?
            .ok_or_else(|| format!("Unknown run {id}"))?;
        serde_json::from_str(&raw).map_err(error)
    }

    pub fn list(&self, project: Option<&Path>, profile_id: &str) -> Result<Vec<Summary>> {
        let mut query = self
            .db
            .prepare(
                "SELECT summary FROM runs WHERE (?1 IS NULL OR project=?1)
              AND COALESCE(json_extract(summary,'$.binding.profile_id'),'default')=?2
            ORDER BY status IN ('queued','running','paused') DESC, rowid DESC LIMIT 100",
            )
            .map_err(error)?;
        let rows = query
            .query_map(
                params![project.map(|p| p.to_string_lossy()), profile_id],
                |r| r.get::<_, String>(0),
            )
            .map_err(error)?;
        rows.map(|r| serde_json::from_str(&r.map_err(error)?).map_err(error))
            .collect()
    }

    pub fn active(&self) -> Result<Vec<Run>> {
        let mut query=self.db.prepare("SELECT body FROM runs WHERE status IN ('queued','running','paused') ORDER BY rowid").map_err(error)?;
        let rows = query
            .query_map([], |r| r.get::<_, String>(0))
            .map_err(error)?;
        rows.map(|r| serde_json::from_str(&r.map_err(error)?).map_err(error))
            .collect()
    }
}
