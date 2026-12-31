//! An isolated SFTP root per SSH transport; no commands or host filesystem mapping.
use russh_sftp::protocol::{File, FileAttributes, Handle, Name, SftpHandle, Status, StatusCode};
use russh_sftp::{
    extensions::{POSIX_RENAME, PosixRenameExtension},
    protocol::{Attrs, Data, OpenFlags, Packet, Version},
};
use std::{
    collections::HashMap,
    fs,
    io::{Read, Seek, SeekFrom, Write},
    path::PathBuf,
};

pub struct Sandbox {
    pub root: PathBuf,
    pub listed: bool,
    pub files: HashMap<Vec<u8>, fs::File>,
    pub cut: Option<std::sync::Arc<std::net::TcpStream>>,
}

fn ok(id: u32) -> Status {
    Status {
        id,
        status_code: StatusCode::Ok,
        error_message: String::new(),
        language_tag: String::new(),
    }
}

impl Sandbox {
    fn path(&self, path: &str) -> Result<PathBuf, StatusCode> {
        let mut result = self.root.clone();
        if !path.starts_with('/') {
            return Err(StatusCode::PermissionDenied);
        }
        for part in path.split('/').filter(|s| !s.is_empty()) {
            if part == "."
                || part == ".."
                || part.ends_with(['.', ' '])
                || part.contains(['\\', ':'])
                || part.chars().any(char::is_control)
            {
                return Err(StatusCode::PermissionDenied);
            }
            result.push(part);
        }
        Ok(result)
    }
}

