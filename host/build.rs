use std::process::Command;
fn main() {
    println!("cargo:rerun-if-changed=csrc/cap.c");
    println!("cargo:rerun-if-changed=shaders/astc.comp");
    let out = std::env::var("OUT_DIR").unwrap();
    assert!(Command::new("glslc").args(["--target-env=vulkan1.3", "-O", "shaders/astc.comp", "-o"]).arg(format!("{out}/astc.spv")).status().unwrap().success());
    let pc = Command::new("pkg-config").args(["--cflags", "libpipewire-0.3"]).output().unwrap();
    let mut b = cc::Build::new();
    b.file("csrc/cap.c").flag("-Wno-unused-parameter").flag("-Wno-missing-field-initializers");
    for f in String::from_utf8(pc.stdout).unwrap().split_whitespace() { b.flag(f); }
    b.compile("cap");
    println!("cargo:rustc-link-lib=pipewire-0.3");
}
