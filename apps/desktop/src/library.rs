//! Profile metadata and DPAPI-protected credentials. No plaintext secret fields.
use protocol::Target;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;

pub struct Library(Connection);
pub type Result<T> = std::result::Result<T, &'static str>;
const READ: &str = "主机库不可读，未覆盖原资料。";
const WRITE: &str = "主机库未能保存修改，请检查文件权限和磁盘空间。";

#[derive(Clone)]
pub struct Host {
    pub id: i64,
    pub name: String,
    pub target: Target,
    pub group: String,
    pub tags: String,
    pub favorite: bool,
    pub recent: i64,
    pub identity: Option<i64>,
    pub remembered: bool,
}

#[derive(Clone)]
pub struct Identity {
    pub id: i64,
    pub name: String,
    pub user: String,
    pub key_path: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Filter {
    All,
    Favorites,
    Recent,
}

impl Host {
    pub fn label(&self) -> String {
        let t = &self.target;
        let host = if t.host.contains(':') {
            format!("[{}]", t.host)
        } else {
            t.host.clone()
        };
        format!("{}@{}:{}", t.user, host, t.port)
    }

    pub fn matches(&self, query: &str, filter: Filter) -> bool {
        if (filter == Filter::Favorites && !self.favorite)
            || (filter == Filter::Recent && self.recent == 0)
        {
            return false;
        }
        if query.is_empty() {
            return true;
        }
        let fields = format!(
            "{} {} {} {}",
            self.name,
            self.label(),
            self.group,
            self.tags
        )
        .to_lowercase();
        query.split_whitespace().all(|word| fields.contains(word))
    }
}

impl Library {
    pub fn local() -> Result<Self> {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or(READ)?;
        let dir = root.join("EasyCatty");
        std::fs::create_dir_all(&dir).map_err(|_| WRITE)?;
        Self::open(&dir.join("library.sqlite3"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        let exists = path.try_exists().map_err(|_| READ)?;
        let db = Connection::open(path).map_err(|_| READ)?;
        Self::init(db, exists)
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        Self::init(Connection::open_in_memory().unwrap(), false).unwrap()
    }

    fn init(db: Connection, exists: bool) -> Result<Self> {
        let version = if !exists {
            db.execute_batch(
                "BEGIN IMMEDIATE;
                CREATE TABLE hosts (
                    id INTEGER PRIMARY KEY AUTOINCREMENT,
                    name TEXT NOT NULL, address TEXT COLLATE NOCASE NOT NULL,
                    port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
                    username TEXT NOT NULL, pin TEXT NOT NULL,
                    group_name TEXT NOT NULL, tags TEXT NOT NULL,
                    favorite INTEGER NOT NULL, recent INTEGER NOT NULL DEFAULT 0
                );
                CREATE INDEX host_address ON hosts(address,port);
                PRAGMA application_id = 1162040321;
                PRAGMA user_version = 1;
                COMMIT;",
            )
            .map_err(|_| WRITE)?;
            1
        } else {
            let app: i32 = db
                .query_row("PRAGMA application_id", [], |r| r.get(0))
                .map_err(|_| READ)?;
            let version: i32 = db
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(|_| READ)?;
            if app != 1162040321 || !matches!(version, 1 | 2) {
                return Err(READ);
            }
            version
        };
        if version == 1 {
            db.execute_batch(
                "BEGIN IMMEDIATE;
                CREATE TABLE identities(
                    id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE,
                    username TEXT NOT NULL, key_path TEXT NOT NULL
                );
                ALTER TABLE hosts ADD COLUMN identity_id INTEGER;
                ALTER TABLE hosts ADD COLUMN protected BLOB;
                PRAGMA user_version = 2;
                COMMIT;",
            )
            .map_err(|_| WRITE)?;
        }
        Ok(Self(db))
    }

    pub fn hosts(&self) -> Result<Vec<Host>> {
        let mut statement = self
            .0
            .prepare(
                "SELECT id,name,address,port,username,pin,group_name,tags,favorite,recent,identity_id,protected IS NOT NULL
             FROM hosts ORDER BY favorite DESC,name COLLATE NOCASE,address,port,username,id",
            )
            .map_err(|_| READ)?;
        statement
            .query_map([], |row| {
                Ok(Host {
                    id: row.get(0)?,
                    name: row.get(1)?,
                    target: Target {
                        host: row.get(2)?,
                        port: row.get(3)?,
                        user: row.get(4)?,
                        pin: row.get(5)?,
                    },
                    group: row.get(6)?,
                    tags: row.get(7)?,
                    favorite: row.get(8)?,
                    recent: row.get(9)?,
                    identity: row.get(10)?,
                    remembered: row.get(11)?,
                })
            })
            .map_err(|_| READ)?
            .collect::<rusqlite::Result<_>>()
            .map_err(|_| READ)
    }

    pub fn check_pin(&self, t: &Target) -> Result<()> {
        let conflict = self
            .0
            .query_row(
                "SELECT 1 FROM hosts WHERE address=?1 AND port=?2 AND pin<>?3 LIMIT 1",
                params![t.host, t.port, t.pin],
                |_| Ok(()),
            )
            .optional()
            .map_err(|_| READ)?;
        if conflict.is_some() {
            return Err("此地址与端口已有不同的可信指纹。请独立核实后再更新，未发起连接。");
        }
        Ok(())
    }

    pub fn save(&self, h: &Host, mark_recent: bool) -> Result<i64> {
        let t = &h.target;
        t.validate()?;
        if h.name.trim().is_empty()
            || h.name.len() > 256
            || h.group.len() > 256
            || h.tags.len() > 1024
        {
            return Err("请填写主机名称，并检查名称、分组和标签的长度。");
        }
        let tx = self.0.unchecked_transaction().map_err(|_| WRITE)?;
        self.check_pin(t)?;
        if let Some(id) = h.identity {
            let exists = tx
                .query_row(
                    "SELECT 1 FROM identities WHERE id=? AND username=?",
                    params![id, t.user],
                    |_| Ok(()),
                )
                .optional()
                .map_err(|_| READ)?;
            if exists.is_none() {
                return Err("身份缺失或用户名不匹配，请重新选择身份。");
            }
        }
        let values = params![
            h.name, t.host, t.port, t.user, t.pin, h.group, h.tags, h.favorite, h.identity, h.id
        ];
        let id = if h.id == 0 {
            tx.execute(
                "INSERT INTO hosts(name,address,port,username,pin,group_name,tags,favorite,identity_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9)",
                &values[..9],
            )
            .map_err(|_| WRITE)?;
            tx.last_insert_rowid()
        } else {
            let changed = tx
                .execute(
                    "UPDATE hosts SET name=?1,address=?2,port=?3,username=?4,pin=?5,
                 group_name=?6,tags=?7,favorite=?8,identity_id=?9,
                 protected=CASE WHEN address COLLATE BINARY=?2 AND port=?3 AND username=?4
                    AND pin=?5 AND identity_id IS ?9 THEN protected END WHERE id=?10",
                    values,
                )
                .map_err(|_| WRITE)?;
            if changed != 1 {
                return Err("主机已被删除，请刷新主机库。");
            }
            h.id
        };
        if mark_recent {
            self.used(id)?;
        }
        tx.commit().map_err(|_| WRITE)?;
        Ok(id)
    }

    pub fn used(&self, id: i64) -> Result<()> {
        self.0
            .execute(
                "UPDATE hosts SET recent=(SELECT COALESCE(MAX(recent),0)+1 FROM hosts) WHERE id=?1",
                [id],
            )
            .map_err(|_| WRITE)?;
        Ok(())
    }

    pub fn identities(&self) -> Result<Vec<Identity>> {
        let mut q = self
            .0
            .prepare(
                "SELECT id,name,username,key_path FROM identities ORDER BY name COLLATE NOCASE",
            )
            .map_err(|_| READ)?;
        q.query_map([], |r| {
            Ok(Identity {
                id: r.get(0)?,
                name: r.get(1)?,
                user: r.get(2)?,
                key_path: r.get(3)?,
            })
        })
        .map_err(|_| READ)?
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| READ)
    }

    pub fn create_identity(&self, name: &str, user: &str, key_path: &str) -> Result<i64> {
        if name.is_empty()
            || user.is_empty()
            || user.chars().any(char::is_control)
            || user.len() > 256
            || name.len() > 256
        {
            return Err("请填写身份名称和用户名。");
        }
        if !key_path.is_empty() && !Path::new(key_path).is_absolute() {
            return Err("请填写本机加密 OpenSSH 私钥的完整路径。");
        }
        self.0
            .execute(
                "INSERT INTO identities(name,username,key_path) VALUES(?,?,?)",
                params![name, user, key_path],
            )
            .map_err(|_| "身份未保存，请检查名称是否重复。")?;
        Ok(self.0.last_insert_rowid())
    }

    pub fn remove_identity(&self, id: i64, affected: &[i64]) -> Result<()> {
        let tx = self.0.unchecked_transaction().map_err(|_| WRITE)?;
        let mut current = self
            .hosts()?
            .into_iter()
            .filter(|h| h.identity == Some(id))
            .map(|h| h.id)
            .collect::<Vec<_>>();
        current.sort_unstable();
        if current != affected {
            return Err("关联主机已变化，请重新确认。");
        }
        // Keep the reference as a visible, repairable orphan. Never silently fall back to a password.
        tx.execute("UPDATE hosts SET protected=NULL WHERE identity_id=?", [id])
            .map_err(|_| WRITE)?;
        tx.execute("DELETE FROM identities WHERE id=?", [id])
            .map_err(|_| WRITE)?;
        tx.commit().map_err(|_| WRITE)
    }

    pub fn store_secret(&self, h: &Host, sealed: Option<&[u8]>) -> Result<()> {
        let t = &h.target;
        let n=self.0.execute("UPDATE hosts SET protected=? WHERE id=? AND address COLLATE BINARY=? AND port=?
            AND username=? AND pin=? AND identity_id IS ? AND (identity_id IS NULL OR identity_id IN (SELECT id FROM identities))",
            params![sealed,h.id,t.host,t.port,t.user,t.pin,h.identity]).map_err(|_|WRITE)?;
        if n != 1 {
            return Err("主机或身份已变化，未保存凭据。");
        }
        Ok(())
    }

    pub fn secret(&self, h: &Host) -> Result<Vec<u8>> {
        self.0
            .query_row(
                "SELECT protected FROM hosts WHERE id=? AND length(protected) BETWEEN 1 AND 65536",
                [h.id],
                |r| r.get(0),
            )
            .map_err(|_| "找不到可用的系统凭据。")
    }

    pub fn replace_pin(&self, old: &Target, new: &Target) -> Result<()> {
        new.validate()?;
        if old.host != new.host || old.port != new.port || old.pin == new.pin {
            return Err("仅允许更新原主机的指纹。");
        }
        let n = self
            .0
            .execute(
                "UPDATE hosts SET pin=?,protected=NULL WHERE address=? AND port=? AND pin=?",
                params![new.pin, old.host, old.port, old.pin],
            )
            .map_err(|_| WRITE)?;
        if n == 0 {
            return Err("原指纹已变化，请重新核对。");
        }
        Ok(())
    }

    pub fn remove(&self, id: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM hosts WHERE id=?1", [id])
            .map_err(|_| WRITE)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample(i: usize) -> Host {
        Host {
            id: 0,
            name: "同名测试".into(),
            target: Target {
                host: format!("node-{i}.invalid"),
                user: "fixture".into(),
                port: 22,
                pin: format!("SHA256:{}", "A".repeat(43)),
            },
            group: format!("分组-{}", i % 10),
            tags: format!("开发 服务-{i:04}"),
            favorite: i % 100 == 0,
            recent: 0,
            identity: None,
            remembered: false,
        }
    }

    #[test]
    fn search_one_thousand_profiles_and_reopen() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.sqlite3");
        let db = Library::open(&path).unwrap();
        for i in 0..1000 {
            db.save(&sample(i), false).unwrap();
        }
        db.used(201).unwrap();
        drop(db);
        let db = Library::open(&path).unwrap();
        let hosts = db.hosts().unwrap();
        assert_eq!(hosts.len(), 1000);
        assert_eq!(
            hosts
                .iter()
                .filter(|h| h.matches("", Filter::Favorites))
                .count(),
            10
        );
        let hits: Vec<_> = hosts
            .iter()
            .filter(|h| h.matches("同名 分组-0 服务-0200", Filter::Recent))
            .collect();
        assert_eq!(hits.len(), 1);
        assert_eq!(
            hits[0].label(),
            format!("{}@{}:22", "fixture", "node-200.invalid")
        );
        let mut edited = hits[0].clone();
        edited.name = "改名".into();
        db.save(&edited, false).unwrap();
        db.remove(200).unwrap();
        let list = db.hosts().unwrap();
        assert_eq!(list.len(), 999);
        assert!(
            list.iter()
                .any(|h| h.id == 201 && h.name == "改名" && h.favorite && h.recent > 0)
        );
    }

    #[test]
    fn bad_database_and_pin_conflict_do_not_overwrite_data() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("test.sqlite3");
        std::fs::write(&path, b"not a database").unwrap();
        assert!(Library::open(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), b"not a database");
        let db = Library::memory();
        let mut h = sample(1);
        db.save(&h, false).unwrap();
        h.target.host = h.target.host.to_uppercase();
        h.target.pin = format!("SHA256:{}", "B".repeat(43));
        assert!(db.save(&h, false).is_err());
        assert_eq!(db.hosts().unwrap().len(), 1);
    }

