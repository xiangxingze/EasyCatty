//! Non-secret host profiles. Only an explicit Save creates a record.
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
        if !exists {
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
        } else {
            let app: i32 = db
                .query_row("PRAGMA application_id", [], |r| r.get(0))
                .map_err(|_| READ)?;
            let version: i32 = db
                .query_row("PRAGMA user_version", [], |r| r.get(0))
                .map_err(|_| READ)?;
            if app != 1162040321 || version != 1 {
                return Err(READ);
            }
        }
        Ok(Self(db))
    }

    pub fn hosts(&self) -> Result<Vec<Host>> {
        let mut statement = self
            .0
            .prepare(
                "SELECT id,name,address,port,username,pin,group_name,tags,favorite,recent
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
        let values = params![
            h.name, t.host, t.port, t.user, t.pin, h.group, h.tags, h.favorite, h.id
        ];
        let id = if h.id == 0 {
            tx.execute(
                "INSERT INTO hosts(name,address,port,username,pin,group_name,tags,favorite)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8)",
                &values[..8],
            )
            .map_err(|_| WRITE)?;
            tx.last_insert_rowid()
        } else {
            let changed = tx
                .execute(
                    "UPDATE hosts SET name=?1,address=?2,port=?3,username=?4,pin=?5,
                 group_name=?6,tags=?7,favorite=?8 WHERE id=?9",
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
}
