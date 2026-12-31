use crate::files::{local_error, remote_error, remote_folder, safe_name};
use flate2::{Compression, read::GzDecoder, write::GzEncoder};
use protocol::files::{FileItem, Problem, Side, child};
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use std::{
    fs::{self, File},
    io::{self, Read, Write},
    path::Path,
};
use tokio::io::AsyncReadExt;
use zip::{ZipArchive, ZipWriter, write::SimpleFileOptions};

type Result<T> = std::result::Result<T, Problem>;
const LIMIT: u64 = 2 << 30;
const ITEMS: usize = 10_000;

#[derive(Clone, Copy)]
enum Format {
    Zip,
    Tar,
    Gzip,
}
fn format(name: &str) -> Result<Format> {
    let n = name.to_ascii_lowercase();
    if n.ends_with(".zip") {
        Ok(Format::Zip)
    } else if n.ends_with(".tar.gz") || n.ends_with(".tgz") {
        Ok(Format::Gzip)
    } else if n.ends_with(".tar") {
        Ok(Format::Tar)
    } else {
        Err(Problem::Archive)
    }
}

fn walk(root: &Path) -> Result<Vec<(String, bool)>> {
    let mut dirs = vec![String::new()];
    let mut entries = vec![];
    while let Some(dir) = dirs.pop() {
        for e in fs::read_dir(root.join(&dir)).map_err(local_error)? {
            let e = e.map_err(local_error)?;
            let name = e.file_name().into_string().map_err(|_| Problem::Invalid)?;
            let ty = e.file_type().map_err(local_error)?;
            if !safe_name(&name) || !(ty.is_file() || ty.is_dir()) {
                return Err(Problem::UnsupportedEntry);
            }
            let rel = if dir.is_empty() {
                name
            } else {
                format!("{dir}/{name}")
            };
            if ty.is_dir() {
                dirs.push(rel.clone());
            }
            entries.push((rel, ty.is_dir()));
            if entries.len() > ITEMS {
                return Err(Problem::ArchiveLimit);
            }
        }
    }
    Ok(entries)
}

fn pack(root: &Path, file: File, fmt: Format) -> Result<()> {
    let entries = walk(root)?;
    if matches!(fmt, Format::Zip) {
        let mut zip = ZipWriter::new(file);
        for (rel, dir) in entries {
            if dir {
                zip.add_directory(format!("{rel}/"), SimpleFileOptions::default())
                    .map_err(|_| Problem::Archive)?;
            } else {
                zip.start_file(&rel, SimpleFileOptions::default())
                    .map_err(|_| Problem::Archive)?;
                io::copy(
                    &mut File::open(root.join(&rel)).map_err(local_error)?,
                    &mut zip,
                )
                .map_err(local_error)?;
            }
        }
        zip.finish().map_err(|_| Problem::Archive)?;
    } else {
        fn tar<W: Write>(out: W, root: &Path, entries: Vec<(String, bool)>) -> Result<W> {
            let mut tar = tar::Builder::new(out);
            for (rel, _) in entries {
                tar.append_path_with_name(root.join(&rel), &rel)
                    .map_err(local_error)?;
            }
            tar.into_inner().map_err(local_error)
        }
        if matches!(fmt, Format::Gzip) {
            tar(GzEncoder::new(file, Compression::fast()), root, entries)?
                .finish()
                .map_err(local_error)?;
        } else {
            tar(file, root, entries)?;
        }
    }
    Ok(())
}

