use super::*;
use rusqlite::{Connection, OptionalExtension, params};

pub struct State(pub Connection);
impl State {
    pub fn open(path: &Path) -> Result<Self> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let mut db = Connection::open(path)?;
        db.busy_timeout(Duration::from_secs(5))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA foreign_keys=ON; CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);")?;
        let tx = db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
        let v: Option<String> = tx
            .query_row(
                "SELECT value FROM meta WHERE key='schemaVersion'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if v.as_deref().is_some_and(|version| version != "3") {
            tx.execute_batch("DROP TABLE IF EXISTS inbox; DROP TABLE IF EXISTS cursors;")?;
        }
        tx.execute_batch("
 CREATE TABLE IF NOT EXISTS cursors(room TEXT PRIMARY KEY,head TEXT NOT NULL);
 CREATE TABLE IF NOT EXISTS inbox(id TEXT PRIMARY KEY,room TEXT NOT NULL,sender TEXT NOT NULL,ts TEXT NOT NULL,kind TEXT NOT NULL,needs TEXT NOT NULL,priority TEXT NOT NULL,thread TEXT NOT NULL,tags TEXT NOT NULL DEFAULT '[]',path TEXT NOT NULL,body TEXT NOT NULL,processed_at TEXT);
 CREATE INDEX IF NOT EXISTS inbox_pending ON inbox(processed_at,room); CREATE INDEX IF NOT EXISTS inbox_ts ON inbox(ts);
 INSERT INTO meta(key,value) VALUES ('schemaVersion','3') ON CONFLICT(key) DO UPDATE SET value='3' WHERE value!='3';")?;
        tx.commit()?;
        Ok(State(db))
    }
    pub fn get(&self, key: &str) -> Result<Option<String>> {
        Ok(self
            .0
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .optional()?)
    }
    pub fn val(&self, key: &str) -> Result<Option<String>> {
        Ok(self.get(key)?.filter(|x| !x.is_empty()))
    }
    pub fn json(&self, key: &str, default: V) -> Result<V> {
        Ok(self
            .get(key)?
            .and_then(|v| serde_json::from_str(&v).ok())
            .unwrap_or(default))
    }
    pub fn set(&self, key: &str, v: &str) -> Result<()> {
        self.0.execute("INSERT INTO meta(key,value) VALUES(?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",[key,v])?;
        Ok(())
    }
    pub fn heads(&self) -> Result<BTreeMap<String, String>> {
        Ok(self
            .0
            .prepare("SELECT room,head FROM cursors")?
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn head(&self, room: &str, sha: &str) -> Result<()> {
        self.0.execute(
            "INSERT OR REPLACE INTO cursors(room,head) VALUES(?1,?2)",
            [room, sha],
        )?;
        Ok(())
    }
    pub fn forget(&self, room: &str) -> Result<()> {
        let tx = self.0.unchecked_transaction()?;
        tx.execute("DELETE FROM cursors WHERE room=?", [room])?;
        // A second leave before the next sync must keep the original snapshot.
        tx.execute(
            "INSERT OR REPLACE INTO meta(key,value)
             SELECT 'leftCompletions:' || room, json_group_object(id, processed_at)
             FROM inbox WHERE room=? AND processed_at IS NOT NULL GROUP BY room",
            [room],
        )?;
        tx.execute("DELETE FROM inbox WHERE room=?", [room])?;
        tx.commit()?;
        Ok(())
    }
    pub(crate) fn take_completions(&self, room: &str) -> Result<BTreeMap<String, String>> {
        let saved: Option<String> = self
            .0
            .query_row(
                "DELETE FROM meta WHERE key=? RETURNING value",
                [format!("leftCompletions:{room}")],
                |r| r.get(0),
            )
            .optional()?;
        Ok(saved
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?
            .unwrap_or_default())
    }
    pub fn add(&self, m: &V, path: &str) -> Result<bool> {
        self.add_with_completion(m, path, None)
    }
    pub(crate) fn add_with_completion(
        &self,
        m: &V,
        path: &str,
        processed_at: Option<&str>,
    ) -> Result<bool> {
        let h = &m["header"];
        Ok(self.0.execute(
            "INSERT INTO inbox(id,room,sender,ts,kind,needs,priority,thread,tags,path,body,processed_at)
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?) ON CONFLICT(id) DO NOTHING",
            params![s(&h["id"]),s(&h["room"]),s(&h["from"]),s(&h["ts"]),s(&h["kind"]),s(&h["needs"]),s(&h["priority"]),s(&h["thread"]),h["tags"].to_string(),path,s(&m["body"]),processed_at],
        )? > 0)
    }
    pub fn pending(&self, room: Option<&str>) -> Result<i64> {
        Ok(self.0.query_row(
            "SELECT COUNT(*) FROM inbox WHERE processed_at IS NULL AND (?1 IS NULL OR room=?1)",
            [room],
            |r| r.get(0),
        )?)
    }
    pub fn inbox(&self, q: &V) -> Result<Vec<V>> {
        let processed = if q["processedOnly"] == true {
            "processed_at IS NOT NULL"
        } else if q["includeProcessed"] == true {
            "1"
        } else {
            "processed_at IS NULL"
        };
        let mut stmt=self.0.prepare(&format!("SELECT id,room,sender,ts,kind,needs,priority,thread,tags,path,body,processed_at FROM inbox WHERE {processed}
 AND (?1 IS NULL OR id=?1) AND (?2 IS NULL OR thread=?2) AND (?3 IS NULL OR room=?3) AND (?4 IS NULL OR needs=?4)
 AND (?5 IS NULL OR EXISTS (SELECT 1 FROM json_each(CASE WHEN json_valid(tags) THEN tags ELSE '[]' END) WHERE value=?5))
 ORDER BY CASE priority WHEN 'blocking' THEN 0 WHEN 'high' THEN 1 WHEN 'normal' THEN 2 ELSE 3 END, ts ASC LIMIT ?6"))?;
        let rows = stmt.query_map(
            params![
                q["id"].as_str(),
                q["thread"].as_str(),
                q["room"].as_str(),
                q["needs"].as_str(),
                q["tag"].as_str(),
                q["limit"].as_i64().unwrap_or(-1)
            ],
            |r| {
                let mut v = json!({});
                for (i, key) in [
                    "id",
                    "room",
                    "from",
                    "ts",
                    "kind",
                    "needs",
                    "priority",
                    "thread",
                    "tags",
                    "path",
                    "body",
                    "processedAt",
                ]
                .iter()
                .enumerate()
                {
                    v[*key] = json!(r.get::<_, Option<String>>(i)?);
                }
                let tags = serde_json::from_str::<V>(s(&v["tags"])).unwrap_or_default();
                v["tags"] = json!(strings(&tags).collect::<Vec<_>>());
                Ok(v)
            },
        )?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }
    pub fn viewed(&self, room: &str) -> Result<Vec<String>> {
        Ok(self
            .0
            .prepare(
                "SELECT id FROM inbox JOIN meta ON key='viewed:'||id WHERE room=? ORDER BY id",
            )?
            .query_map([room], |r| r.get(0))?
            .collect::<rusqlite::Result<_>>()?)
    }
    pub fn complete(&self, id: &str, reopen: bool, human: bool) -> Result<bool> {
        Ok(self.0.execute("UPDATE inbox SET processed_at=?1 WHERE id=?2 AND (needs!='human' OR ?3) AND (processed_at IS NULL) != ?4",params![(!reopen).then(now),id,human,reopen])?>0)
    }
    pub fn health(&self) -> Result<V> {
        let last = self.val("lastSyncAt")?;
        let reason = self.val("lastSyncError")?;
        let age = last
            .as_deref()
            .and_then(millis)
            .map(|t| ((Utc::now().timestamp_millis() - t + 500) / 1000).max(0));
        let mut health =
            json!({"lastSyncAt":last,"ageSeconds":age,"degraded":last.is_none()||reason.is_some()});
        if let Some(reason) = reason {
            health["reason"] = reason.into();
        }
        if let Some(since) = self.val("lastSyncErrorAt")? {
            health["failingSince"] = since.into();
        }
        Ok(health)
    }
}
