#![cfg_attr(windows, windows_subsystem = "windows")]

use std::env;
use std::process::{Command, Stdio};

#[cfg(windows)]
use std::os::windows::process::CommandExt;

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn main() {
    let exe = match env::current_exe() {
        Ok(p) => p,
        Err(_) => return,
    };
    let dir = match exe.parent() {
        Some(d) => d,
        None => return,
    };
    let febeco_cli = dir.join(if cfg!(windows) {
        "febeco.exe"
    } else {
        "febeco"
    });

    let mut cmd = Command::new(&febeco_cli);
    cmd.arg("start")
        .args(env::args_os().skip(1))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);

    if let Ok(mut child) = cmd.spawn() {
        let _ = child.wait();
    }
}
