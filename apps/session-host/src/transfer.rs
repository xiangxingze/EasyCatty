//! A transfer owns its immutable endpoints; the desktop only observes snapshots.
use crate::{files::*, ssh::Transport};
use protocol::{
    SessionId, Target,
    files::{Conflict, Plan, Problem, Side, State, Transfer, child},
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
    io::{AsyncRead, AsyncReadExt, AsyncSeekExt, AsyncWrite, AsyncWriteExt},
    sync::{Notify, OwnedSemaphorePermit, Semaphore},
    time::timeout,
};

enum Part {
    Upload(String),
    Download(tempfile::TempPath),
}
struct Checkpoint {
    part: Part,
    local: Option<(u64, std::time::SystemTime)>,
    remote: Option<(u64, Option<u32>)>,
    bytes: u64,
}
struct Task {
    slots: Arc<Semaphore>,
    permit: Mutex<Option<OwnedSemaphorePermit>>,
    wake: Notify,
    info: Mutex<Transfer>,
    checkpoint: Mutex<Option<Checkpoint>>,
    destination: Option<Target>,
}
type Job = Arc<Task>;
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
            .map(|job| job.info.lock().unwrap().clone())
            .collect()
    }
    pub fn busy(&self, id: SessionId) -> bool {
        self.jobs.iter().any(|job| {
            let task = job.info.lock().unwrap();
            (task.session == id || task.plan.options.peer == Some(id)) && task.state.active()
        })
    }
    pub fn pause(&self, id: u64, paused: bool) {
        for job in &self.jobs {
            let mut t = job.info.lock().unwrap();
            if t.id != id {
                continue;
            }
            if paused && t.state == State::Running {
                t.state = State::Paused;
                t.speed = 0;
            }
            if !paused && t.state == State::Paused {
                t.state = State::Queued;
                job.wake.notify_one();
            }
        }
    }
    pub fn cancel(&self, id: u64) {
        for job in &self.jobs {
            let mut task = job.info.lock().unwrap();
            if task.id == id {
                match task.state {
                    State::Queued | State::Running | State::Paused => {
                        task.state = State::Canceling;
                        job.wake.notify_one();
                    }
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
        mut plan: Plan,
        overwrite: bool,
        peer: Option<(Target, Transport)>,
    ) -> Result<()> {
        if !safe_name(&plan.name) || !remote_folder(&plan.remote) || plan.local.len() > 4096 {
            return Err(Problem::Invalid);
        }
        if plan.options.peer.is_some()
            && (peer.is_none() || plan.from != Side::Remote || !remote_folder(&plan.local))
        {
            return Err(Problem::Disconnected);
        }
        if let Some((other, _)) = &peer
            && (other == &target
                || (!target.pin.is_empty() && other.pin == target.pin && other.user == target.user))
        {
            let src = plan.path(Side::Remote);
            if plan.remote == plan.local
                || plan.local == src
                || plan.local.starts_with(&format!("{src}/"))
            {
                return Err(Problem::IntoSelf);
            }
        }
        if overwrite {
            plan.options.conflict = Conflict::Replace;
        }
        let destination = if plan.from == Side::Local {
            Some(target.clone())
        } else {
            peer.as_ref().map(|(t, _)| t.clone())
        };
        let dest_path = |p: &Plan| {
            if p.options.peer.is_some() {
                child(Side::Remote, &p.local, &p.name)
            } else if p.from == Side::Remote {
                p.path(Side::Local).to_lowercase()
            } else {
                p.path(Side::Remote)
            }
        };
        if self.jobs.iter().any(|j| {
            let t = j.info.lock().unwrap();
            t.state.active()
                && j.destination == destination
                && dest_path(&t.plan) == dest_path(&plan)
        }) {
            return Err(Problem::Busy);
        }
        let mut checkpoint = None;
        if let Some(previous) = plan.options.resume.take() {
            let prior = self
                .jobs
                .iter()
                .find(|j| j.info.lock().unwrap().id == previous)
                .ok_or(Problem::Missing)?;
            let mut t = prior.info.lock().unwrap();
            if t.target != target || t.plan != plan || !t.resumable || t.state.active() {
                return Err(Problem::Changed);
            }
            checkpoint = prior.checkpoint.lock().unwrap().take();
            t.resumable = false;
        }
        if self.jobs.len() >= 64 {
            let index = self
                .jobs
                .iter()
                .position(|j| !j.info.lock().unwrap().state.active())
                .ok_or(Problem::Busy)?;
            self.jobs.remove(index);
        }
        self.next += 1;
        let job = Arc::new(Task {
            slots: self.slots.clone(),
            permit: Mutex::new(None),
            wake: Notify::new(),
            destination,
            checkpoint: Mutex::new(checkpoint),
            info: Mutex::new(Transfer {
                resumable: false,
                skipped: 0,
                id: self.next,
                session,
                target,
                plan: plan.clone(),
                total: 0,
                bytes: 0,
                speed: 0,
                state: State::Queued,
            }),
        });
        self.jobs.push(job.clone());
        tokio::spawn(async move {
            let result = match ready(&job).await {
                Ok(()) => run(&link, &plan, peer.as_ref().map(|(_, link)| link), &job).await,
                Err(e) => Err(e),
            };
            job.permit.lock().unwrap().take();
            let mut t = job.info.lock().unwrap();
            t.resumable = job.checkpoint.lock().unwrap().is_some();
            t.state = if t.state == State::Canceling {
                State::Failed(Problem::Canceled)
            } else {
                match result {
                    Ok(state) => state,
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

// Yield a slot at an I/O boundary. Resuming joins the queue without reopening the files.
async fn ready(job: &Job) -> Result<()> {
    loop {
        let state = job.info.lock().unwrap().state;
        match state {
            State::Running => return Ok(()),
            State::Paused => {
                job.permit.lock().unwrap().take();
                job.wake.notified().await;
            }
            State::Queued => {
                // A quick pause/resume may have happened before the worker reached this boundary.
                job.permit.lock().unwrap().take();
                tokio::select! {
                    permit = job.slots.clone().acquire_owned() => {
                        let mut t = job.info.lock().unwrap();
                        if t.state == State::Queued {
                            *job.permit.lock().unwrap() = Some(permit.unwrap());
                            t.state = State::Running;
                        }
                    }
                    _ = job.wake.notified() => {}
                }
            }
            _ => return Err(Problem::Canceled),
        }
    }
}

async fn copy(
    mut src: impl AsyncRead + Unpin,
    mut dst: impl AsyncWrite + Unpin,
    total: u64,
    job: &Job,
) -> Result<()> {
    let start = Instant::now();
    let offset = {
        let mut task = job.info.lock().unwrap();
        task.total = task.total.checked_add(total).ok_or(Problem::TooLarge)?;
        task.bytes
    };
    let mut buf = vec![0; 128 * 1024];
    let mut bytes = 0;
    loop {
        ready(job).await?;
        let n = src.read(&mut buf).await.map_err(stream_error)?;
        if n == 0 {
            break;
        }
        bytes += n as u64;
        if bytes > total {
            return Err(Problem::Changed);
        }
        dst.write_all(&buf[..n]).await.map_err(stream_error)?;
        let mut t = job.info.lock().unwrap();
        t.bytes = offset + bytes;
        if t.state == State::Running {
            t.speed = (bytes as f64 / start.elapsed().as_secs_f64().max(0.001)) as u64;
        }
    }
    dst.flush().await.map_err(stream_error)?;
    if bytes != total {
        return Err(Problem::Changed);
    }
    Ok(())
}

async fn commit(job: &Job) -> Result<()> {
    loop {
        ready(job).await?;
        let mut t = job.info.lock().unwrap();
        if t.state == State::Running {
            if !t.plan.dir {
                t.state = State::Committing;
            }
            return Ok(());
        }
    }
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

async fn remote_kind(s: &SftpSession, path: &str) -> Result<Option<bool>> {
    match s.symlink_metadata(path).await.map_err(remote_error) {
        Ok(m) if m.is_dir() || m.is_regular() => Ok(Some(m.is_dir())),
        Ok(_) => Err(Problem::UnsupportedEntry),
        Err(Problem::Missing) => Ok(None),
        Err(e) => Err(e),
    }
}

async fn local_kind(path: &str) -> Result<Option<bool>> {
    match fs::symlink_metadata(path).await {
        Ok(m) if m.file_attributes() & 0x400 == 0 && (m.is_dir() || m.is_file()) => {
            Ok(Some(m.is_dir()))
        }
        Ok(_) => Err(Problem::UnsupportedEntry),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(local_error(e)),
    }
}

fn duplicate(name: &str, dir: bool, n: usize) -> String {
    let (stem, ext) = name.split_at(
        name.rfind('.')
            .filter(|i| *i > 0 && !dir)
            .unwrap_or(name.len()),
    );
    format!("{stem} ({n}){ext}")
}

async fn run(link: &Transport, plan: &Plan, peer: Option<&Transport>, job: &Job) -> Result<State> {
    let s = timeout(Duration::from_secs(20), link.sftp())
        .await
        .map_err(|_| Problem::Disconnected)??;
    let other = match peer {
        Some(p) => Some(p.sftp().await?),
        None => None,
    };
    let mut pending = vec![plan.clone()];
    let mut visited = 0usize;
    while let Some(item) = pending.pop() {
        ready(job).await?;
        visited += 1;
        if !safe_name(&item.name) || !remote_folder(&item.remote) {
            return Err(Problem::UnsupportedEntry);
        }
        if s.canonicalize(&item.remote).await.map_err(remote_error)? != item.remote {
            return Err(Problem::Changed);
        }
        if let Some(peer) = &other {
            if !remote_folder(&item.local)
                || peer.canonicalize(&item.local).await.map_err(remote_error)? != item.local
            {
                return Err(Problem::Changed);
            }
        } else {
            let dir = item.local.clone();
            tokio::task::spawn_blocking(move || local_folder(&dir).map(|_| ()))
                .await
                .map_err(|_| Problem::Io)??;
        }
        let upload = item.from == Side::Local;
        let (src, dest_parent) = if upload {
            (item.path(Side::Local), &item.remote)
        } else {
            (item.path(Side::Remote), &item.local)
        };
        let output = if upload { Some(&s) } else { other.as_ref() };
        let dest_side = if output.is_some() {
            Side::Remote
        } else {
            Side::Local
        };
        let mut dst = child(dest_side, dest_parent, &item.name);
        let mut n = 0;
        let existing = loop {
            let current = if let Some(out) = output {
                remote_kind(out, &dst).await?
            } else {
                local_kind(&dst).await?
            };
            if current.is_none()
                || (current == Some(true) && item.dir && item.options.merge)
                || item.options.conflict != Conflict::KeepBoth
            {
                break current;
            }
            n += 1;
            let candidate = duplicate(&item.name, item.dir, n);
            if n > 1000 || !safe_name(&candidate) {
                return Err(Problem::Exists);
            }
            dst = child(dest_side, dest_parent, &candidate);
        };
        let merging = existing == Some(true) && item.dir && item.options.merge;
        if existing.is_some() && !merging {
            if item.options.conflict == Conflict::Skip {
                job.info.lock().unwrap().skipped += 1;
                if visited == 1 {
                    return Ok(State::Skipped);
                }
                continue;
            }
            if item.dir || existing == Some(true) {
                return Err(Problem::FolderExists);
            }
            if item.options.conflict != Conflict::Replace {
                return Err(Problem::Exists);
            }
        }
        if item.dir {
            let mut push = |name: String, dir: bool| -> Result<()> {
                if !safe_name(&name) {
                    return Err(Problem::UnsupportedEntry);
                }
                if visited + pending.len() >= 100_000 {
                    return Err(Problem::TooMany);
                }
                let (local, remote) = if upload {
                    (src.clone(), dst.clone())
                } else {
                    (dst.clone(), src.clone())
                };
                pending.push(Plan {
                    options: item.options,
                    local,
                    remote,
                    from: item.from,
                    name,
                    dir,
                });
                Ok(())
            };
            if upload {
                if local_kind(&src).await? != Some(true) {
                    return Err(Problem::Changed);
                }
                let mut list = fs::read_dir(&src).await.map_err(local_error)?;
                while let Some(e) = list.next_entry().await.map_err(local_error)? {
                    let meta = e.metadata().await.map_err(local_error)?;
                    if meta.file_attributes() & 0x400 != 0 || !(meta.is_dir() || meta.is_file()) {
                        return Err(Problem::UnsupportedEntry);
                    }
                    push(
                        e.file_name()
                            .into_string()
                            .map_err(|_| Problem::UnsupportedEntry)?,
                        meta.is_dir(),
                    )?;
                }
            } else {
                if remote_kind(&s, &src).await? != Some(true)
                    || s.canonicalize(&src).await.map_err(remote_error)? != src
                {
                    return Err(Problem::Changed);
                }
                for e in s.read_dir(&src).await.map_err(remote_error)? {
                    let name = e.file_name();
                    if matches!(name.as_str(), "." | "..") {
                        continue;
                    }
                    let kind = e.file_type();
                    if !(kind.is_dir() || kind.is_file()) {
                        return Err(Problem::UnsupportedEntry);
                    }
                    push(name, kind.is_dir())?;
                }
            }
            if !merging {
                if let Some(out) = output {
                    out.create_dir(dst).await.map_err(remote_error)?;
                } else {
                    fs::create_dir(dst).await.map_err(local_error)?;
                }
            }
        } else if let Some(out) = output {
            send_file(
                if upload { None } else { Some(&s) },
                out,
                &src,
                &dst,
                existing.is_some(),
                job,
            )
            .await?;
        } else {
            download(&s, &src, &dst, existing.is_some(), job).await?;
        }
    }
    Ok(State::Done)
}

fn offset(job: &Job, n: u64) {
    let mut t = job.info.lock().unwrap();
    t.bytes = n;
    t.total = n;
}

fn interrupted(job: &Job, err: Problem) -> bool {
    let t = job.info.lock().unwrap();
    !t.plan.dir
        && t.plan.options.peer.is_none()
        && t.plan.options.conflict != Conflict::KeepBoth
        && t.bytes > 0
        && t.state != State::Canceling
        && matches!(err, Problem::Disconnected | Problem::Io | Problem::Changed)
}

async fn send_file(
    source: Option<&SftpSession>,
    s: &SftpSession,
    src: &str,
    dst: &str,
    replace: bool,
    job: &Job,
) -> Result<()> {
    let remote = remote_stat(s, dst).await?;
    if remote.is_some() != replace {
        return Err(Problem::Changed);
    }
    let prior = job.checkpoint.lock().unwrap().take();
    let mut start = 0;
    let mut local = None;
    let mut origin = None;
    let parent = dst.rsplit_once('/').ok_or(Problem::Invalid)?.0;
    let mut temp = format!("{parent}/.easycatty-{:032x}.part", rand::random::<u128>());
    let (size, reader): (u64, Box<dyn AsyncRead + Unpin + Send>) = if let Some(peer) = source {
        origin = remote_stat(peer, src).await?;
        (
            origin.ok_or(Problem::Missing)?.0,
            Box::new(peer.open(src).await.map_err(remote_error)?),
        )
    } else {
        local = local_stat(src).await?;
        let size = local.ok_or(Problem::Missing)?.0;
        let mut f = fs::File::open(src).await.map_err(local_error)?;
        if let Some(check) = prior {
            let Part::Upload(tmp) = check.part else {
                return Err(Problem::Changed);
            };
            let done = remote_stat(s, &tmp).await?.ok_or(Problem::Missing)?.0;
            if local != check.local
                || remote != check.remote
                || done == 0
                || done > check.bytes
                || done > size
            {
                return Err(Problem::Changed);
            }
            temp = tmp;
            start = done;
            f.seek(io::SeekFrom::Start(done))
                .await
                .map_err(local_error)?;
            offset(job, start);
        }
        (size, Box::new(f))
    };
    let flags = if start > 0 {
        OpenFlags::WRITE
    } else {
        OpenFlags::WRITE | OpenFlags::CREATE | OpenFlags::EXCLUDE
    };
    let mut output = s
        .open_with_flags(&temp, flags)
        .await
        .map_err(remote_error)?;
    let result = async {
        if start > 0 {
            output
                .seek(io::SeekFrom::Start(start))
                .await
                .map_err(stream_error)?;
        }
        let written = copy(reader, &mut output, size - start, job).await;
        let close = output.close().await.map_err(stream_error);
        written?;
        close?;
        if remote_stat(s, &temp).await?.map(|m| m.0) != Some(size)
            || remote_stat(s, dst).await? != remote
        {
            return Err(Problem::Changed);
        }
        if let Some(peer) = source {
            if remote_stat(peer, src).await? != origin {
                return Err(Problem::Changed);
            }
        } else if local_stat(src).await? != local {
            return Err(Problem::Changed);
        }
        commit(job).await?;
        if replace {
            if !s.posix_rename(&temp, dst).await.map_err(remote_error)? {
                return Err(Problem::UnsafeReplace);
            }
        } else {
            s.rename(&temp, dst).await.map_err(remote_error)?;
        }
        Ok(())
    }
    .await;
    if let Err(err) = result {
        if interrupted(job, err) {
            let bytes = job.info.lock().unwrap().bytes;
            *job.checkpoint.lock().unwrap() = Some(Checkpoint {
                part: Part::Upload(temp),
                local,
                remote,
                bytes,
            });
        } else {
            let _ = s.remove_file(temp).await;
        }
    }
    result
}

async fn download(s: &SftpSession, src: &str, dst: &str, replace: bool, job: &Job) -> Result<()> {
    let local = local_stat(dst).await?;
    if local.is_some() != replace {
        return Err(Problem::Changed);
    }
    let remote = remote_stat(s, src).await?;
    let size = remote.ok_or(Problem::Missing)?.0;
    let mut input = s.open(src).await.map_err(remote_error)?;
    let prior = job.checkpoint.lock().unwrap().take();
    let (mut output, temp, start) = if let Some(check) = prior {
        let Part::Download(tmp) = check.part else {
            return Err(Problem::Changed);
        };
        let done = local_stat(tmp.to_str().ok_or(Problem::Invalid)?)
            .await?
            .ok_or(Problem::Missing)?
            .0;
        if local != check.local
            || remote != check.remote
            || done == 0
            || done > size
            || done > check.bytes
        {
            return Err(Problem::Changed);
        }
        input
            .seek(io::SeekFrom::Start(done))
            .await
            .map_err(stream_error)?;
        offset(job, done);
        (
            fs::OpenOptions::new()
                .append(true)
                .open(&tmp)
                .await
                .map_err(local_error)?,
            tmp,
            done,
        )
    } else {
        let (file, tmp) =
            tempfile::NamedTempFile::new_in(Path::new(dst).parent().ok_or(Problem::Invalid)?)
                .map_err(local_error)?
                .into_parts();
        (fs::File::from_std(file), tmp, 0)
    };
    let result = copy(input, &mut output, size - start, job).await;
    output.sync_all().await.map_err(local_error)?;
    drop(output);
    if let Err(err) = result {
        if interrupted(job, err) {
            let bytes = job.info.lock().unwrap().bytes;
            *job.checkpoint.lock().unwrap() = Some(Checkpoint {
                part: Part::Download(temp),
                local,
                remote,
                bytes,
            });
        }
        return Err(err);
    }
    if local_stat(temp.to_str().ok_or(Problem::Invalid)?)
        .await?
        .map(|m| m.0)
        != Some(size)
        || local_stat(dst).await? != local
        || remote_stat(s, src).await? != remote
    {
        return Err(Problem::Changed);
    }
    commit(job).await?;
    if replace {
        temp.persist(dst)
    } else {
        temp.persist_noclobber(dst)
    }
    .map_err(|e| local_error(e.error))
}
