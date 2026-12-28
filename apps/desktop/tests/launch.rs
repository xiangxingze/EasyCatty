// No window should be opened or credentials requested for an unrelated launcher.
#[test]
fn rejects_unrelated_host_process() {
    let status = std::process::Command::new(env!("CARGO_BIN_EXE_desktop"))
        .arg(std::process::id().to_string())
        .status()
        .unwrap();
    assert_eq!(status.code(), Some(2));
}
