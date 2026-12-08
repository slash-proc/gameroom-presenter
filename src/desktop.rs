//! User-local Linux shell integration, including portable executable downloads.
use anyhow::{Context, Result};
use std::{
    fs,
    path::Path,
    process::{Command, Stdio},
};

pub fn install(replace_custom_entry: bool) -> Result<()> {
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(std::path::PathBuf::from)
        .filter(|path| path.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|home| Path::new(&home).join(".local/share")))
        .context("No user data directory")?;
    let executable = std::env::current_exe().context("Locate Gameroom executable")?;
    let executable = executable
        .to_str()
        .context("Executable path is not UTF-8")?;
    // X11 uses argv[0]'s basename for WM_CLASS, including versioned downloads.
    let invocation = std::env::args_os()
        .next()
        .unwrap_or_else(|| crate::APP_ID.into());
    let wm_class = Path::new(&invocation)
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or(crate::APP_ID);
    let icon_dir = data.join("icons/hicolor/512x512/apps");
    let applications = data.join("applications");
    fs::create_dir_all(&icon_dir).context("Create application icon directory")?;
    fs::create_dir_all(&applications).context("Create desktop entry directory")?;
    let icon_changed = write_if_changed(&icon_dir.join("gameroom.png"), crate::ICON_PNG)?;
    let entry = applications.join("gameroom.desktop");
    let managed = match fs::read_to_string(&entry) {
        Ok(existing) => existing
            .lines()
            .any(|line| line == "X-Gameroom-Managed=true"),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => true,
        Err(error) => return Err(error).context("Read desktop entry"),
    };
    let mut entry_changed = false;
    if replace_custom_entry || managed {
        let exec = escape_value(&format!("/usr/bin/env {}", quote_exec(executable)));
        let try_exec = escape_value(executable);
        let wm_class = escape_value(wm_class);
        let contents = format!(
            "[Desktop Entry]\nType=Application\nName=Gameroom\n\
             Comment=Share your desktop or an application window\n\
             Exec={exec}\nTryExec={try_exec}\nIcon=gameroom\nTerminal=false\n\
             Categories=AudioVideo;\nStartupWMClass={wm_class}\nX-Gameroom-Managed=true\n"
        );
        entry_changed = write_if_changed(&entry, contents.as_bytes())?;
    }
    if icon_changed {
        let _ = Command::new("gtk-update-icon-cache")
            .arg("--ignore-theme-index")
            .arg(data.join("icons/hicolor"))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    if entry_changed {
        let _ = Command::new("update-desktop-database")
            .arg(&applications)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    Ok(())
}

fn quote_exec(value: &str) -> String {
    let mut quoted = String::from("\"");
    for character in value.chars() {
        match character {
            '%' => quoted.push_str("%%"),
            '\\' | '"' | '$' | '`' => {
                quoted.push('\\');
                quoted.push(character);
            }
            _ => quoted.push(character),
        }
    }
    quoted.push('"');
    quoted
}

fn escape_value(value: &str) -> String {
    value
        .replace('\\', "\\\\")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
        .replace('\t', "\\t")
}

fn write_if_changed(path: &Path, contents: &[u8]) -> Result<bool> {
    if fs::read(path).is_ok_and(|existing| existing == contents) {
        return Ok(false);
    }
    let temporary = path.with_extension(format!("{}.new", std::process::id()));
    let result = (|| {
        fs::write(&temporary, contents)?;
        fs::rename(&temporary, path)
    })();
    if let Err(error) = result {
        let _ = fs::remove_file(temporary);
        return Err(error).with_context(|| format!("Write {}", path.display()));
    }
    Ok(true)
}
