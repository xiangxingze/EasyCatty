//! A transfer owns its immutable endpoints; the desktop only observes snapshots.
use crate::{files::*, ssh::Transport};
use protocol::{
    SessionId, Target,
    files::{Plan, Problem, Side, State, Transfer, child},
};
use russh_sftp::{client::SftpSession, protocol::OpenFlags};
use std::{
    io,
    os::windows::fs::MetadataExt,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};
use tokio::{
    fs,
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::Semaphore,
    time::timeout,
};

type Job = Arc<Mutex<Transfer>>;
type Result<T> = std::result::Result<T, Problem>;

pub struct Queue {
    jobs: Vec<Job>,
    slots: Arc<Semaphore>,
    next: u64,
}
impl Default for Queue {
    fn default() -> Self {
        Self {
            jobs: vec![],
            slots: Arc::new(Semaphore::new(4)),
            next: 0,
        }
    }
}

impl Queue {
    pub fn snapshot(&self) -> Vec<Transfer> {
        self.jobs
            .iter()
            .map(|job| job.lock().unwrap().clone())
            .collect()
    }
    pub fn busy(&self, id: SessionId) -> bool {
        self.jobs.iter().any(|job| {
            let task = job.lock().unwrap();
            task.session == id && task.state.active()
        })
    }
    pub fn cancel(&self, id: u64) {
        for job in &self.jobs {
            let mut task = job.lock().unwrap();
            if task.id == id {
                match task.state {
                    State::Queued => task.state = State::Failed(Problem::Canceled),
                    State::Running => task.state = State::Canceling,
                    _ => {}
                }
                return;
            }
        }
    }

    pub fn start(
        &mut self,
        session: SessionId,
        target: Target,
        link: Transport,
        plan: Plan,
        overwrite: bool,
    ) -> Result<()> {
        if !safe_name(&plan.name) || !remote_folder(&plan.remote) || plan.local.len() > 4096 {
            return Err(Problem::Invalid);
        }
        if self.jobs.iter().any(|j| {
            let t = j.lock().unwrap();
            t.state.active()
                && match plan.from {
                    Side::Remote => {
                        t.plan.from == Side::Remote
                            && t.plan
                                .path(Side::Local)
                                .eq_ignore_ascii_case(&plan.path(Side::Local))
                    }
                    Side::Local => {
                        t.plan.from == Side::Local
                            && t.target == target
                            && t.plan.path(Side::Remote) == plan.path(Side::Remote)
                    }
                }
        }) {
            return Err(Problem::Busy);
        }
        if self.jobs.len() >= 64 {
            let index = self
                .jobs
                .iter()
                .position(|j| !j.lock().unwrap().state.active())
                .ok_or(Problem::Busy)?;
            self.jobs.remove(index);
        }
        self.next += 1;
        let job = Arc::new(Mutex::new(Transfer {
            id: self.next,
            session,
            target,
            plan: plan.clone(),
            total: 0,
            bytes: 0,
            speed: 0,
            state: State::Queued,
        }));
        self.jobs.push(job.clone());
        let slots = self.slots.clone();
        tokio::spawn(async move {
            let _permit = slots.acquire().await.unwrap();
            {
                let mut t = job.lock().unwrap();
                if t.state != State::Queued {
                    return;
                }
                t.state = State::Running;
            }
            let result = run(&link, &plan, overwrite, &job).await;
            let mut t = job.lock().unwrap();
            t.state = if t.state == State::Canceling {
                State::Failed(Problem::Canceled)
            } else {
                match result {
                    Ok(()) => State::Done,
                    // SFTP can report a generic I/O error or short read when
                    // its enclosing SSH connection has already gone away.
                    Err(Problem::Io | Problem::Changed | Problem::Unavailable)
                        if link.is_closed() =>
                    {
                        State::Failed(Problem::Disconnected)
                    }
                    Err(e) => State::Failed(e),
                }
            };
        });
        Ok(())
    }
}

fn stream_error(e: io::Error) -> Problem {
    if let Some(sftp) = e
        .get_ref()
        .and_then(|e| e.downcast_ref::<russh_sftp::client::error::Error>())
    {
        return remote_error(sftp.clone());
    }
    let detail = e.to_string().to_ascii_lowercase();
    if detail.contains("no space left") || detail.contains("disk full") {
        return Problem::Full;
    }
    if detail.contains("permission denied") {
        return Problem::Permission;
    }
    if matches!(
        e.kind(),
        io::ErrorKind::TimedOut
            | io::ErrorKind::UnexpectedEof
            | io::ErrorKind::ConnectionReset
            | io::ErrorKind::BrokenPipe
    ) {
        return Problem::Disconnected;
    }
    local_error(e)
}

