use std::ffi::{CString, c_char, c_int};

unsafe extern "C" {
    fn gameroom_capture_main(argc: c_int, argv: *mut *mut c_char) -> c_int;
}

pub fn run() -> ! {
    let mut args: Vec<_> = std::iter::once("gameroom-capture".into())
        .chain(std::env::args_os().skip(2))
        .map(|arg| {
            CString::new(arg.to_string_lossy().as_bytes())
                .expect("OS arguments cannot contain NUL bytes")
                .into_bytes_with_nul()
        })
        .collect();
    let argc = args.len() as c_int;
    let mut argv: Vec<_> = args.iter_mut().map(|arg| arg.as_mut_ptr().cast()).collect();
    argv.push(std::ptr::null_mut());
    // Keep ownership of the writable, NUL-terminated argument buffers until capture exits.
    let status = unsafe { gameroom_capture_main(argc, argv.as_mut_ptr()) };
    std::process::exit(status);
}

pub fn smoke_test() -> anyhow::Result<()> {
    let output = std::process::Command::new(std::env::current_exe()?)
        .args(["--capture", "--launch-params"])
        .output()?;
    anyhow::ensure!(
        output.status.success() && String::from_utf8_lossy(&output.stdout).contains("corever="),
        "Bundled capture did not return launch parameters: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    Ok(())
}