// Never use archive paths or link targets directly. Extract only regular files into a private tree.
fn unpack(root: &Path, file: File, fmt: Format) -> Result<()> {
    let mut remaining = LIMIT;
    let mut count = 0;
    let mut save = |rel: &str, dir: bool, size: u64, reader: &mut dyn Read| -> Result<()> {
        count += 1;
        if count > ITEMS || size > remaining || rel.len() > 4096 {
            return Err(Problem::ArchiveLimit);
        }
        let rel = rel.trim_end_matches('/');
        if dir && rel == "." {
            return Ok(());
        }
        let rel = rel.strip_prefix("./").unwrap_or(rel);
        if !rel.split('/').all(safe_name) || rel.split('/').count() > 128 {
            return Err(Problem::UnsupportedEntry);
        }
        let path = root.join(rel);
        if dir {
            return fs::create_dir_all(path).map_err(local_error);
        }
        fs::create_dir_all(path.parent().ok_or(Problem::Invalid)?).map_err(local_error)?;
        let mut out = File::create_new(path).map_err(local_error)?;
        if io::copy(&mut reader.take(size + 1), &mut out).map_err(|_| Problem::Archive)? != size {
            return Err(Problem::Archive);
        }
        remaining -= size;
        Ok(())
    };
    if matches!(fmt, Format::Zip) {
        let mut zip = ZipArchive::new(file).map_err(|_| Problem::Archive)?;
        if zip.len() > ITEMS {
            return Err(Problem::ArchiveLimit);
        }
        for i in 0..zip.len() {
            let mut e = zip.by_index(i).map_err(|_| Problem::Archive)?;
            if e.is_symlink()
                || e.unix_mode()
                    .is_some_and(|m| !matches!(m & 0o170000, 0 | 0o040000 | 0o100000))
            {
                return Err(Problem::UnsupportedEntry);
            }
            save(&e.name().to_owned(), e.is_dir(), e.size(), &mut e)?;
        }
    } else {
        let reader: Box<dyn Read> = if matches!(fmt, Format::Gzip) {
            Box::new(GzDecoder::new(file))
        } else {
            Box::new(file)
        };
        // Also bound metadata, padding and any trailing compressed data.
        let mut tar = tar::Archive::new(reader.take(LIMIT + 32 * 1024 * 1024));
        for entry in tar.entries().map_err(|_| Problem::Archive)? {
            let mut e = entry.map_err(|_| Problem::Archive)?;
            let kind = e.header().entry_type();
            if !(kind.is_dir() || kind.is_file()) {
                return Err(Problem::UnsupportedEntry);
            }
            let name = String::from_utf8(e.path_bytes().to_vec())
                .map_err(|_| Problem::UnsupportedEntry)?;
            save(&name, kind.is_dir(), e.size(), &mut e)?;
        }
        let mut reader = tar.into_inner();
        io::copy(&mut reader, &mut io::sink()).map_err(|_| Problem::Archive)?;
        if reader.limit() == 0 {
            return Err(Problem::ArchiveLimit);
        }
    }
    Ok(())
}

async fn stage(s: &SftpSession, base: &str, items: Vec<FileItem>, root: &Path) -> Result<()> {
    let mut pending = items;
    let mut seen = 0;
    let mut remaining = LIMIT;
    if pending.is_empty() || !pending.iter().all(|i| safe_name(&i.name)) {
        return Err(Problem::Invalid);
    }
    while let Some(item) = pending.pop() {
        seen += 1;
        let src = child(Side::Remote, base, &item.name);
        if !remote_folder(&src) || seen > ITEMS {
            return Err(Problem::ArchiveLimit);
        }
        let meta = s.symlink_metadata(&src).await.map_err(remote_error)?;
        let path = root.join(&item.name);
        if item.name.split('/').count() > 128 {
            return Err(Problem::ArchiveLimit);
        }
        if item.dir {
            if !meta.is_dir() || s.canonicalize(&src).await.map_err(remote_error)? != src {
                return Err(Problem::Changed);
            }
            tokio::fs::create_dir(&path).await.map_err(local_error)?;
            for e in s.read_dir(&src).await.map_err(remote_error)? {
                let name = e.file_name();
                if matches!(name.as_str(), "." | "..") {
                    continue;
                }
                if !safe_name(&name) || !(e.file_type().is_dir() || e.file_type().is_file()) {
                    return Err(Problem::UnsupportedEntry);
                }
                if pending.len() + seen >= ITEMS {
                    return Err(Problem::ArchiveLimit);
                }
                pending.push(FileItem {
                    name: format!("{}/{name}", item.name),
                    dir: e.file_type().is_dir(),
                });
            }
        } else {
            if !meta.is_regular() {
                return Err(Problem::UnsupportedEntry);
            }
            let size = meta.size.ok_or(Problem::Changed)?;
            if size > remaining {
                return Err(Problem::ArchiveLimit);
            }
            let mut input = s.open(&src).await.map_err(remote_error)?.take(size + 1);
            let mut output = tokio::fs::File::create_new(path)
                .await
                .map_err(local_error)?;
            if tokio::io::copy(&mut input, &mut output)
                .await
                .map_err(local_error)?
                != size
            {
                return Err(Problem::Changed);
            }
            let after = s.symlink_metadata(&src).await.map_err(remote_error)?;
            if !after.is_regular() || after.size != meta.size || after.mtime != meta.mtime {
                return Err(Problem::Changed);
            }
            remaining -= size;
        }
    }
    Ok(())
}

