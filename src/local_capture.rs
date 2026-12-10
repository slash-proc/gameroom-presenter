use anyhow::{Result, ensure};
#[cfg(bundled_local_capture)]
use anyhow::Context;
use std::path::PathBuf;

#[cfg(embedded_local_capture)]
unsafe extern "C" {
    fn gameroom_local_capture_main(
        argc: std::ffi::c_int,
        argv: *mut *mut std::ffi::c_char,
    ) -> std::ffi::c_int;
}

#[cfg(embedded_local_capture)]
pub fn run_embedded() -> ! {
    use std::ffi::CString;
    let mut args = std::env::args_os();
    let program = args
        .next()
        .unwrap_or_else(|| std::ffi::OsString::from("gameroom"));
    let _flag = args.next(); // "--local-capture"
    let mut cstrings = Vec::new();
    for arg in std::iter::once(program).chain(args) {
        cstrings.push(
            CString::new(arg.to_string_lossy().as_bytes())
                .unwrap_or_else(|_| CString::new("").unwrap()),
        );
    }
    let mut ptrs: Vec<*mut std::ffi::c_char> =
        cstrings.iter().map(|s| s.as_ptr() as *mut _).collect();
    ptrs.push(std::ptr::null_mut());
    let code = unsafe {
        gameroom_local_capture_main(cstrings.len() as std::ffi::c_int, ptrs.as_mut_ptr())
    };
    std::process::exit(code);
}

#[cfg(target_os = "linux")]
fn host_graphics_libraries() -> Option<Vec<PathBuf>> {
    // VA-API's loader and DRM support must match the installed driver. Mesa
    // drivers can expose only the current __vaDriverInit ABI, so preferring a
    // bundled older libva over the host loader can disable otherwise working GPUs.
    for directory in [
        "/usr/lib/x86_64-linux-gnu",
        "/lib/x86_64-linux-gnu",
        "/usr/lib64",
        "/lib64",
        "/usr/lib",
        "/lib",
    ] {
        let paths: Vec<_> = ["libdrm.so.2", "libva.so.2", "libva-drm.so.2"]
            .iter()
            .map(|name| PathBuf::from(directory).join(name))
            .collect();
        if paths.iter().all(|path| path.is_file()) {
            return Some(paths);
        }
    }
    None
}

#[derive(Clone, Debug, serde::Deserialize, PartialEq, Eq)]
pub struct Selection {
    pub selected: String,
    #[serde(default)]
    pub title: String,
}
impl Selection {
    pub fn host(&self) -> String {
        if self.selected == "desktop" {
            crate::model::LOCAL_CAPTURE_HOST.into()
        } else {
            format!("{}picker", crate::model::LOCAL_WINDOW_PREFIX)
        }
    }
}

#[derive(Clone, Debug, serde::Deserialize)]
pub struct CaptureWindow {
    pub id: String,
    pub title: String,
}
#[derive(Clone, Debug, serde::Deserialize)]
pub struct WindowList {
    pub picker: bool,
    pub windows: Vec<CaptureWindow>,
}

pub async fn windows() -> Result<WindowList> {
    let output = tokio::time::timeout(
        std::time::Duration::from_secs(10),
        command()?.arg("--list-windows").kill_on_drop(true).output(),
    )
    .await??;
    ensure!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(serde_json::from_slice(&output.stdout)?)
}

#[cfg(bundled_local_capture)]
mod bundled {
    include!(concat!(env!("OUT_DIR"), "/local-runtime.rs"));
}

#[cfg(bundled_local_capture)]
fn runtime() -> Result<PathBuf> {
    use std::io::Write;
    let root = crate::model::directory()
        .join("runtime")
        .join(bundled::IDENTITY);
    std::fs::create_dir_all(&root)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        for directory in [
            crate::model::directory(),
            root.parent().unwrap().into(),
            root.clone(),
        ] {
            std::fs::set_permissions(directory, std::fs::Permissions::from_mode(0o700))?;
        }
    }
    for &(name, digest, contents) in bundled::FILES {
        let target = root.join(name);
        let matches = std::fs::read(&target)
            .map(|bytes| hex::encode(openssl::sha::sha256(&bytes)) == digest)
            .unwrap_or(false);
        if matches {
            continue;
        }
        let parent = target.parent().unwrap();
        std::fs::create_dir_all(parent)?;
        let temporary = parent.join(format!(".{}.part", uuid::Uuid::new_v4()));
        let result = (|| -> Result<()> {
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o700);
            }
            let mut file = options.open(&temporary)?;
            file.write_all(contents)?;
            file.sync_all()?;
            // Windows cannot replace a file while a helper has it open. A
            // matching, versioned bundle needs no replacement during capture.
            if target.exists() {
                std::fs::remove_file(&target)?;
            }
            std::fs::rename(&temporary, &target)?;
            Ok(())
        })();
        let _ = std::fs::remove_file(temporary);
        result.with_context(|| format!("Extract local capture file {name}"))?;
    }
    Ok(root)
}