impl russh_sftp::server::Handler for Sandbox {
    type Error = StatusCode;
    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }
    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        let mut v = Version::new();
        v.extensions.insert(POSIX_RENAME.into(), "1".into());
        Ok(v)
    }
    async fn lstat(&mut self, id: u32, path: String) -> Result<Attrs, StatusCode> {
        let meta = fs::symlink_metadata(self.path(&path)?).map_err(|_| StatusCode::NoSuchFile)?;
        Ok(Attrs {
            id,
            attrs: FileAttributes::from(&meta),
        })
    }
    async fn open(
        &mut self,
        id: u32,
        path: String,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        if flags.contains(OpenFlags::WRITE)
            && !(path.starts_with("/resume/")
                && flags.bits() == OpenFlags::WRITE.bits()
                && path.ends_with(".part"))
            && (!flags.contains(OpenFlags::CREATE | OpenFlags::EXCLUDE) || !path.ends_with(".part"))
        {
            return Err(StatusCode::PermissionDenied);
        }
        if path.starts_with("/denied/") {
            return Err(StatusCode::PermissionDenied);
        }
        let opts: fs::OpenOptions = flags.into();
        self.files.insert(
            path.as_bytes().to_vec(),
            opts.open(self.path(&path)?)
                .map_err(|_| StatusCode::PermissionDenied)?,
        );
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }
    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        if handle.as_bytes().starts_with(b"/resume/") {
            if self.root.join("interrupt").exists() && offset >= 262144 {
                return Err(StatusCode::ConnectionLost);
            }
            if self.root.join("resume-only").exists() && offset == 0 {
                return Err(StatusCode::Failure);
            }
        }
        if handle.as_bytes().starts_with(b"/slow/") {
            tokio::time::sleep(std::time::Duration::from_millis(16)).await;
        }
        let f = self
            .files
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        f.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        let mut data = vec![0; len.min(262144) as usize];
        let n = f.read(&mut data).map_err(|_| StatusCode::Failure)?;
        if n == 0 {
            return Err(StatusCode::Eof);
        }
        data.truncate(n);
        Ok(Data { id, data })
    }
    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        data: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        if handle.as_bytes().starts_with(b"/resume/") {
            if self.root.join("interrupt").exists() && offset >= 262144 {
                return Err(StatusCode::ConnectionLost);
            }
            if self.root.join("resume-only").exists() && offset == 0 {
                return Err(StatusCode::Failure);
            }
        }
        if handle.as_bytes().starts_with(b"/slow/") {
            tokio::time::sleep(std::time::Duration::from_millis(16)).await;
        }
        if offset >= 65536 && handle.as_bytes().starts_with(b"/full/") {
            return Ok(Status {
                status_code: StatusCode::Failure,
                error_message: "No space left on device".into(),
                ..ok(id)
            });
        }
        if offset >= 65536
            && handle.as_bytes().starts_with(b"/cut/")
            && let Some(stream) = &self.cut
        {
            let _ = stream.shutdown(std::net::Shutdown::Both);
            return Err(StatusCode::ConnectionLost);
        }
        let f = self
            .files
            .get_mut(handle.as_bytes())
            .ok_or(StatusCode::Failure)?;
        f.seek(SeekFrom::Start(offset))
            .map_err(|_| StatusCode::Failure)?;
        f.write_all(&data).map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }
    async fn remove(&mut self, id: u32, path: String) -> Result<Status, StatusCode> {
        if !path.ends_with(".part") {
            return Err(StatusCode::PermissionDenied);
        }
        fs::remove_file(self.path(&path)?).map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }
    async fn rename(&mut self, id: u32, old: String, new: String) -> Result<Status, StatusCode> {
        if self.path(&new)?.exists() {
            return Err(StatusCode::Failure);
        }
        fs::rename(self.path(&old)?, self.path(&new)?).map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }
    async fn extended(&mut self, id: u32, op: String, data: Vec<u8>) -> Result<Packet, StatusCode> {
        if op != POSIX_RENAME {
            return Err(StatusCode::OpUnsupported);
        }
        let paths: PosixRenameExtension =
            russh_sftp::de::from_bytes(&mut data.into()).map_err(|_| StatusCode::BadMessage)?;
        fs::rename(self.path(&paths.oldpath)?, self.path(&paths.newpath)?)
            .map_err(|_| StatusCode::Failure)?;
        Ok(Packet::Status(ok(id)))
    }
    async fn realpath(&mut self, id: u32, path: String) -> Result<Name, StatusCode> {
        let path = if path == "." { "/".to_owned() } else { path };
        if !self.path(&path)?.is_dir() {
            return Err(StatusCode::NoSuchFile);
        }
        Ok(Name {
            id,
            files: vec![File::dummy(path)],
        })
    }
    async fn setstat(
        &mut self,
        id: u32,
        path: String,
        attrs: FileAttributes,
    ) -> Result<Status, StatusCode> {
        if path.starts_with("/待复制") && attrs.permissions == Some(0o750) && attrs.size.is_none()
        {
            fs::write(
                self.root.join(format!("mode-{}", path.replace('/', "_"))),
                b"750",
            )
            .unwrap();
            return Ok(ok(id));
        }
        if path != "/draft.part"
            || !self.path(&path)?.is_file()
            || attrs.permissions != Some(0o640)
            || attrs.size.is_some()
        {
            return Err(StatusCode::PermissionDenied);
        }
        Ok(ok(id))
    }
    async fn rmdir(&mut self, id: u32, path: String) -> Result<Status, StatusCode> {
        fs::remove_dir(self.path(&path)?).map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }
    async fn mkdir(
        &mut self,
        id: u32,
        path: String,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        fs::create_dir(self.path(&path)?).map_err(|_| StatusCode::Failure)?;
        Ok(ok(id))
    }
    async fn opendir(&mut self, id: u32, path: String) -> Result<Handle, StatusCode> {
        if !self.path(&path)?.is_dir() {
            return Err(StatusCode::NoSuchFile);
        }
        self.listed = false;
        Ok(Handle {
            id,
            handle: path.into(),
        })
    }
    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        if self.listed {
            return Err(StatusCode::Eof);
        }
        self.listed = true;
        let path = std::str::from_utf8(handle.as_bytes()).map_err(|_| StatusCode::Failure)?;
        let mut files = vec![];
        for item in fs::read_dir(self.path(path)?).unwrap() {
            let item = item.unwrap();
            let meta = item.metadata().unwrap();
            files.push(File::new(
                item.file_name().into_string().unwrap(),
                FileAttributes::from(&meta),
            ));
        }
        if files.is_empty() {
            return Err(StatusCode::Eof);
        }
        Ok(Name { id, files })
    }
    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.files.remove(handle.as_bytes());
        Ok(ok(id))
    }
}