async fn publish(s: &SftpSession, file: &Path, dest: &str) -> Result<()> {
    let (parent, _) = dest.rsplit_once('/').ok_or(Problem::Invalid)?;
    let tmp = format!("{parent}/.easycatty-{:032x}.part", rand::random::<u128>());
    let mut input = tokio::fs::File::open(file).await.map_err(local_error)?;
    let mut output = s
        .open_with_flags(
            &tmp,
            OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
        )
        .await
        .map_err(remote_error)?;
    let result = async {
        let bytes = tokio::io::copy(&mut input, &mut output)
            .await
            .map_err(|_| Problem::Io)?;
        output.close().await.map_err(|_| Problem::Io)?;
        if s.symlink_metadata(&tmp).await.map_err(remote_error)?.size != Some(bytes) {
            return Err(Problem::Changed);
        }
        s.rename(&tmp, dest).await.map_err(remote_error)
    }
    .await;
    if result.is_err() {
        let _ = s.remove_file(tmp).await;
    }
    result
}

pub async fn process(
    s: &SftpSession,
    base: &str,
    items: Vec<FileItem>,
    name: &str,
    archive: Option<&str>,
) -> Result<()> {
    if !safe_name(name) {
        return Err(Problem::Invalid);
    }
    let dest = child(Side::Remote, base, name);
    if !remote_folder(&dest) {
        return Err(Problem::Invalid);
    }
    match s.symlink_metadata(&dest).await.map_err(remote_error) {
        Ok(_) => return Err(Problem::Exists),
        Err(Problem::Missing) => (),
        Err(e) => return Err(e),
    }
    let fmt = format(archive.unwrap_or(name))?;
    let tmp = tempfile::tempdir().map_err(local_error)?;
    let input = tmp.path().join("input");
    let out = tmp.path().join("result");
    tokio::fs::create_dir(&input).await.map_err(local_error)?;
    stage(s, base, items, &input).await?;
    let source = archive.map(|n| input.join(n));
    let result = out.clone();
    let entries = tokio::task::spawn_blocking(move || -> Result<_> {
        if let Some(src) = source {
            fs::create_dir(&result).map_err(local_error)?;
            unpack(&result, File::open(src).map_err(local_error)?, fmt)?;
            walk(&result)
        } else {
            pack(&input, File::create_new(result).map_err(local_error)?, fmt)?;
            Ok(vec![])
        }
    })
    .await
    .map_err(|_| Problem::Io)??;
    if s.canonicalize(base).await.map_err(remote_error)? != base {
        return Err(Problem::Changed);
    }
    if archive.is_none() {
        if tokio::fs::metadata(&out).await.map_err(local_error)?.len() > LIMIT {
            return Err(Problem::ArchiveLimit);
        }
        return publish(s, &out, &dest).await;
    }
    if entries
        .iter()
        .any(|(rel, _)| !remote_folder(&child(Side::Remote, &dest, rel)))
    {
        return Err(Problem::Invalid);
    }
    s.create_dir(&dest).await.map_err(remote_error)?;
    for (rel, dir) in entries {
        let dst = child(Side::Remote, &dest, &rel);
        let parent = dst.rsplit_once('/').unwrap().0;
        if !remote_folder(&dst) || s.canonicalize(parent).await.map_err(remote_error)? != parent {
            return Err(Problem::BatchStopped);
        }
        if dir {
            s.create_dir(dst).await.map_err(|_| Problem::BatchStopped)?;
        } else {
            publish(s, &out.join(rel), &dst)
                .await
                .map_err(|_| Problem::BatchStopped)?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn rejects_unsafe_zip_names_and_truncated_data() {
        let dir = tempfile::tempdir().unwrap();
        let out = dir.path().join("output");
        fs::create_dir(&out).unwrap();
        for name in [
            "../escape",
            "/absolute",
            "C:/drive",
            "notes:stream",
            "a\\b",
            "CON",
        ] {
            let file = tempfile::tempfile().unwrap();
            let mut zip = ZipWriter::new(file);
            zip.start_file(name, SimpleFileOptions::default()).unwrap();
            zip.write_all(b"test").unwrap();
            let data = zip.finish().unwrap();
            assert_eq!(
                unpack(&out, data, Format::Zip),
                Err(Problem::UnsupportedEntry),
                "{name}"
            );
        }
        assert!(!dir.path().join("escape").exists());
        assert_eq!(fs::read_dir(out.clone()).unwrap().count(), 0);
        let mut file = tempfile::tempfile().unwrap();
        file.write_all(b"PK").unwrap();
        assert_eq!(unpack(&out, file, Format::Zip), Err(Problem::Archive));
    }

    #[test]
    fn rejects_tar_links_instead_of_following_them() {
        use std::io::Seek;
        let mut tar = tar::Builder::new(tempfile::tempfile().unwrap());
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_mode(0o777);
        tar.append_link(&mut header, "link", "target").unwrap();
        let mut data = tar.into_inner().unwrap();
        data.rewind().unwrap();
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(
            unpack(dir.path(), data, Format::Tar),
            Err(Problem::UnsupportedEntry)
        );
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    }
}
