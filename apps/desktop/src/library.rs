//! Profile metadata and DPAPI-protected credentials. No plaintext secret fields.
use protocol::Target;
use rusqlite::{Connection, OptionalExtension, params};
use std::path::Path;
#[path = "backup.rs"]
mod backup;
pub(crate) use backup::write_new;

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
    pub jump_host: Option<i64>,
}

#[derive(Clone)]
pub struct Identity {
    pub id: i64,
    pub name: String,
    pub user: String,
    pub key_path: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct Snippet {
    pub id: i64,
    pub name: String,
    pub category: String,
    pub command: String,
}

#[derive(Clone, PartialEq, Eq)]
pub struct SavedTunnel {
    pub id: i64,
    pub name: String,
    pub rule: protocol::tunnels::Rule,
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
    pub fn local_dir() -> Result<std::path::PathBuf> {
        let root = std::env::var_os("LOCALAPPDATA")
            .map(std::path::PathBuf::from)
            .filter(|p| p.is_absolute())
            .ok_or(READ)?;
        let dir = root.join("EasyCatty");
        std::fs::create_dir_all(&dir).map_err(|_| WRITE)?;
        Ok(dir)
    }

    pub fn local() -> Result<Self> {
        Self::open(&Self::local_dir()?.join("library.sqlite3"))
    }

    pub fn open(path: &Path) -> Result<Self> {
        if !path.try_exists().map_err(|_| READ)? {
            // Never replace an interrupted database with an empty one.
            for suffix in ["-journal", "-wal", "-shm"] {
                let mut sidecar = path.as_os_str().to_owned();
                sidecar.push(suffix);
                if Path::new(&sidecar).try_exists().map_err(|_| READ)? {
                    return Err(READ);
                }
            }
            let tmp = tempfile::NamedTempFile::new_in(path.parent().ok_or(WRITE)?)
                .map_err(|_| WRITE)?
                .into_temp_path();
            Self::create(&Connection::open(&tmp).map_err(|_| WRITE)?)?;
            tmp.persist_noclobber(path).map_err(|_| WRITE)?;
        }
        let db = Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
            .map_err(|_| READ)?;
        let app: i32 = db
            .query_row("PRAGMA application_id", [], |r| r.get(0))
            .map_err(|_| READ)?;
        let version: i32 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| READ)?;
        if app != 1162040321 || !matches!(version, 1 | 2 | 3 | 4) {
            return Err(READ);
        }
        if version < 4 {
            Self::migrate(&db, path)?.commit().map_err(|_| WRITE)?;
        }
        Ok(Self(db))
    }

    #[cfg(test)]
    pub fn memory() -> Self {
        let db = Connection::open_in_memory().unwrap();
        Self::create(&db).unwrap();
        Self(db)
    }

    const SCHEMA_V1: &str = "CREATE TABLE hosts (
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL, address TEXT COLLATE NOCASE NOT NULL,
        port INTEGER NOT NULL CHECK(port BETWEEN 1 AND 65535),
        username TEXT NOT NULL, pin TEXT NOT NULL,
        group_name TEXT NOT NULL, tags TEXT NOT NULL,
        favorite INTEGER NOT NULL, recent INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX host_address ON hosts(address,port);
    PRAGMA application_id = 1162040321;
    PRAGMA user_version = 1;";