async fn copy(
    mut src: impl AsyncRead + Unpin,
    mut dst: impl AsyncWrite + Unpin,
    total: u64,
    job: &Job,
) -> Result<()> {
    let start = Instant::now();
    job.lock().unwrap().total = total;
    let mut buf = vec![0; 128 * 1024];
    let mut bytes = 0;
    loop {
        if job.lock().unwrap().state == State::Canceling {
            return Err(Problem::Canceled);
        }
        let n = src.read(&mut buf).await.map_err(stream_error)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > total {
            return Err(Problem::Changed);
        }
        dst.write_all(&buf[..n]).await.map_err(stream_error)?;
        let mut t = job.lock().unwrap();
        t.bytes = bytes;
        t.speed = (bytes as f64 / start.elapsed().as_secs_f64().max(0.001)) as u64;
    }
    dst.flush().await.map_err(stream_error)?;
    if bytes != total {
        return Err(Problem::Changed);
    }
    Ok(())
}

fn commit(job: &Job) -> Result<()> {
    let mut t = job.lock().unwrap();
    if t.state != State::Running {
        return Err(Problem::Canceled);
    }
    t.state = State::Committing;
    Ok(())
}

async fn local_stat(path: &str) -> Result<Option<(u64, std::time::SystemTime)>> {
    match fs::symlink_metadata(path).await {
        Ok(m) if m.is_file() && m.file_attributes() & 0x400 == 0 => {
            Ok(Some((m.len(), m.modified().map_err(local_error)?)))
        }
        Ok(_) => Err(Problem::Invalid),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(local_error(e)),
    }
}

async fn remote_stat(sftp: &SftpSession, path: &str) -> Result<Option<(u64, Option<u32>)>> {
    match sftp.symlink_metadata(path).await.map_err(remote_error) {
        Ok(m) if m.is_regular() => Ok(Some((m.size.ok_or(Problem::Io)?, m.mtime))),
        Ok(_) => Err(Problem::Invalid),
        Err(Problem::Missing) => Ok(None),
        Err(e) => Err(e),
    }
}

async fn run(link: &Transport, plan: &Plan, overwrite: bool, job: &Job) -> Result<()> {
    let dir = plan.local.clone();
    tokio::task::spawn_blocking(move || local_folder(&dir).map(|_| ()))
        .await
        .map_err(|_| Problem::Io)??;
    let local = plan.path(Side::Local);
    let remote = plan.path(Side::Remote);
    let sftp = timeout(Duration::from_secs(20), link.sftp())
        .await
        .map_err(|_| Problem::Disconnected)??;
    if sftp
        .canonicalize(plan.remote.clone())
        .await
        .map_err(remote_error)?
        != plan.remote
    {
        return Err(Problem::Changed);
    }
    let here = local_stat(&local).await?;
    let there = remote_stat(&sftp, &remote).await?;
    match plan.from {
        Side::Local => {
            let (size, _) = here.ok_or(Problem::Missing)?;
            if there.is_some() && !overwrite {
                return Err(Problem::Exists);
            }
            let input = fs::File::open(&local).await.map_err(local_error)?;
            let tmp = child(
                Side::Remote,
                &plan.remote,
                &format!(".easycatty-{:032x}.part", rand::random::<u128>()),
            );
            let mut output = sftp
                .open_with_flags(
                    tmp.clone(),
                    OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE,
                )
                .await
                .map_err(remote_error)?;
            let result = async {
                let written = copy(input, &mut output, size, job).await;
                let close = output.close().await.map_err(stream_error);
                written?;
                close?;
                if remote_stat(&sftp, &tmp).await?.map(|m| m.0) != Some(size)
                    || local_stat(&local).await? != here
                    || remote_stat(&sftp, &remote).await? != there
                {
                    return Err(Problem::Changed);
                }
                commit(job)?;
                if there.is_some() {
                    if !sftp
                        .posix_rename(&tmp, &remote)
                        .await
                        .map_err(remote_error)?
                    {
                        return Err(Problem::UnsafeReplace);
                    }
                } else {
                    sftp.rename(&tmp, &remote).await.map_err(remote_error)?;
                }
                Ok(())
            }
            .await;
            if result.is_err() {
                let _ = sftp.remove_file(tmp).await;
            }
            result
        }
        Side::Remote => {
            let (size, _) = there.ok_or(Problem::Missing)?;
            if here.is_some() && !overwrite {
                return Err(Problem::Exists);
            }
            let source = sftp.open(&remote).await.map_err(remote_error)?;
            let (file, tmp) = tempfile::NamedTempFile::new_in(Path::new(&plan.local))
                .map_err(local_error)?
                .into_parts();
            let mut dest = fs::File::from_std(file);
            copy(source, &mut dest, size, job).await?;
            dest.sync_all().await.map_err(local_error)?;
            drop(dest);
            if local_stat(&local).await? != here || remote_stat(&sftp, &remote).await? != there {
                return Err(Problem::Changed);
            }
            commit(job)?;
            if here.is_some() {
                tmp.persist(local)
            } else {
                tmp.persist_noclobber(local)
            }
            .map_err(|e| local_error(e.error))
        }
    }
}
