// All three Windows binaries use icon ID 1, the ID that GPUI loads.
pub fn main() {
    println!("cargo:rerun-if-changed=../windows_icon.rs");
    println!("cargo:rerun-if-changed=../../assets/brand/easycatty.rc");
    println!("cargo:rerun-if-changed=../../assets/brand/easycatty.ico");
    embed_resource::compile("../../assets/brand/easycatty.rc", embed_resource::NONE)
        .manifest_required()
        .expect("failed to embed the EasyCatty icon");
}
