use crate::ssh::Transport;
use protocol::files::{
    Browse, Entry, FileItem, Folder, FolderAction, Problem, Side, TextFile, child,
};
use russh_sftp::{
    client::{SftpSession, error::Error},
    protocol::{OpenFlags, StatusCode},
};
use std::{
    fs, io,
    path::{Component, Path},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const MAX_EDIT_BYTES: usize = 512 * 1024;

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

// Reject all Windows reparse points, not only symlinks.
pub fn is_link(meta: &fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        meta.file_attributes() & 0x400 != 0
    }
    #[cfg(unix)]
    meta.file_type().is_symlink()
}

pub fn local_folder(path: &str) -> Result<&Path, Problem> {
    let root = Path::new(path);
    if path.len() > 4096 || !root.is_absolute() {
        return Err(Problem::Invalid);
    }
    let mut parts = root.components();
    #[cfg(windows)]
    if !matches!(parts.next(), Some(Component::Prefix(p)) if matches!(p.kind(),std::path::Prefix::Disk(_)))
    {
        return Err(Problem::Invalid);
    }
    if parts.next() != Some(Component::RootDir) {
        return Err(Problem::Invalid);
    }
    for part in parts {
        match part {
            Component::Normal(name) if safe_name(name.to_str().ok_or(Problem::Invalid)?) => {}
            _ => return Err(Problem::Invalid),
        }
    }
    for dir in root.ancestors().collect::<Vec<_>>().into_iter().rev() {
        let meta = fs::symlink_metadata(dir).map_err(local_error)?;
        if !meta.is_dir() || is_link(&meta) {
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

fn split_remote_file(path: &str) -> Result<(&str, &str), Problem> {
    if !remote_folder(path) || path == "/" || path.ends_with('/') {
        return Err(Problem::Invalid);
    }
    let (head, name) = path.rsplit_once('/').ok_or(Problem::Invalid)?;
    if !safe_name(name) {
        return Err(Problem::Invalid);
    }
    let parent = if head.is_empty() { "/" } else { head };
    Ok((parent, name))
}

pub async fn read_remote_text(link: Transport, path: String) -> Result<TextFile, Problem> {
    let (parent, name) = split_remote_file(&path)?;
    let parent = parent.to_owned();
    let name = name.to_owned();
    tokio::time::timeout(Duration::from_secs(20), async move {
        let sftp = link.sftp().await?;
        let canon_parent = sftp.canonicalize(parent).await.map_err(remote_error)?;
        if !remote_folder(&canon_parent) {
            return Err(Problem::Invalid);
        }
        let full = child(Side::Remote, &canon_parent, &name);
        let meta = sftp.symlink_metadata(&full).await.map_err(remote_error)?;
        if !meta.is_regular() {
            return Err(Problem::Invalid);
        }
        if meta.size.unwrap_or(0) > MAX_EDIT_BYTES as u64 {
            return Err(Problem::TooLarge);
        }
        let mut file = sftp.open(&full).await.map_err(remote_error)?;
        let mut bytes = Vec::with_capacity(meta.size.unwrap_or(0) as usize);
        let mut limited = (&mut file).take((MAX_EDIT_BYTES + 1) as u64);
        limited
            .read_to_end(&mut bytes)
            .await
            .map_err(|_| Problem::Io)?;
        if bytes.len() > MAX_EDIT_BYTES {
            return Err(Problem::TooLarge);
        }
        if bytes.contains(&0) {
            return Err(Problem::Binary);
        }
        let content = String::from_utf8(bytes).map_err(|_| Problem::Binary)?;
        Ok(TextFile {
            path: full,
            content,
            mtime: meta.mtime,
        })
    })
    .await
    .map_err(|_| Problem::Disconnected)?
}

pub async fn write_remote_text(
    link: Transport,
    path: String,
    content: String,
    expected_mtime: Option<u32>,
) -> Result<Option<u32>, Problem> {
    if content.len() > MAX_EDIT_BYTES {
        return Err(Problem::TooLarge);
    }
    let (parent, name) = split_remote_file(&path)?;
    let parent = parent.to_owned();
    let name = name.to_owned();
    tokio::time::timeout(Duration::from_secs(20), async move {
        let sftp = link.sftp().await?;
        let canon_parent = sftp.canonicalize(parent).await.map_err(remote_error)?;
        if !remote_folder(&canon_parent) {
            return Err(Problem::Invalid);
        }
        let full = child(Side::Remote, &canon_parent, &name);
        let meta = sftp.symlink_metadata(&full).await.map_err(remote_error)?;
        if !meta.is_regular() {
            return Err(Problem::Invalid);
        }
        if meta.mtime != expected_mtime {
            return Err(Problem::Changed);
        }
        let tmp = child(
            Side::Remote,
            &canon_parent,
            &format!(".easycatty-edit-{:032x}.part", rand::random::<u128>()),
        );
        // A replacement must not expose the original content through a broader default mode.
        let mut attrs = russh_sftp::protocol::FileAttributes::empty();
        attrs.permissions = Some(meta.permissions.unwrap_or(0o600) & 0o777);
        let mut output = sftp
            .open_with_flags_and_attributes(
                tmp.clone(),
                OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                attrs,
            )
            .await
            .map_err(remote_error)?;
        let res = async {
            output
                .write_all(content.as_bytes())
                .await
                .map_err(|_| Problem::Io)?;
            output.flush().await.map_err(|_| Problem::Io)?;
            output.close().await.map_err(|_| Problem::Io)?;
            let written = sftp.symlink_metadata(&tmp).await.map_err(remote_error)?;
            if written.size != Some(content.len() as u64) {
                return Err(Problem::Changed);
            }
            let current = sftp.symlink_metadata(&full).await.map_err(remote_error)?;
            if !current.is_regular()
                || current.size != meta.size
                || current.mtime != expected_mtime
                || current.permissions != meta.permissions
            {
                return Err(Problem::Changed);
            }
            if !sftp.posix_rename(&tmp, &full).await.map_err(remote_error)? {
                return Err(Problem::UnsafeReplace);
            }
            let updated = sftp.symlink_metadata(&full).await.map_err(remote_error)?;
            Ok(updated.mtime)
        }
        .await;
        if res.is_err() {
            let _ = sftp.remove_file(tmp).await;
        }
        res
    })
    .await
    .map_err(|_| Problem::Disconnected)?
}

fn local(req: Browse) -> Result<Folder, Problem> {
    let path = local_folder(&req.path)?;
    if let Some(action) = req.action {
        let FolderAction::NewFolder(name) = action else {
            return Err(Problem::Invalid);
        };
        if !safe_name(&name) {
            return Err(Problem::Invalid);
        }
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
        if is_link(&meta) || !(meta.is_dir() || meta.is_file()) {
            continue;
        }
        entries.push(Entry {
            uid: None,
            gid: None,
            modified: meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64),
            mode: None,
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

fn remote_request_path(path: &str) -> Result<String, Problem> {
    match path {
        "." | "~" | "~/" => Ok(".".into()),
        absolute if remote_folder(absolute) => Ok(absolute.into()),
        // Relative SFTP requests start in the server's login directory.
        home if home.strip_prefix('~').is_some_and(remote_folder) => Ok(format!(".{}", &home[1..])),
        _ => Err(Problem::Invalid),
    }
}

// Publish a complete copy only after verifying the source and temporary file.
async fn copy_remote(sftp: &SftpSession, src: &str, dst: &str) -> Result<(), Problem> {
    let before = sftp.symlink_metadata(src).await.map_err(remote_error)?;
    if !before.is_regular() {
        return Err(Problem::Changed);
    }
    let mut input = sftp.open(src).await.map_err(remote_error)?;
    let (parent, _) = split_remote_file(dst)?;
    let temp = child(
        Side::Remote,
        parent,
        &format!(".easycatty-{:032x}.part", rand::random::<u128>()),
    );
    let mut attrs = russh_sftp::protocol::FileAttributes::empty();
    attrs.permissions = Some(before.permissions.unwrap_or(0o600) & 0o777);
    let mut output = sftp
        .open_with_flags_and_attributes(
            &temp,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
            attrs,
        )
        .await
        .map_err(remote_error)?;
    let result = async {
        let bytes = tokio::io::copy(&mut input, &mut output)
            .await
            .map_err(|_| Problem::Io)?;
        output.close().await.map_err(|_| Problem::Io)?;
        let after = sftp.symlink_metadata(src).await.map_err(remote_error)?;
        let written = sftp.symlink_metadata(&temp).await.map_err(remote_error)?;
        if !after.is_regular()
            || before.size != Some(bytes)
            || after.size != before.size
            || after.mtime != before.mtime
            || written.size != Some(bytes)
        {
            return Err(Problem::Changed);
        }
        sftp.rename(&temp, dst).await.map_err(remote_error)
    }
    .await;
    if result.is_err() {
        let _ = sftp.remove_file(temp).await;
    }
    result
}

// Check the whole selection before changing anything. Parents precede children;
// deletion walks the same list backwards, without following links or invoking a shell.
enum Batch<'a> {
    Delete,
    Paste(&'a str, bool),
    Chmod(u32, bool),
    Rename(&'a str),
}

async fn batch(
    sftp: &SftpSession,
    source: &str,
    items: Vec<FileItem>,
    op: Batch<'_>,
) -> Result<(), Problem> {
    let dest = if let Batch::Paste(path, _) = op {
        Some(path)
    } else {
        None
    };
    let traverse = matches!(
        op,
        Batch::Paste(_, false) | Batch::Delete | Batch::Chmod(_, true)
    );
    if matches!(op,Batch::Chmod(mode, _) if mode>0o777) {
        return Err(Problem::Invalid);
    }
    let mut targets = std::collections::HashSet::new();
    if !remote_folder(source) || items.is_empty() || items.len() > 2000 {
        return Err(Problem::Invalid);
    }
    if dest == Some(source) {
        return Err(Problem::IntoSelf);
    }
    if sftp.canonicalize(source).await.map_err(remote_error)? != source {
        return Err(Problem::Changed);
    }
    let mut plan = Vec::new();
    let mut names = std::collections::HashSet::new();
    for (n, item) in items.into_iter().enumerate() {
        if !safe_name(&item.name) || !names.insert(item.name.clone()) {
            return Err(Problem::Invalid);
        }
        let src = child(Side::Remote, source, &item.name);
        let dst = if let Batch::Rename(pattern) = op {
            let name = protocol::files::renamed(&item, pattern, n);
            if !safe_name(&name) {
                return Err(Problem::Invalid);
            }
            if !targets.insert(name.clone()) {
                return Err(Problem::Exists);
            }
            if name == item.name {
                continue;
            }
            Some(child(Side::Remote, source, &name))
        } else {
            dest.map(|d| child(Side::Remote, d, &item.name))
        };
        if let Some(target) = &dst {
            if item.dir && target.starts_with(&format!("{src}/")) {
                return Err(Problem::IntoSelf);
            }
            match sftp.symlink_metadata(target).await.map_err(remote_error) {
                Ok(_) => return Err(Problem::Exists),
                Err(Problem::Missing) => (),
                Err(e) => return Err(e),
            }
        }
        plan.push((src, dst, item.dir));
    }
    let mut index = 0;
    while index < plan.len() {
        let (src, dst, dir) = plan[index].clone();
        index += 1;
        if !remote_folder(&src) || dst.as_ref().is_some_and(|path| !remote_folder(path)) {
            return Err(Problem::Invalid);
        }
        let meta = sftp.symlink_metadata(&src).await.map_err(remote_error)?;
        if (dir && !meta.is_dir()) || (!dir && !meta.is_regular()) {
            return Err(Problem::Changed);
        }
        if !traverse || !dir {
            continue;
        }
        if sftp.canonicalize(&src).await.map_err(remote_error)? != src {
            return Err(Problem::Changed);
        }
        for entry in sftp.read_dir(&src).await.map_err(remote_error)? {
            let name = entry.file_name();
            if matches!(name.as_str(), "." | "..") {
                continue;
            }
            let kind = entry.file_type();
            if !safe_name(&name) || !(kind.is_dir() || kind.is_file()) {
                return Err(Problem::UnsupportedEntry);
            }
            if plan.len() >= 10_000 {
                return Err(Problem::TooMany);
            }
            plan.push((
                child(Side::Remote, &src, &name),
                dst.as_ref().map(|d| child(Side::Remote, d, &name)),
                kind.is_dir(),
            ));
        }
    }
    if dest.is_none() {
        plan.reverse();
    }
    for (i, (src, dst, dir)) in plan.into_iter().enumerate() {
        let result = async {
            let (parent, _) = split_remote_file(&src)?;
            if sftp.canonicalize(parent).await.map_err(remote_error)? != parent {
                return Err(Problem::Changed);
            }
            if let Some(target) = &dst {
                let (parent, _) = split_remote_file(target)?;
                if sftp.canonicalize(parent).await.map_err(remote_error)? != parent {
                    return Err(Problem::Changed);
                }
            }
            match dst {
                None if matches!(op, Batch::Chmod(..)) => {
                    let Batch::Chmod(mode, _) = op else {
                        unreachable!()
                    };
                    let meta = sftp.symlink_metadata(&src).await.map_err(remote_error)?;
                    if (dir && !meta.is_dir()) || (!dir && !meta.is_regular()) {
                        return Err(Problem::Changed);
                    }
                    let mut attrs = russh_sftp::protocol::FileAttributes::empty();
                    attrs.permissions =
                        Some((meta.permissions.ok_or(Problem::Unavailable)? & 0o7000) | mode);
                    sftp.set_metadata(src, attrs).await.map_err(remote_error)
                }
                Some(dst) if matches!(op, Batch::Paste(_, true) | Batch::Rename(_)) => {
                    sftp.rename(src, dst).await.map_err(remote_error)
                }
                Some(dst) if dir => sftp.create_dir(dst).await.map_err(remote_error),
                Some(dst) => copy_remote(sftp, &src, &dst).await,
                None if dir => sftp.remove_dir(src).await.map_err(remote_error),
                None => sftp.remove_file(src).await.map_err(remote_error),
            }
        }
        .await;
        if let Err(e) = result {
            return Err(if i == 0 { e } else { Problem::BatchStopped });
        }
    }
    Ok(())
}

async fn apply_action(
    sftp: &russh_sftp::client::SftpSession,
    path: &str,
    action: FolderAction,
) -> Result<(), Problem> {
    use FolderAction::*;
    let full = |name: &str| {
        if safe_name(name) {
            Ok(child(Side::Remote, path, name))
        } else {
            Err(Problem::Invalid)
        }
    };
    let available = |dest: String| async move {
        match sftp.symlink_metadata(&dest).await.map_err(remote_error) {
            Ok(_) => Err(Problem::Exists),
            Err(Problem::Missing) => Ok(dest),
            Err(e) => Err(e),
        }
    };
    match action {
        NewFolder(name) => sftp
            .create_dir(available(full(&name)?).await?)
            .await
            .map_err(remote_error),
        NewFile(name) => {
            let file = sftp
                .open_with_flags(
                    available(full(&name)?).await?,
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                )
                .await
                .map_err(remote_error)?;
            file.close().await.map_err(|_| Problem::Io)
        }
        Delete(items) => batch(sftp, path, items, Batch::Delete).await,
        Paste { source, items, cut } => batch(sftp, &source, items, Batch::Paste(path, cut)).await,
        Permissions {
            items,
            mode,
            recursive,
        } => batch(sftp, path, items, Batch::Chmod(mode, recursive)).await,
        BatchRename { items, pattern } => batch(sftp, path, items, Batch::Rename(&pattern)).await,
        Rename {
            name,
            dir,
            new_name,
        } => {
            let src = full(&name)?;
            let meta = sftp.symlink_metadata(&src).await.map_err(remote_error)?;
            if (dir && !meta.is_dir()) || (!dir && !meta.is_regular()) {
                return Err(Problem::Changed);
            }
            sftp.rename(src, available(full(&new_name)?).await?)
                .await
                .map_err(remote_error)
        }
        Pack { items, name } => crate::archive::process(sftp, path, items, &name, None).await,
        Extract { archive, name } => {
            crate::archive::process(
                sftp,
                path,
                vec![FileItem {
                    name: archive.clone(),
                    dir: false,
                }],
                &name,
                Some(&archive),
            )
            .await
        }
    }
}

async fn remote(link: Transport, req: Browse) -> Result<Folder, Problem> {
    let requested = remote_request_path(&req.path)?;
    let sftp = link.sftp().await?;
    let path = sftp.canonicalize(requested).await.map_err(remote_error)?;
    if !remote_folder(&path) {
        return Err(Problem::Invalid);
    }
    if let Some(action) = req.action {
        if path != req.path {
            return Err(Problem::Changed);
        }
        apply_action(&sftp, &path, action).await?;
    }
    let mut entries = vec![];
    for entry in sftp.read_dir(path.clone()).await.map_err(remote_error)? {
        let name = entry.file_name();
        let kind = entry.file_type();
        if !(kind.is_dir() || kind.is_file()) || !safe_name(&name) {
            continue;
        }
        entries.push(Entry {
            uid: entry.metadata().uid,
            gid: entry.metadata().gid,
            modified: entry.metadata().mtime.map(i64::from),
            mode: entry.metadata().permissions.map(|n| n & 0o777),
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
    let mut folder = match req.side {
        Side::Local => tokio::task::spawn_blocking(move || local(req))
            .await
            .map_err(|_| Problem::Io)??,
        Side::Remote
            if matches!(
                req.action,
                Some(
                    FolderAction::Paste { .. }
                        | FolderAction::Delete(_)
                        | FolderAction::Pack { .. }
                        | FolderAction::Extract { .. }
                        | FolderAction::BatchRename { .. }
                        | FolderAction::Permissions { .. }
                )
            ) =>
        {
            remote(link, req).await?
        }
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
    fn remote_root_is_not_relative_to_the_login_directory() {
        assert_eq!(remote_request_path("/opt").unwrap(), "/opt");
        assert_eq!(remote_request_path("~/opt").unwrap(), "./opt");
        assert_eq!(remote_request_path("~").unwrap(), ".");
        for bad in ["opt", "../opt", "~/../opt", "~user/opt", "/opt/./a"] {
            assert_eq!(remote_request_path(bad), Err(Problem::Invalid));
        }
    }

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
        assert_eq!(split_remote_file("/etc/hosts").unwrap(), ("/etc", "hosts"));
        assert_eq!(split_remote_file("/motd").unwrap(), ("/", "motd"));
        assert!(split_remote_file("/").is_err());
        assert!(split_remote_file("/etc/").is_err());
        assert!(split_remote_file("/etc/../passwd").is_err());
    }

    #[cfg(unix)]
    #[test]
    fn local_paths_use_unix_roots_and_reject_linked_directories() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().canonicalize().unwrap();
        let path = root.to_str().unwrap();
        assert!(local_folder(path).is_ok());
        assert_eq!(child(Side::Local, "/", "file"), "/file");
        std::os::unix::fs::symlink(&root, root.join("alias")).unwrap();
        assert!(local_folder(&child(Side::Local, path, "alias")).is_err());
        assert!(local_folder(&format!("{path}/..")).is_err());
    }

    #[test]
    fn local_list_and_create_use_only_the_selected_folder() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("数据 1.txt"), b"abc").unwrap();
        #[cfg(unix)]
        let path = tmp.path().canonicalize().unwrap();
        #[cfg(windows)]
        let path = tmp.path();
        let result = local(Browse {
            ticket: 1,
            side: Side::Local,
            path: path.to_str().unwrap().to_owned(),
            action: Some(FolderAction::NewFolder("新 文件夹".into())),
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
