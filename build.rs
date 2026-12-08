use std::{env, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-env-changed=GAMEROOM_VERSION");
    println!("cargo:rerun-if-env-changed=GAMEROOM_BUILD_NUMBER");
    for path in [
        "src",
        "native",
        "scripts",
        "images",
        "packaging",
        "third_party",
        "examples",
        "docs",
        ".github",
        "Cargo.toml",
        "Cargo.lock",
        "build.rs",
        "Dockerfile",
        "compose.yaml",
        "README.md",
        "THIRD_PARTY.md",
        "dependencies.json",
        ".git/HEAD",
        ".git/refs",
        ".git/packed-refs",
    ] {
        println!("cargo:rerun-if-changed={path}");
    }
    let version = std::process::Command::new("bash")
        .arg("scripts/build-version.sh")
        .current_dir(env::var_os("CARGO_MANIFEST_DIR").unwrap())
        .output()
        .expect("Run the build version resolver");
    assert!(
        version.status.success(),
        "Resolve build version: {}",
        String::from_utf8_lossy(&version.stderr)
    );
    let version = String::from_utf8(version.stdout).expect("Build version is UTF-8");
    println!("cargo:rustc-env=GAMEROOM_VERSION={}", version.trim());
    println!("cargo:rerun-if-env-changed=WINDRES");
    if env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows")
        && env::var_os("CARGO_FEATURE_GUI").is_some()
    {
        let resource = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("gameroom-icon.o");
        let status = std::process::Command::new(
            env::var_os("WINDRES").unwrap_or_else(|| "x86_64-w64-mingw32-windres".into()),
        )
        .args(["-i", "packaging/windows/gameroom.rc", "-O", "coff", "-o"])
        .arg(&resource)
        .status()
        .expect("Compile Windows icon with the MinGW resource compiler");
        assert!(status.success(), "Compile Windows executable icon");
        println!("cargo:rustc-link-arg-bin=Gameroom={}", resource.display());
    }
    println!("cargo:rustc-check-cfg=cfg(bundled_local_capture)");
    println!("cargo:rerun-if-env-changed=GAMEROOM_LOCAL_CAPTURE_DIR");
    if let Some(directory) = env::var_os("GAMEROOM_LOCAL_CAPTURE_DIR") {
        let directory = PathBuf::from(directory)
            .canonicalize()
            .expect("Local capture bundle exists");
        let manifest = directory.join("manifest");
        println!("cargo:rerun-if-changed={}", manifest.display());
        let identity =
            std::fs::read_to_string(directory.join("identity")).expect("Local capture identity");
        let mut source = format!(
            "pub const IDENTITY: &str = {:?};\npub const FILES: &[(&str, &str, &[u8])] = &[\n",
            identity.trim()
        );
        for line in std::fs::read_to_string(manifest)
            .expect("Local capture manifest")
            .lines()
        {
            let (digest, name) = line.split_once("  ").expect("SHA-256 manifest entry");
            let name = name.strip_prefix("./").unwrap_or(name);
            let path = directory.join(name);
            println!("cargo:rerun-if-changed={}", path.display());
            source.push_str(&format!(
                "({name:?}, {digest:?}, include_bytes!({:?})),\n",
                path
            ));
        }
        source.push_str("];\n");
        let output = PathBuf::from(env::var_os("OUT_DIR").unwrap()).join("local-runtime.rs");
        std::fs::write(output, source).expect("Write local capture asset table");
        println!("cargo:rustc-cfg=bundled_local_capture");
    }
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