pub fn command() -> Result<tokio::process::Command> {
    let path;
    let runtime;
    let embedded;
    if let Some(override_path) = std::env::var_os("GAMESTREAM_LOCAL_CLIENT") {
        path = PathBuf::from(override_path);
        runtime = None;
        embedded = false;
    } else {
        #[cfg(embedded_local_capture)]
        {
            path = std::env::current_exe()?;
            runtime = None::<PathBuf>;
            embedded = true;
        }
        #[cfg(all(bundled_local_capture, not(embedded_local_capture)))]
        {
            let root = self::runtime()?;
            path = root.join(if cfg!(windows) {
                "gameroom-local.exe"
            } else {
                "gameroom-local"
            });
            runtime = Some(root);
            embedded = false;
        }
        #[cfg(all(not(bundled_local_capture), not(embedded_local_capture)))]
        {
            path = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join(if cfg!(windows) {
                "build/native-windows/gameroom-local.exe"
            } else {
                "build/native-linux/gameroom-local"
            });
            runtime = None::<PathBuf>;
            embedded = false;
        }
    }
    ensure!(
        path.is_file(),
        "Local capture helper is missing: {}",
        path.display()
    );
    let mut command = tokio::process::Command::new(path);
    if embedded {
        command.arg("--local-capture");
    }
    #[cfg(windows)]
    command.creation_flags(0x08000000);
    if let Some(root) = runtime {
        #[cfg(target_os = "linux")]
        {
            // Only this child sees the private native libraries. Preserve the
            // host driver search path after them for VA-API and NVIDIA drivers.
            let mut paths = vec![root.clone()];
            if let Some(existing) = std::env::var_os("LD_LIBRARY_PATH") {
                paths.extend(std::env::split_paths(&existing));
            }
            command.env("LD_LIBRARY_PATH", std::env::join_paths(paths)?);
            if let Some(libraries) = host_graphics_libraries() {
                // Preload just the host graphics group, retaining the private
                // capture/PipeWire libraries and the user's existing preloads.
                let mut preload = std::env::join_paths(libraries)?;
                if let Some(existing) =
                    std::env::var_os("LD_PRELOAD").filter(|value| !value.is_empty())
                {
                    preload.push(":");
                    preload.push(existing);
                }
                command.env("LD_PRELOAD", preload);
            }
            command.env("SPA_PLUGIN_DIR", root.join("spa-0.2"));
            command.env("PIPEWIRE_MODULE_DIR", root.join("pipewire-0.3"));
            command.env("PIPEWIRE_CONFIG_DIR", root.join("pipewire"));
            command.env("PIPEWIRE_CONFIG_NAME", "gameroom-client.conf");
            command.env_remove("PIPEWIRE_CONFIG_PREFIX");
        }
        #[cfg(not(target_os = "linux"))]
        let _ = root;
    }
    command.env(
        "GAMEROOM_PORTAL_TOKEN_FILE",
        crate::model::directory().join("screen-restore-token"),
    );
    command.env("GAMEROOM_PRESENTER_PID", std::process::id().to_string());
    Ok(command)
}

pub fn smoke_test() -> Result<()> {
    for probe in [
        "--probe",
        #[cfg(target_os = "linux")]
        "--pipewire-smoke-test",
    ] {
        let output = command()?.as_std_mut().arg(probe).output()?;
        ensure!(
            output.status.success(),
            "Bundled local capture cannot start: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        let response: serde_json::Value = serde_json::from_slice(&output.stdout)?;
        ensure!(
            response["protocol"] == 1,
            "Unsupported local capture helper"
        );
    }
    Ok(())
}
