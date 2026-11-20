fn main() {
    build_remote_agent();
    tauri_build::build()
}

fn build_remote_agent() {
    use sha2::{Digest, Sha256};
    use std::{env, fs, path::PathBuf, process::Command};

    let root = PathBuf::from(env::var_os("CARGO_MANIFEST_DIR").unwrap());
    let source = root.join("../native/remote-input-agent");
    println!("cargo:rerun-if-changed={}", source.join("src").display());
    println!(
        "cargo:rerun-if-changed={}",
        source.join("Cargo.toml").display()
    );
    println!(
        "cargo:rerun-if-changed={}",
        source.join("Cargo.lock").display()
    );
    if !env::var("TARGET").unwrap().starts_with("x86_64-pc-windows") {
        return;
    }
    // A separate, stable target directory avoids locking the parent Cargo build
    // and keeps an unchanged component's identity across application builds.
    let target = root.join("target/native-remote-agent");
    let release = env::var("PROFILE").unwrap() == "release";
    let mut command = Command::new(env::var_os("CARGO").unwrap());
    command
        .args(["build", "--lib", "--locked", "--manifest-path"])
        .arg(source.join("Cargo.toml"))
        .arg("--target-dir")
        .arg(&target);
    if release {
        command.arg("--release");
    }
    assert!(
        command
            .status()
            .expect("start native remote build")
            .success(),
        "native remote DLL build failed"
    );
    let dll = target
        .join(if release { "release" } else { "debug" })
        .join("opendesktools_remote_input_agent.dll");
    let bytes = fs::read(dll).expect("read native remote DLL");
    let output = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(output.join("remote-input-agent.dll"), &bytes).expect("embed native remote DLL");
    println!(
        "cargo:rustc-env=ODT_NATIVE_AGENT_SHA256={:x}",
        Sha256::digest(&bytes)
    );
}
