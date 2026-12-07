use crate::models::*;
use anyhow::{Context, Result};
use chacha20poly1305::{
    aead::{Aead, KeyInit},
    ChaCha20Poly1305, Nonce,
};
use rand::RngCore;
use rusqlite::{params, Connection};
use serde::{de::DeserializeOwned, Serialize};
use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
};
use tokio::process::Child;

pub struct Inner {
    pub _instance_lock: std::fs::File,
    pub root: PathBuf,
    pub db: Mutex<Connection>,
    pub children: tokio::sync::Mutex<HashMap<String, Vec<OwnedProcess>>>,
    pub abort_handles: Mutex<HashMap<String, tokio::task::AbortHandle>>,
    pub operations: tokio::sync::Mutex<std::collections::HashSet<String>>,
    pub installation: tokio::sync::Mutex<()>,
    pub secret: [u8; 32],
    pub local_token: String,
    pub http: reqwest::Client,
    pub server: bool,
}
impl Drop for Inner {
    fn drop(&mut self) {
        // Release explicitly: a concurrently spawned child may briefly inherit the descriptor
        // before close-on-exec runs. The lock belongs to this state, not that child.
        let _ = fs2::FileExt::unlock(&self._instance_lock);
    }
}
pub type State = Arc<Inner>;

pub struct OwnedProcess {
    child: Child,
    group: Option<u32>,
    pub launch: Option<crate::services::Launch>,
}
impl OwnedProcess {
    pub fn new(child: Child) -> Self {
        Self {
            group: child.id(),
            launch: None,
            child,
        }
    }
}
impl std::ops::Deref for OwnedProcess {
    type Target = Child;
    fn deref(&self) -> &Child {
        &self.child
    }
}
impl std::ops::DerefMut for OwnedProcess {
    fn deref_mut(&mut self) -> &mut Child {
        &mut self.child
    }
}
impl Drop for OwnedProcess {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(pid) = self.group {
            unsafe {
                libc::kill(-(pid as i32), libc::SIGKILL);
            }
        }
        #[cfg(windows)]
        if self.child.id().is_some() {
            if let Some(pid) = self.group {
                let _ = std::process::Command::new("taskkill")
                    .args(["/PID", &pid.to_string(), "/T", "/F"])
                    .output();
            }
        }
    }
}

pub fn atomic_private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    let temp = path.with_extension(format!("pqs-{}", uuid::Uuid::new_v4()));
    private_file(&temp, bytes)?;
    let result = std::fs::rename(&temp, path);
    if result.is_err() {
        let _ = std::fs::remove_file(&temp);
    }
    result?;
    Ok(())
}

