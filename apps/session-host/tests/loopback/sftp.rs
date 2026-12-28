//! An isolated SFTP root per SSH transport; no commands or host filesystem mapping.
use russh_sftp::protocol::{File, FileAttributes, Handle, Name, SftpHandle, Status, StatusCode};
use std::{fs, path::PathBuf};

pub struct Sandbox {
    pub root: PathBuf,
    pub listed: bool,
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
    async fn close(&mut self, id: u32, _: SftpHandle) -> Result<Status, StatusCode> {
        Ok(ok(id))
    }
}
