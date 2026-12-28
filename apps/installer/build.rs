use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(embedded_payload)");
    println!("cargo:rerun-if-env-changed=EASYCATTY_PAYLOAD_DIR");
    let Ok(dir) = env::var("EASYCATTY_PAYLOAD_DIR") else {
        return;
    };
    let dir = PathBuf::from(dir);
    let out = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR missing"));
    for name in ["session-host.exe", "desktop.exe"] {
        let src = dir.join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        assert!(src.is_file(), "missing release payload binary: {name}");
        fs::copy(&src, out.join(name)).expect("failed to stage embedded payload");
    }
    println!("cargo:rustc-cfg=embedded_payload");
}
