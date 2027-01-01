//! Device-local practice totals, independent of any library catalog.
use rusqlite::{Connection, OptionalExtension};
use std::{collections::BTreeMap, path::Path, time::Duration};

pub struct History(Connection);

impl History {
    pub fn open(path: &Path) -> rusqlite::Result<Self> {
        let connection = Connection::open(path)?;
        connection.busy_timeout(Duration::from_secs(2))?;
        connection.execute_batch(
            "PRAGMA journal_mode=WAL;
             PRAGMA secure_delete=ON;
             CREATE TABLE IF NOT EXISTS practice_days (
                 day TEXT PRIMARY KEY, millis INTEGER NOT NULL CHECK(millis > 0)
             );
             CREATE TABLE IF NOT EXISTS practice_settings (
                 id INTEGER PRIMARY KEY CHECK(id = 1), enabled INTEGER NOT NULL
             );",
        )?;
        Ok(Self(connection))
    }

    pub fn enabled(&self) -> rusqlite::Result<bool> {
        Ok(self
            .0
            .query_row(
                "SELECT enabled FROM practice_settings WHERE id=1",
                [],
                |row| row.get(0),
            )
            .optional()?
            .unwrap_or(false))
    }

    pub fn set_enabled(&self, enabled: bool) -> rusqlite::Result<()> {
        self.0.execute(
            "INSERT INTO practice_settings VALUES(1, ?1)
             ON CONFLICT(id) DO UPDATE SET enabled=excluded.enabled",
            [enabled],
        )?;
        Ok(())
    }

    pub fn add(&mut self, days: &BTreeMap<String, u64>) -> rusqlite::Result<()> {
        if days.is_empty() {
            return Ok(());
        }
        let transaction = self.0.transaction()?;
        {
            let mut statement = transaction.prepare(
                "INSERT INTO practice_days VALUES(?1, ?2)
                 ON CONFLICT(day) DO UPDATE SET millis=millis+excluded.millis",
            )?;
            for (day, millis) in days {
                if *millis > 0 {
                    let millis = i64::try_from(*millis).map_err(|error| {
                        rusqlite::Error::ToSqlConversionFailure(Box::new(error))
                    })?;
                    statement.execute(rusqlite::params![day, millis])?;
                }
            }
        }
        transaction.commit()
    }

    pub fn read(&self, first: &str, last: &str) -> rusqlite::Result<BTreeMap<String, u64>> {
        let mut statement = self
            .0
            .prepare("SELECT day, millis FROM practice_days WHERE day BETWEEN ?1 AND ?2")?;
        let rows = statement.query_map([first, last], |row| {
            let millis: i64 = row.get(1)?;
            Ok((row.get(0)?, millis.max(0) as u64))
        })?;
        rows.collect()
    }

    pub fn clear(&self) -> rusqlite::Result<()> {
        self.0.execute("DELETE FROM practice_days", [])?;
        Ok(())
    }

    pub fn streak(&self, today: &str, minimum_millis: i64) -> rusqlite::Result<i32> {
        self.0.query_row(
            "WITH RECURSIVE streak(day) AS (
                 SELECT first.day FROM practice_days first
                 WHERE first.day = CASE WHEN EXISTS (
                     SELECT 1 FROM practice_days WHERE day=?1 AND millis>=?2
                 ) THEN ?1 ELSE date(?1, '-1 day') END AND first.millis>=?2
                 UNION ALL
                 SELECT earlier.day FROM streak
                 JOIN practice_days earlier ON earlier.day=date(streak.day, '-1 day')
                 WHERE earlier.millis>=?2
             ) SELECT count(*) FROM streak",
            rusqlite::params![today, minimum_millis],
            |row| row.get(0),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_reopens_and_clear_keeps_recording_preference() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("practice.sqlite");
        let mut history = History::open(&path).unwrap();
        assert!(!history.enabled().unwrap());
        history.set_enabled(true).unwrap();
        let batch = BTreeMap::from([("2027-01-01".into(), 1500)]);
        history.add(&batch).unwrap();
        history.add(&batch).unwrap();
        drop(history);
        let history = History::open(&path).unwrap();
        assert_eq!(
            history.read("2027-01-01", "2027-01-07").unwrap()["2027-01-01"],
            3000
        );
        history.clear().unwrap();
        assert!(history.enabled().unwrap());
        assert!(history.read("2027-01-01", "2027-01-07").unwrap().is_empty());
    }

    #[test]
    fn streak_keeps_yesterday_until_today_qualifies_and_stops_at_a_gap() {
        let mut history = History::open(Path::new(":memory:")).unwrap();
        history
            .add(&BTreeMap::from([
                ("2026-12-29".into(), 60_000),
                ("2026-12-31".into(), 60_000),
                ("2027-01-01".into(), 75_000),
                ("2027-01-02".into(), 59_999),
            ]))
            .unwrap();
        assert_eq!(history.streak("2027-01-02", 60_000).unwrap(), 2);
        assert_eq!(history.streak("2027-01-03", 60_000).unwrap(), 0);
        history
            .add(&BTreeMap::from([("2027-01-02".into(), 1)]))
            .unwrap();
        assert_eq!(history.streak("2027-01-02", 60_000).unwrap(), 3);
        history.clear().unwrap();
        assert_eq!(history.streak("2027-01-02", 60_000).unwrap(), 0);
    }
}
