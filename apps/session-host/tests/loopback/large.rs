//! Opt-in, requires about 3 GiB free in the test target directory.
use super::*;
use protocol::files::{Plan, Side, State, Transfer};
use std::{
    io::{Read, Write},
    path::Path,
};

const SIZE: u64 = 1 << 30;
const NAME: &str = "大 文件.bin";

fn plan(from: Side, dir: &Path) -> Plan {
    Plan {
        options: Default::default(),
        dir: false,
        from,
        local: dir.to_str().unwrap().into(),
        remote: "/".into(),
        name: NAME.into(),
    }
}

fn compare(src: &Path, dest: &Path) {
    let mut a = fs::File::open(src).unwrap();
    let mut b = fs::File::open(dest).unwrap();
    assert_eq!(a.metadata().unwrap().len(), SIZE);
    assert_eq!(b.metadata().unwrap().len(), SIZE);
    let mut x = vec![0; 1 << 20];
    let mut y = x.clone();
    for i in 0..1024 {
        a.read_exact(&mut x).unwrap();
        b.read_exact(&mut y).unwrap();
        assert!(x == y, "different data at MiB {i}");
    }
}

async fn progress(p: &mut NamedPipeClient, id: u64) -> Transfer {
    loop {
        let Update::Transfers(tasks) = event(p).await else {
            panic!("transfer event missing")
        };
        let Some(job) = tasks.into_iter().find(|t| t.id == id) else {
            continue;
        };
        assert_eq!(job.session, COUNT);
        assert_eq!(job.target.user, format!("test-{COUNT}"));
        assert!(job.plan.name == NAME && job.plan.remote == "/");
        assert!(
            !matches!(job.state, State::Failed(_)),
            "transfer failed: {:?}",
            job.state
        );
        return job;
    }
}

pub async fn start(p: &mut NamedPipeClient) {
    let dir = env::current_dir().unwrap().join("local");
    let mut src = fs::File::create_new(dir.join(NAME)).unwrap();
    let mut block: Vec<_> = (0..1 << 20).map(|i| (i % 251) as u8).collect();
    for i in 0..1024u32 {
        block[..4].copy_from_slice(&i.to_le_bytes());
        src.write_all(&block).unwrap();
    }
    src.sync_all().unwrap();
    drop(src);
    send(p, &Request::Transfer(COUNT, plan(Side::Local, &dir), false))
        .await
        .unwrap();
    let checkpoint = loop {
        let job = progress(p, 1).await;
        if job.bytes > 0 {
            assert!(job.bytes < SIZE && job.state == State::Running);
            break job.bytes;
        }
    };
    fs::write("before", checkpoint.to_string()).unwrap();
    eprintln!("upload before detach: {checkpoint} bytes");
    send(p, &Request::Select(3)).await.unwrap();
    send(p, &Request::Key(3, Input::Text("during-upload".into())))
        .await
        .unwrap();
    loop {
        match receive(p).await.unwrap() {
            Update::Frame(3, f) if f.lines[0] == "during-upload" => break,
            Update::Frame(..) | Update::Transfers(_) | Update::Layout(_, Some(3)) => {}
            _ => panic!("terminal did not stay interactive"),
        }
    }
}

async fn complete(p: &mut NamedPipeClient, id: u64, mut last: u64) {
    let mut first = true;
    loop {
        let job = progress(p, id).await;
        assert!(job.bytes >= last && job.bytes <= SIZE);
        if first && id == 1 {
            assert!(job.bytes > last && job.bytes < SIZE && job.state == State::Running);
            eprintln!("upload after reattach: {} bytes", job.bytes);
        }
        first = false;
        if job.bytes / (128 << 20) > last / (128 << 20) {
            eprintln!("transfer {id}: {} MiB", job.bytes >> 20);
        }
        last = job.bytes;
        if job.state == State::Done {
            assert_eq!((job.bytes, job.total), (SIZE, SIZE));
            break;
        }
    }
}

pub async fn finish(p: &mut NamedPipeClient, first: Update) {
    assert!(
        matches!(first,Update::Layout(tabs,Some(3)) if tabs.len()==COUNT as usize && tabs.iter().all(|t|t.online))
    );
    assert!(matches!(receive(p).await.unwrap(),Update::Frame(3,f) if f.lines[0]=="during-upload"));
    let before = fs::read_to_string("before").unwrap().parse().unwrap();
    complete(p, 1, before).await;
    let dir = env::current_dir().unwrap();
    let src = dir.join("local").join(NAME);
    for i in 1..COUNT {
        assert!(!dir.join(format!("remote-{i}")).join(NAME).exists());
    }
    compare(&src, &dir.join(format!("remote-{COUNT}")).join(NAME));
    eprintln!("verified upload byte for byte");
    let dst = dir.join("download");
    fs::create_dir(&dst).unwrap();
    send(p, &Request::Select(COUNT)).await.unwrap();
    assert!(matches!(event(p).await, Update::Layout(_, Some(COUNT))));
    send(
        p,
        &Request::Transfer(COUNT, plan(Side::Remote, &dst), false),
    )
    .await
    .unwrap();
    complete(p, 2, 0).await;
    compare(&src, &dst.join(NAME));
    fs::write(dir.join("large-verified"), b"ok").unwrap();
    send(p, &Request::End).await.unwrap();
    while receive::<Update>(p).await.is_ok() {}
}
