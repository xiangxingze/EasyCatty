//! Portable profiles are a whitelist, not a copy of the credentials database.
use super::*;
use serde::{Deserialize, Serialize};
use std::io::{Read, Write};

const LIMIT: u64 = 16 * 1024 * 1024;
const INVALID: &str = "不是有效的 EasyCatty 配置，或文件超过 16 MiB。";
const EXISTS: &str = "文件已存在或无法写入，请先移走旧文件并检查磁盘空间。";

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Backup {
    easycatty: u8,
    hosts: Vec<Profile>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    name: String,
    target: Target,
    group: String,
    tags: String,
    favorite: bool,
    rebind: bool,
}

pub(crate) fn write_new(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut tmp =
        tempfile::NamedTempFile::new_in(path.parent().ok_or(WRITE)?).map_err(|_| WRITE)?;
    tmp.write_all(bytes)
        .and_then(|_| tmp.as_file().sync_all())
        .map_err(|_| WRITE)?;
    tmp.persist_noclobber(path).map_err(|_| EXISTS)?;
    Ok(())
}

impl Library {
    pub fn export(&self, path: &Path) -> Result<()> {
        let hosts: Vec<_> = self
            .hosts()?
            .into_iter()
            .map(|h| Profile {
                name: h.name,
                target: h.target,
                group: h.group,
                tags: h.tags,
                favorite: h.favorite,
                rebind: h.identity.is_some() || h.remembered,
            })
            .collect();
        if hosts.is_empty() {
            return Err("没有可备份的主机。");
        }
        let data = serde_json::to_vec_pretty(&Backup {
            easycatty: 1,
            hosts,
        })
        .map_err(|_| WRITE)?;
        if data.len() as u64 > LIMIT {
            return Err("配置超过 16 MiB，未写入。");
        }
        write_new(path, &data)
    }

    pub fn import(&self, path: &Path) -> Result<()> {
        let file =
            std::fs::File::open(path).map_err(|_| "无法打开 hosts.json，请检查文件位置。")?;
        let mut data = vec![];
        file.take(LIMIT + 1)
            .read_to_end(&mut data)
            .map_err(|_| INVALID)?;
        if data.len() as u64 > LIMIT {
            return Err(INVALID);
        }
        let backup: Backup = serde_json::from_slice(&data).map_err(|_| INVALID)?;
        if backup.easycatty != 1 || backup.hosts.is_empty() {
            return Err(INVALID);
        }
        let tx = self.0.unchecked_transaction().map_err(|_| WRITE)?;
        if tx
            .query_row("SELECT EXISTS(SELECT 1 FROM hosts)", [], |r| {
                r.get::<_, bool>(0)
            })
            .map_err(|_| READ)?
        {
            return Err("只允许恢复到空主机库，未覆盖任何记录。");
        }
        for p in backup.hosts {
            if [&p.name, &p.group, &p.tags]
                .iter()
                .any(|s| s.chars().any(char::is_control))
            {
                return Err(INVALID);
            }
            let id = self.write_host(&Host {
                id: 0,
                name: p.name,
                target: p.target,
                group: p.group,
                tags: p.tags,
                favorite: p.favorite,
                recent: 0,
                identity: None,
                remembered: false,
                jump_host: None,
            })?;
            if p.rebind {
                // Auto-generated identity IDs start at 1. Never reuse a foreign ID.
                tx.execute("UPDATE hosts SET identity_id=0 WHERE id=?", [id])
                    .map_err(|_| WRITE)?;
            }
        }
        tx.commit().map_err(|_| WRITE)
    }
}
