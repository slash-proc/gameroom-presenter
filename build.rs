use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rustc-check-cfg=cfg(bundled_capture)");
    println!("cargo:rerun-if-env-changed=GAMEROOM_CAPTURE_BUILD");
    let Some(directory) = env::var_os("GAMEROOM_CAPTURE_BUILD") else {
        return;
    };

    let directory = PathBuf::from(directory);
    for (subdirectory, library) in [
        ("", "gameroom_capture"),
        ("moonlight", "moonlight-common-c"),
        ("moonlight/enet", "enet"),
    ] {
        let path = directory.join(subdirectory);
        println!(
            "cargo:rerun-if-changed={}",
            path.join(format!("lib{library}.a")).display()
        );
        println!("cargo:rustc-link-search=native={}", path.display());
        println!("cargo:rustc-link-lib=static={library}");
    }
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        for library in ["winmm", "ws2_32", "crypt32", "bcrypt"] {
            println!("cargo:rustc-link-lib={library}");
        }
    }
    println!("cargo:rustc-cfg=bundled_capture");
}
