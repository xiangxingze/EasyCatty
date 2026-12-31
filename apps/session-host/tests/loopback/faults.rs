//! Deterministic service faults on temporary roots, including a real TCP shutdown.
use super::*;
use protocol::files::{Plan, Problem, Side, State};

pub async fn run(p: &mut NamedPipeClient) {
    let base = env::current_dir().unwrap();
    let local = base.join("local");
    let remote = base.join(format!("remote-{COUNT}"));
    let name = "测试 文件";
    let data = vec![42u8; 2 << 20];
    let mut disconnected = false;
    for (n, (folder, from, expected)) in [
        ("slow", Side::Local, State::Failed(Problem::Canceled)),
        ("slow", Side::Local, State::Done),
        ("slow", Side::Remote, State::Failed(Problem::Canceled)),
        ("denied", Side::Local, State::Failed(Problem::Permission)),
        ("full", Side::Local, State::Failed(Problem::Full)),
        ("cut", Side::Local, State::Failed(Problem::Disconnected)),
    ]
    .into_iter()
    .enumerate()
    {
        let id = n as u64 + 1;
        let dest_dir = remote.join(folder);
        fs::create_dir_all(&dest_dir).unwrap();
        let a = local.join(name);
        let b = dest_dir.join(name);
        let (source, dest) = if from == Side::Local { (a, b) } else { (b, a) };
        if n != 1 {
            fs::write(&source, &data).unwrap();
            fs::write(&dest, b"original").unwrap();
        }
        let plan = Plan {
            options: Default::default(),
            dir: false,
            from,
            local: local.to_str().unwrap().into(),
            remote: format!("/{folder}"),
            name: name.into(),
        };
        send(p, &Request::Transfer(COUNT, plan, true))
            .await
            .unwrap();
        let mut canceled = false;
        loop {
            let tasks = match event(p).await {
                Update::Disconnected(COUNT) => {
                    disconnected = true;
                    continue;
                }
                Update::Transfers(tasks) => tasks,
                _ => panic!("unexpected transfer event"),
            };
            let Some(job) = tasks.iter().find(|t| t.id == id) else {
                continue;
            };
            if !canceled && expected == State::Failed(Problem::Canceled) && job.bytes > 0 {
                assert!(job.bytes < job.total && job.state == State::Running);
                send(p, &Request::CancelTransfer(id)).await.unwrap();
                canceled = true;
            }
            if !job.state.active() {
                assert_eq!(job.state, expected, "case {n}");
                break;
            }
        }
        if expected == State::Done {
            assert!(fs::read(&dest).unwrap() == data);
        } else {
            assert_eq!(fs::read(&dest).unwrap(), b"original");
        }
        if folder != "cut" {
            assert_eq!(fs::read_dir(&dest_dir).unwrap().count(), 1);
            assert_eq!(fs::read_dir(&local).unwrap().count(), 2);
        }
        eprintln!("verified transfer {id}: {expected:?}");
    }
    if !disconnected {
        assert!(matches!(event(p).await, Update::Disconnected(COUNT)))
    }
    mark(p, 9, "after-cut".into()).await;
    fs::write(base.join("faults-verified"), b"ok").unwrap();
    send(p, &Request::End).await.unwrap();
    while receive::<Update>(p).await.is_ok() {}
}
