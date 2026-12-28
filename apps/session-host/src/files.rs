use crate::ssh::Transport;
use protocol::files::{Browse, Entry, Folder, Problem, Side, child};
use russh_sftp::{client::error::Error, protocol::StatusCode};
use std::{
    fs, io,
    os::windows::fs::MetadataExt,
    path::{Component, Path, Prefix},
    time::Duration,
};

pub fn local_error(err: io::Error) -> Problem {
    match err.kind() {
        io::ErrorKind::NotFound => Problem::Missing,
        io::ErrorKind::AlreadyExists => Problem::Exists,
        io::ErrorKind::PermissionDenied => Problem::Permission,
        io::ErrorKind::StorageFull => Problem::Full,
        _ => Problem::Io,
    }
}

pub fn remote_error(err: Error) -> Problem {
    match err {
        Error::Status(status) => match status.status_code {
            StatusCode::NoSuchFile => Problem::Missing,
            StatusCode::PermissionDenied => Problem::Permission,
            StatusCode::ConnectionLost | StatusCode::NoConnection => Problem::Disconnected,
            StatusCode::OpUnsupported => Problem::Unavailable,
            StatusCode::Failure
                if status
                    .error_message
                    .to_ascii_lowercase()
                    .contains("no space left") =>
            {
                Problem::Full
            }
            _ => Problem::Io,
        },
        Error::Timeout | Error::IO(_) => Problem::Disconnected,
        _ => Problem::Io,
    }
}

// A remote name must never become a path, alternate stream or Windows device.
pub fn safe_name(name: &str) -> bool {
    let stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end()
        .to_ascii_uppercase();
    !name.is_empty()
        && name.len() <= 1024
        && !name.ends_with([' ', '.'])
        && !name.contains(['/', '\\', ':', '*', '?', '"', '<', '>', '|'])
        && !name
            .chars()
            .any(|c| c.is_control() || matches!(c,'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'))
        && !matches!(
            stem.as_str(),
            "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$"
        )
        && !((stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.chars().count() == 4
            && stem.ends_with(|c: char| c.is_ascii_digit() || matches!(c, '¹' | '²' | '³')))
}

pub fn local_folder(path: &str) -> Result<&Path, Problem> {
    let root = Path::new(path);
    if path.len() > 4096
        || !root.is_absolute()
        || !matches!(root.components().next(),Some(Component::Prefix(p)) if matches!(p.kind(),Prefix::Disk(_)))
    {
        return Err(Problem::Invalid);
    }
    for part in root.components().skip(2) {
        match part {
            Component::Normal(name) if safe_name(name.to_str().ok_or(Problem::Invalid)?) => {}
            _ => return Err(Problem::Invalid),
        }
    }
    for dir in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(dir).map_err(local_error)?;
        if !meta.is_dir() || meta.file_attributes() & 0x400 != 0 {
            return Err(Problem::Invalid);
        }
    }
    Ok(root)
}

pub fn remote_folder(path: &str) -> bool {
    path.starts_with('/')
        && path.len() <= 4096
        && !path.chars().any(char::is_control)
        && !path.split('/').any(|p| matches!(p, "." | ".."))
}

fn local(req: Browse) -> Result<Folder, Problem> {
    let path = local_folder(&req.path)?;
    if let Some(name) = req.create {
        fs::create_dir(path.join(name)).map_err(local_error)?;
    }
    let mut entries = vec![];
    for entry in fs::read_dir(path).map_err(local_error)? {
        let entry = entry.map_err(local_error)?;
        let Ok(name) = entry.file_name().into_string() else {
            continue;
        };
        if !safe_name(&name) {
            continue;
        }
        let meta = entry.metadata().map_err(local_error)?;
        if meta.file_attributes() & 0x400 != 0 || !(meta.is_dir() || meta.is_file()) {
            continue;
        }
        entries.push(Entry {
            name,
            dir: meta.is_dir(),
            size: meta.len(),
        });
        if entries.len() > 2000 {
            return Err(Problem::TooMany);
        }
    }
    Ok(Folder {
        path: req.path,
        entries,
    })
}

async fn remote(link: Transport, req: Browse) -> Result<Folder, Problem> {
    if req.path != "." && !remote_folder(&req.path) {
        return Err(Problem::Invalid);
    }
    let sftp = link.sftp().await?;
    let path = sftp.canonicalize(req.path).await.map_err(remote_error)?;
    if !remote_folder(&path) {
        return Err(Problem::Invalid);
    }
    if let Some(name) = req.create {
        sftp.create_dir(child(Side::Remote, &path, &name))
            .await
            .map_err(remote_error)?;
    }
    let mut entries = vec![];
    for entry in sftp.read_dir(path.clone()).await.map_err(remote_error)? {
        let name = entry.file_name();
        let kind = entry.file_type();
        if !(kind.is_dir() || kind.is_file()) || !safe_name(&name) {
            continue;
        }
        entries.push(Entry {
            name,
            dir: kind.is_dir(),
            size: entry.metadata().len(),
        });
        if entries.len() > 2000 {
            return Err(Problem::TooMany);
        }
    }
    Ok(Folder { path, entries })
}

pub async fn browse(link: Transport, req: Browse) -> Result<Folder, Problem> {
    if req.create.as_deref().is_some_and(|n| !safe_name(n)) {
        return Err(Problem::Invalid);
    }
    let mut folder = match req.side {
        Side::Local => tokio::task::spawn_blocking(move || local(req))
            .await
            .map_err(|_| Problem::Io)??,
        Side::Remote => tokio::time::timeout(Duration::from_secs(20), remote(link, req))
            .await
            .map_err(|_| Problem::Disconnected)??,
    };
    folder
        .entries
        .sort_by(|a, b| b.dir.cmp(&a.dir).then_with(|| a.name.cmp(&b.name)));
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_single_portable_components() {
        for s in [
            "",
            "..",
            ".",
            "sub/file",
            "sub\\file",
            "nul.txt",
            "lpt1",
            "COM¹.ext",
            "name:stream",
            "tail.",
            "space ",
            "line\n",
        ] {
            assert!(!safe_name(s))
        }
        assert!(safe_name("测试 1.txt"));
        assert!(safe_name(".config"));
        assert!(!remote_folder("/test/../other"));
        assert!(local_folder("relative").is_err());
    }

    #[test]
    fn local_list_and_create_use_only_the_selected_folder() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("数据 1.txt"), b"abc").unwrap();
        let result = local(Browse {
            ticket: 1,
            side: Side::Local,
            path: tmp.path().to_str().unwrap().to_owned(),
            create: Some("新 文件夹".into()),
        })
        .unwrap();
        assert_eq!(result.entries.len(), 2);
        assert!(
            result
                .entries
                .iter()
                .any(|e| e.dir && e.name == "新 文件夹")
        );
        assert!(
            result
                .entries
                .iter()
                .any(|e| !e.dir && e.name == "数据 1.txt" && e.size == 3)
        );
    }
}