    #[test]
    fn protected_credentials_reopen_and_reject_mismatched_target() {
        use crate::vault;
        let temp = tempfile::tempdir().unwrap();
        let path = temp.path().join("library.sqlite3");
        let db = Library::open(&path).unwrap();
        let mut h = sample(3);
        h.id = db.save(&h, false).unwrap();
        assert!(!db.hosts().unwrap()[0].remembered);
        let value = "synthetic-window-fixture";
        let sealed = vault::seal(&h, value).unwrap();
        db.store_secret(&h, Some(&sealed)).unwrap();
        drop(db);
        let raw = std::fs::read(&path).unwrap();
        assert!(!raw.windows(value.len()).any(|a| a == value.as_bytes()));
        let db = Library::open(&path).unwrap();
        let mut h = db.hosts().unwrap().pop().unwrap();
        assert!(h.remembered);
        assert!(vault::open(&h, &db.secret(&h).unwrap()).unwrap() == value);
        let mut broken = sealed.clone();
        broken.truncate(10);
        assert!(vault::open(&h, &broken).is_err());
        let mut changed = h.target.clone();
        changed.pin = format!("SHA256:{}", "B".repeat(43));
        db.replace_pin(&h.target, &changed).unwrap();
        h.target = changed;
        assert!(vault::open(&h, &sealed).is_err());
        assert!(!db.hosts().unwrap()[0].remembered);
    }

    #[test]
    fn deleting_an_identity_requires_current_list_and_preserves_hosts() {
        let db = Library::memory();
        let id = db.create_identity("临时身份", "fixture", "").unwrap();
        let mut a = sample(1);
        let mut b = sample(2);
        a.identity = Some(id);
        b.identity = Some(id);
        a.id = db.save(&a, false).unwrap();
        b.id = db.save(&b, false).unwrap();
        db.store_secret(&a, Some(&[1, 2, 3])).unwrap();
        assert!(db.remove_identity(id, &[a.id]).is_err());
        assert_eq!(db.identities().unwrap().len(), 1);
        db.remove_identity(id, &[a.id, b.id]).unwrap();
        let rows = db.hosts().unwrap();
        assert_eq!(rows.len(), 2);
        assert!(rows.iter().all(|h| h.identity == Some(id) && !h.remembered));
        assert!(db.save(&a, false).is_err());
        let other = db.create_identity("新身份", "fixture", "").unwrap();
        assert_ne!(id, other);
        a.identity = Some(other);
        b.identity = None;
        db.save(&a, false).unwrap();
        db.save(&b, false).unwrap();
        assert!(db.hosts().unwrap().iter().all(|h| h.identity != Some(id)));
    }
}