    const UPGRADE: &str = "CREATE TABLE identities(
        id INTEGER PRIMARY KEY AUTOINCREMENT, name TEXT NOT NULL UNIQUE,
        username TEXT NOT NULL, key_path TEXT NOT NULL
    );
    ALTER TABLE hosts ADD COLUMN identity_id INTEGER;
    ALTER TABLE hosts ADD COLUMN protected BLOB;
    PRAGMA user_version = 2;";

    const UPGRADE_V3: &str = "CREATE TABLE snippets(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        category TEXT NOT NULL DEFAULT '',
        command TEXT NOT NULL
    );
    PRAGMA user_version = 3;";

    const UPGRADE_V4: &str = "CREATE TABLE tunnel_rules(
        id INTEGER PRIMARY KEY AUTOINCREMENT,
        name TEXT NOT NULL,
        mode TEXT NOT NULL,
        bind_host TEXT NOT NULL,
        bind_port INTEGER NOT NULL,
        target_host TEXT NOT NULL,
        target_port INTEGER NOT NULL
    );
    ALTER TABLE hosts ADD COLUMN jump_host_id INTEGER;
    PRAGMA user_version = 4;";

    fn create(db: &Connection) -> Result<()> {
        let tx = db.unchecked_transaction().map_err(|_| WRITE)?;
        tx.execute_batch(Self::SCHEMA_V1).map_err(|_| WRITE)?;
        tx.execute_batch(Self::UPGRADE).map_err(|_| WRITE)?;
        tx.execute_batch(Self::UPGRADE_V3).map_err(|_| WRITE)?;
        tx.execute_batch(Self::UPGRADE_V4).map_err(|_| WRITE)?;
        tx.commit().map_err(|_| WRITE)
    }

    fn migrate<'a>(db: &'a Connection, path: &Path) -> Result<rusqlite::Transaction<'a>> {
        const BACKUP: &str = "迁移前备份失败，请检查磁盘空间和权限后重试。";
        let version: i32 = db
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .map_err(|_| READ)?;
        let tmp = tempfile::Builder::new()
            .prefix("before-migration-")
            .suffix(".sqlite3")
            .tempfile_in(path.parent().ok_or(BACKUP)?)
            .map_err(|_| BACKUP)?
            .into_temp_path();
        db.backup(rusqlite::MAIN_DB, &tmp, None::<fn(_)>)
            .map_err(|_| BACKUP)?;
        let copy = Connection::open_with_flags(&tmp, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .map_err(|_| BACKUP)?;
        let check: String = copy
            .query_row("PRAGMA quick_check", [], |r| r.get(0))
            .map_err(|_| BACKUP)?;
        if check != "ok" {
            return Err(BACKUP);
        }
        drop(copy);
        tmp.keep().map_err(|_| BACKUP)?;
        let tx = db.unchecked_transaction().map_err(|_| WRITE)?;
        if version < 2 {
            tx.execute_batch(Self::UPGRADE).map_err(|_| WRITE)?;
        }
        if version < 3 {
            tx.execute_batch(Self::UPGRADE_V3).map_err(|_| WRITE)?;
        }
        if version < 4 {
            tx.execute_batch(Self::UPGRADE_V4).map_err(|_| WRITE)?;
        }
        Ok(tx)
    }

    pub fn hosts(&self) -> Result<Vec<Host>> {
        let mut statement = self
            .0
            .prepare(
                "SELECT id,name,address,port,username,pin,group_name,tags,favorite,recent,identity_id,protected IS NOT NULL,jump_host_id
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
                    jump_host: row.get(12)?,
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
                "SELECT 1 FROM hosts WHERE address=?1 AND port=?2 AND pin<>'' AND pin<>?3 LIMIT 1",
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

    // Never overwrite an existing pin during first contact, including concurrent edits.
    pub fn trust_first_key(&self, t: &Target) -> Result<()> {
        t.validate()?;
        let tx = self.0.unchecked_transaction().map_err(|_| WRITE)?;
        self.check_pin(t)?;
        self.fill_missing_pins(t)?;
        tx.commit().map_err(|_| WRITE)
    }

    fn fill_missing_pins(&self, t: &Target) -> Result<()> {
        self.0
            .execute(
                "UPDATE hosts SET pin=?,protected=NULL WHERE address=? AND port=? AND pin=''",
                params![t.pin, t.host, t.port],
            )
            .map_err(|_| WRITE)?;
        Ok(())
    }

    pub fn save(&self, h: &Host, mark_recent: bool) -> Result<i64> {
        let tx = self.0.unchecked_transaction().map_err(|_| WRITE)?;
        let id = self.write_host(h)?;
        if mark_recent {
            self.used(id)?;
        }
        tx.commit().map_err(|_| WRITE)?;
        Ok(id)
    }

    fn write_host(&self, h: &Host) -> Result<i64> {
        let tx = &self.0;
        let t = &h.target;
        t.validate_profile()?;
        if h.name.trim().is_empty()
            || h.name.len() > 256
            || h.group.len() > 256
            || h.tags.len() > 1024
        {
            return Err("请填写主机名称，并检查名称、分组和标签的长度。");
        }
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
        if let Some(jump_id) = h.jump_host {
            if h.id != 0 && jump_id == h.id {
                return Err("主机不能将自身设为跳板机。");
            }
        }
        let values = params![
            h.name,
            t.host,
            t.port,
            t.user,
            t.pin,
            h.group,
            h.tags,
            h.favorite,
            h.identity,
            h.jump_host,
            h.id
        ];
        let id = if h.id == 0 {
            tx.execute(
                "INSERT INTO hosts(name,address,port,username,pin,group_name,tags,favorite,identity_id,jump_host_id)
                 VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10)",
                &values[..10],
            )
            .map_err(|_| WRITE)?;
            tx.last_insert_rowid()
        } else {
            let changed = tx
                .execute(
                    "UPDATE hosts SET name=?1,address=?2,port=?3,username=?4,pin=?5,
                 group_name=?6,tags=?7,favorite=?8,identity_id=?9,jump_host_id=?10,
                 protected=CASE WHEN address COLLATE BINARY=?2 AND port=?3 AND username=?4
                    AND pin=?5 AND identity_id IS ?9 THEN protected END WHERE id=?11",
                    values,
                )
                .map_err(|_| WRITE)?;
            if changed != 1 {
                return Err("主机已被删除，请刷新主机库。");
            }
            h.id
        };
        // All saved accounts at this endpoint share the host key.
        if !t.pin.is_empty() {
            self.fill_missing_pins(t)?;
        }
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
        if sealed.is_some() {
            t.validate()?;
        }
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
        old.validate()?;
        new.validate()?;
        if !old.host.eq_ignore_ascii_case(&new.host) || old.port != new.port || old.pin == new.pin {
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
        let _ = self.0.execute(
            "UPDATE hosts SET jump_host_id=NULL WHERE jump_host_id=?1",
            [id],
        );
        self.0
            .execute("DELETE FROM hosts WHERE id=?1", [id])
            .map_err(|_| WRITE)?;
        Ok(())
    }

    pub fn snippets(&self) -> Result<Vec<Snippet>> {
        let mut q = self
            .0
            .prepare(
                "SELECT id,name,category,command FROM snippets
                 ORDER BY category COLLATE NOCASE,name COLLATE NOCASE,id",
            )
            .map_err(|_| READ)?;
        q.query_map([], |r| {
            Ok(Snippet {
                id: r.get(0)?,
                name: r.get(1)?,
                category: r.get(2)?,
                command: r.get(3)?,
            })
        })
        .map_err(|_| READ)?
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| READ)
    }

    pub fn save_snippet(&self, id: i64, name: &str, category: &str, command: &str) -> Result<i64> {
        let name = name.trim();
        let category = category.trim();
        let command = command.replace("\r\n", "\n").replace('\r', "\n");
        if name.is_empty() || name.len() > 128 {
            return Err("请填写 1–128 字节的片段名称。");
        }
        if category.len() > 64 {
            return Err("分组名称不能超过 64 字节。");
        }
        if command.trim().is_empty()
            || command.len() > 16_384
            || command
                .chars()
                .any(|c| c.is_control() && !matches!(c, '\n' | '\t'))
        {
            return Err("请填写有效的命令内容（不超过 16 KiB，不含非法控制字符）。");
        }
        if id == 0 {
            self.0
                .execute(
                    "INSERT INTO snippets(name,category,command) VALUES(?1,?2,?3)",
                    params![name, category, command],
                )
                .map_err(|_| WRITE)?;
            Ok(self.0.last_insert_rowid())
        } else {
            let n = self
                .0
                .execute(
                    "UPDATE snippets SET name=?1,category=?2,command=?3 WHERE id=?4",
                    params![name, category, command, id],
                )
                .map_err(|_| WRITE)?;
            if n == 0 {
                return Err("未找到要更新的命令片段。");
            }
            Ok(id)
        }
    }

    pub fn remove_snippet(&self, id: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM snippets WHERE id=?1", [id])
            .map_err(|_| WRITE)?;
        Ok(())
    }

    pub fn tunnel_rules(&self) -> Result<Vec<SavedTunnel>> {
        let mut q = self
            .0
            .prepare(
                "SELECT id,name,mode,bind_host,bind_port,target_host,target_port
                 FROM tunnel_rules ORDER BY name COLLATE NOCASE,id",
            )
            .map_err(|_| READ)?;
        q.query_map([], |r| {
            let mode_str: String = r.get(2)?;
            let mode = protocol::tunnels::Mode::from_str(&mode_str)
                .unwrap_or(protocol::tunnels::Mode::Local);
            Ok(SavedTunnel {
                id: r.get(0)?,
                name: r.get(1)?,
                rule: protocol::tunnels::Rule {
                    mode,
                    bind_host: r.get(3)?,
                    bind_port: r.get(4)?,
                    target_host: r.get(5)?,
                    target_port: r.get(6)?,
                },
            })
        })
        .map_err(|_| READ)?
        .collect::<rusqlite::Result<_>>()
        .map_err(|_| READ)
    }

    pub fn save_tunnel_rule(
        &self,
        id: i64,
        name: &str,
        rule: &protocol::tunnels::Rule,
    ) -> Result<i64> {
        let name = name.trim();
        if name.is_empty() || name.len() > 128 {
            return Err("请填写 1–128 字节的规则名称。");
        }
        rule.validate()?;
        let (target_host, target_port) = if rule.mode == protocol::tunnels::Mode::Dynamic {
            ("", 0u16)
        } else {
            (rule.target_host.as_str(), rule.target_port)
        };
        if id == 0 {
            self.0
                .execute(
                    "INSERT INTO tunnel_rules(name,mode,bind_host,bind_port,target_host,target_port)
                     VALUES(?1,?2,?3,?4,?5,?6)",
                    params![
                        name,
                        rule.mode.as_str(),
                        rule.bind_host,
                        rule.bind_port,
                        target_host,
                        target_port
                    ],
                )
                .map_err(|_| WRITE)?;
            Ok(self.0.last_insert_rowid())
        } else {
            let n = self
                .0
                .execute(
                    "UPDATE tunnel_rules SET name=?1,mode=?2,bind_host=?3,bind_port=?4,
                     target_host=?5,target_port=?6 WHERE id=?7",
                    params![
                        name,
                        rule.mode.as_str(),
                        rule.bind_host,
                        rule.bind_port,
                        target_host,
                        target_port,
                        id
                    ],
                )
                .map_err(|_| WRITE)?;
            if n == 0 {
                return Err("未找到要更新的转发规则。");
            }
            Ok(id)
        }
    }

    pub fn remove_tunnel_rule(&self, id: i64) -> Result<()> {
        self.0
            .execute("DELETE FROM tunnel_rules WHERE id=?1", [id])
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
            jump_host: None,
        }
    }

    #[test]
    fn first_pin_is_shared_by_endpoint_but_cannot_overwrite_existing_trust() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("trust.sqlite3");
        let db = Library::open(&path).unwrap();
        let mut h = sample(1);
        let mut accepted = h.target.clone();
        h.target.pin.clear();
        h.id = db.save(&h, false).unwrap();
        assert!(db.store_secret(&h, Some(b"untrusted")).is_err());
        h.id = 0;
        h.target.user = "other".into();
        db.save(&h, false).unwrap();
        h.target.port = 2222;
        db.save(&h, false).unwrap();
        db.trust_first_key(&accepted).unwrap();
        accepted.pin = format!("SHA256:{}", "B".repeat(43));
        assert!(db.trust_first_key(&accepted).is_err());
        drop(db);
        let rows = Library::open(&path).unwrap().hosts().unwrap();
        assert_eq!(
            rows.iter()
                .filter(|h| h.target.pin == sample(1).target.pin)
                .count(),
            2
        );
        assert!(
            rows.iter()
                .any(|h| h.target.port == 2222 && h.target.pin.is_empty())
        );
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
    fn interrupted_migration_and_full_disk_keep_v1_recoverable() {
        use std::process::Command;
        let name = "migration-test.sqlite3";
        if std::env::var_os("EC_TEST_MIGRATION_CHILD").is_some() {
            // Exit mid-transaction without running destructors, as on a hard stop.
            let db = Connection::open_with_flags(name, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)
                .unwrap();
            let _tx = Library::migrate(&db, &std::env::current_dir().unwrap().join(name)).unwrap();
            std::process::exit(73);
        }
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join(name);
        let db = Connection::open(&path).unwrap();
        db.execute_batch(Library::SCHEMA_V1).unwrap();
        let h = sample(0);
        db.execute(
            "INSERT INTO hosts(name,address,port,username,pin,group_name,tags,favorite)
            VALUES(?,?,?,?,?,?,?,?)",
            params![
                h.name,
                h.target.host,
                h.target.port,
                h.target.user,
                h.target.pin,
                h.group,
                h.tags,
                h.favorite
            ],
        )
        .unwrap();
        drop(db);
        let code = Command::new(std::env::current_exe().unwrap())
            .current_dir(dir.path())
            .env("EC_TEST_MIGRATION_CHILD", "yes")
            .args(["--exact", std::thread::current().name().unwrap()])
            .status()
            .unwrap();
        assert_eq!(code.code(), Some(73));
        let snapshot = std::fs::read_dir(dir.path())
            .unwrap()
            .flatten()
            .find(|e| {
                e.file_name()
                    .to_string_lossy()
                    .starts_with("before-migration-")
            })
            .unwrap()
            .path();
        let check = |db: &Connection| {
            assert_eq!(
                db.query_row("PRAGMA user_version", [], |r| r.get::<_, i32>(0))
                    .unwrap(),
                1
            );
            assert_eq!(
                db.query_row("SELECT name FROM hosts", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                h.name
            );
            assert_eq!(
                db.query_row("PRAGMA integrity_check", [], |r| r.get::<_, String>(0))
                    .unwrap(),
                "ok"
            );
        };
        check(&Connection::open(&snapshot).unwrap());
        let db = Connection::open(&path).unwrap();
        check(&db);
        // Prevent SQLite allocating a single additional page, without filling the drive.
        let pages: i64 = db.query_row("PRAGMA page_count", [], |r| r.get(0)).unwrap();
        db.pragma_update(None, "max_page_count", pages).unwrap();
        assert!(matches!(Library::migrate(&db, &path), Err(WRITE)));
        check(&db);
        drop(db);
        for src in [&path, &snapshot] {
            let restored = Library::open(src).unwrap();
            let rows = restored.hosts().unwrap();
            assert_eq!(rows.len(), 1);
            assert!(rows[0].target == h.target && rows[0].favorite);
        }
        let missing = dir.path().join("missing.sqlite3");
        std::fs::write(dir.path().join("missing.sqlite3-journal"), b"fixture").unwrap();
        assert!(Library::open(&missing).is_err() && !missing.exists());
    }

    #[test]
    fn portable_backup_excludes_credentials_and_never_reuses_identity_ids() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts.json");
        let db = Library::open(&dir.path().join("source.sqlite3")).unwrap();
        let key = dir.path().join("not-exported.key");
        let identity = db
            .create_identity("local-only", "fixture", key.to_str().unwrap())
            .unwrap();
        let mut h = sample(0);
        h.identity = Some(identity);
        h.id = db.save(&h, true).unwrap();
        let value = "synthetic-nonportable-value";
        let blob = crate::vault::seal(&h, value).unwrap();
        db.store_secret(&h, Some(&blob)).unwrap();
        db.save(&sample(1), false).unwrap();
        db.export(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let json = std::str::from_utf8(&bytes).unwrap();
        for private in [
            value,
            "protected",
            "local-only",
            "not-exported.key",
            "key_path",
            "identity_id",
        ] {
            assert!(!json.contains(private));
        }
        assert!(!bytes.windows(blob.len()).any(|b| b == blob));
        db.remove(h.id).unwrap();
        assert!(db.export(&path).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), bytes);

        let new_path = dir.path().join("destination.sqlite3");
        let other = Library::open(&new_path).unwrap();
        assert_eq!(
            identity,
            other.create_identity("unrelated", "fixture", "").unwrap()
        );
        let bad = dir.path().join("bad.json");
        for invalid in [
            json.replace("node-1.invalid", "bad address"),
            json.replace("node-1.invalid", "node-0.invalid").replacen(
                &h.target.pin,
                &format!("SHA256:{}", "B".repeat(43)),
                1,
            ),
            json.replace("\"easycatty\": 1", "\"easycatty\": 2"),
        ] {
            std::fs::write(&bad, invalid).unwrap();
            assert!(other.import(&bad).is_err());
            assert!(other.hosts().unwrap().is_empty());
        }
        other.import(&path).unwrap();
        assert!(other.import(&path).is_err());
        drop(other);
        let other = Library::open(&new_path).unwrap();
        let rows = other.hosts().unwrap();
        assert_eq!(rows.len(), 2);
        let mut restored = rows[0].clone();
        assert!(
            restored.target == h.target
                && restored.favorite
                && restored.group == h.group
                && restored.tags == h.tags
        );
        assert_eq!(restored.identity, Some(0));
        assert!(!restored.remembered && other.secret(&restored).is_err());
        assert_eq!(rows[1].identity, None);
        assert!(other.save(&restored, false).is_err());
        restored.identity = Some(identity);
        other.save(&restored, false).unwrap();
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

    #[test]
    fn snippets_crud_and_v2_migration_preserve_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v2.sqlite3");
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(Library::SCHEMA_V1).unwrap();
        raw.execute_batch(Library::UPGRADE).unwrap();
        drop(raw);

        let db = Library::open(&path).unwrap();
        assert!(db.snippets().unwrap().is_empty());
        let id = db
            .save_snippet(0, "查看监听端口", "网络", "ss -tulpn")
            .unwrap();
        let list = db.snippets().unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, id);
        assert_eq!(list[0].command, "ss -tulpn");

        db.save_snippet(id, "查看监听端口", "系统", "netstat -ano")
            .unwrap();
        assert_eq!(db.snippets().unwrap()[0].command, "netstat -ano");
        assert!(db.save_snippet(0, "", "", "echo hi").is_err());
        db.remove_snippet(id).unwrap();
        assert!(db.snippets().unwrap().is_empty());
    }

    #[test]
    fn tunnel_rules_and_jump_host_persist_across_v3_migration() {
        use protocol::tunnels::{Mode, Rule};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("v3.sqlite3");
        let raw = Connection::open(&path).unwrap();
        raw.execute_batch(Library::SCHEMA_V1).unwrap();
        raw.execute_batch(Library::UPGRADE).unwrap();
        raw.execute_batch(Library::UPGRADE_V3).unwrap();
        drop(raw);

        let db = Library::open(&path).unwrap();
        let jump_id = db.save(&sample(1), false).unwrap();
        let mut inner = sample(2);
        inner.jump_host = Some(jump_id);
        let inner_id = db.save(&inner, false).unwrap();
        assert_eq!(
            db.hosts()
                .unwrap()
                .into_iter()
                .find(|h| h.id == inner_id)
                .unwrap()
                .jump_host,
            Some(jump_id)
        );
        let rule = Rule {
            mode: Mode::Local,
            bind_host: "127.0.0.1".into(),
            bind_port: 18080,
            target_host: "127.0.0.1".into(),
            target_port: 8080,
        };
        let tid = db.save_tunnel_rule(0, "本地 Web 映射", &rule).unwrap();
        assert_eq!(db.tunnel_rules().unwrap().len(), 1);
        assert_eq!(db.tunnel_rules().unwrap()[0].rule, rule);
        db.remove_tunnel_rule(tid).unwrap();
        assert!(db.tunnel_rules().unwrap().is_empty());
    }
}