pub fn private_file(path: &Path, bytes: &[u8]) -> Result<()> {
    use std::io::Write;
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts.open(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    }
    f.write_all(bytes)?;
    f.sync_all()?;
    Ok(())
}
impl Inner {
    pub fn open(root: PathBuf, server: bool) -> Result<State> {
        std::fs::create_dir_all(&root)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&root, std::fs::Permissions::from_mode(0o700))?;
        }
        let lock = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(root.join("instance.lock"))?;
        fs2::FileExt::try_lock_exclusive(&lock)
            .context("此数据目录已经被另一个管理器使用，请连接已有实例或选择其他目录")?;
        for p in [
            "logs",
            "runtimes",
            "instances",
            "backups",
            "certificates",
            "cache",
        ] {
            std::fs::create_dir_all(root.join(p))?;
        }
        let key_path = root.join("master.key");
        let key: Vec<u8> = if key_path.exists() {
            std::fs::read(&key_path)?
        } else {
            let mut key = vec![0u8; 32];
            rand::thread_rng().fill_bytes(&mut key);
            private_file(&key_path, &key)?;
            key
        };
        let secret: [u8; 32] = key
            .try_into()
            .map_err(|_| anyhow::anyhow!("凭据主密钥长度错误"))?;
        let db = Connection::open(root.join("app.sqlite"))?;
        db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA busy_timeout=5000; CREATE TABLE IF NOT EXISTS objects(kind TEXT NOT NULL,id TEXT NOT NULL,data TEXT NOT NULL,PRIMARY KEY(kind,id)); CREATE TABLE IF NOT EXISTS secrets(id TEXT PRIMARY KEY,data BLOB NOT NULL); CREATE TABLE IF NOT EXISTS meta(key TEXT PRIMARY KEY,value TEXT NOT NULL);")?;
        let http = reqwest::Client::builder()
            .user_agent("PHP-Quick-Start/0.1.0")
            .connect_timeout(std::time::Duration::from_secs(20))
            .timeout(std::time::Duration::from_secs(1800))
            .build()?;
        let state = Arc::new(Self {
            _instance_lock: lock,
            root,
            db: Mutex::new(db),
            children: tokio::sync::Mutex::new(HashMap::new()),
            abort_handles: Mutex::new(HashMap::new()),
            operations: tokio::sync::Mutex::new(Default::default()),
            installation: tokio::sync::Mutex::new(()),
            secret,
            local_token: uuid::Uuid::new_v4().to_string(),
            http,
            server,
        });
        // A persisted running flag is not proof that a process is alive after restart.
        for mut p in state.list::<Project>("project")? {
            let original: serde_json::Value = state.get("project", &p.id)?;
            if original.get("frontend_path").is_none() {
                p.layout_version = 1;
            }
            p.status = "stopped".into();
            state.put("project", &p.id, &p)?;
        }
        for mut t in state.list::<Task>("task")? {
            if t.status == "running" {
                t.status = "interrupted".into();
                t.error = Some("管理器重启，任务已中断；请检查日志后重试".into());
                state.put("task", &t.id, &t)?;
            }
        }
        Ok(state)
    }
    pub fn put<T: Serialize>(&self, kind: &str, id: &str, value: &T) -> Result<()> {
        self.db.lock().unwrap().execute("INSERT INTO objects VALUES (?1,?2,?3) ON CONFLICT(kind,id) DO UPDATE SET data=excluded.data",params![kind,id,serde_json::to_string(value)?])?;
        Ok(())
    }
    pub fn get<T: DeserializeOwned>(&self, kind: &str, id: &str) -> Result<T> {
        let raw: String = self
            .db
            .lock()
            .unwrap()
            .query_row(
                "SELECT data FROM objects WHERE kind=?1 AND id=?2",
                params![kind, id],
                |r| r.get(0),
            )
            .context("记录不存在")?;
        Ok(serde_json::from_str(&raw)?)
    }
    pub fn list<T: DeserializeOwned>(&self, kind: &str) -> Result<Vec<T>> {
        let db = self.db.lock().unwrap();
        let mut stmt = db.prepare("SELECT data FROM objects WHERE kind=?1 ORDER BY rowid")?;
        let raw = stmt
            .query_map([kind], |r| r.get::<_, String>(0))?
            .collect::<std::result::Result<Vec<_>, _>>()?;
        raw.into_iter()
            .map(|s| Ok(serde_json::from_str(&s)?))
            .collect()
    }
    pub fn delete(&self, kind: &str, id: &str) -> Result<()> {
        self.db.lock().unwrap().execute(
            "DELETE FROM objects WHERE kind=?1 AND id=?2",
            params![kind, id],
        )?;
        Ok(())
    }
    pub fn meta(&self, key: &str) -> Option<String> {
        self.db
            .lock()
            .unwrap()
            .query_row("SELECT value FROM meta WHERE key=?1", [key], |r| r.get(0))
            .ok()
    }
    pub fn set_meta(&self, key: &str, value: &str) -> Result<()> {
        self.db.lock().unwrap().execute(
            "INSERT INTO meta VALUES (?1,?2) ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            params![key, value],
        )?;
        Ok(())
    }
    pub fn store_secret(&self, id: &str, value: &str) -> Result<()> {
        let cipher = ChaCha20Poly1305::new_from_slice(&self.secret).unwrap();
        let mut nonce = [0u8; 12];
        rand::thread_rng().fill_bytes(&mut nonce);
        let encrypted = cipher
            .encrypt(Nonce::from_slice(&nonce), value.as_bytes())
            .map_err(|_| anyhow::anyhow!("凭据加密失败"))?;
        let data = [nonce.to_vec(), encrypted].concat();
        self.db.lock().unwrap().execute(
            "INSERT INTO secrets VALUES (?1,?2) ON CONFLICT(id) DO UPDATE SET data=excluded.data",
            params![id, data],
        )?;
        Ok(())
    }
    pub fn secret(&self, id: &str) -> Result<String> {
        let data: Vec<u8> = self
            .db
            .lock()
            .unwrap()
            .query_row("SELECT data FROM secrets WHERE id=?1", [id], |r| r.get(0))
            .context("缺少凭据")?;
        anyhow::ensure!(data.len() >= 12, "凭据损坏");
        let cipher = ChaCha20Poly1305::new_from_slice(&self.secret).unwrap();
        let bytes = cipher
            .decrypt(Nonce::from_slice(&data[..12]), &data[12..])
            .map_err(|_| anyhow::anyhow!("凭据解密失败"))?;
        Ok(String::from_utf8(bytes)?)
    }
    pub fn task(&self, name: &str, kind: &str) -> Result<Task> {
        let t = Task {
            id: uuid::Uuid::new_v4().to_string(),
            name: name.into(),
            kind: kind.into(),
            status: "running".into(),
            created_at: chrono::Utc::now().to_rfc3339(),
            finished_at: None,
            error: None,
            log: String::new(),
        };
        self.put("task", &t.id, &t)?;
        Ok(t)
    }
    pub fn log(&self, id: &str, line: &str) {
        use std::io::Write;
        if let Ok(mut file) = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.root.join("logs").join(format!("{id}.log")))
        {
            let _ = writeln!(
                file,
                "{}  {}",
                chrono::Local::now().format("%H:%M:%S"),
                line
            );
        }
        if let Ok(mut t) = self.get::<Task>("task", id) {
            t.log.push_str(&format!(
                "{}  {}\n",
                chrono::Local::now().format("%H:%M:%S"),
                line
            ));
            if t.log.len() > 150_000 {
                let boundary = t
                    .log
                    .char_indices()
                    .find(|(i, _)| *i >= t.log.len() - 100_000)
                    .map(|(i, _)| i)
                    .unwrap_or(0);
                t.log = t.log[boundary..].into();
            }
            let _ = self.put("task", id, &t);
        }
    }
    pub fn finish(&self, id: &str, result: &Result<()>) {
        self.abort_handles.lock().unwrap().remove(id);
        if let Ok(mut t) = self.get::<Task>("task", id) {
            t.status = if result.is_ok() { "success" } else { "failed" }.into();
            t.finished_at = Some(chrono::Utc::now().to_rfc3339());
            t.error = result.as_ref().err().map(|e| format!("{e:#}"));
            let _ = self.put("task", id, &t);
        }
    }
}

pub fn default_root() -> PathBuf {
    std::env::var_os("PQS_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            if cfg!(windows) {
                dirs::data_local_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("php-quick-start")
            } else {
                dirs::home_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join(".local/share/php-quick-start")
            }
        })
}
