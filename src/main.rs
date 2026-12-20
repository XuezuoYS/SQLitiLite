#![allow(non_snake_case)]
#![cfg_attr(all(windows, not(test)), windows_subsystem = "windows")]
mod backup;
mod csv;
mod database;
mod editing;
mod gui;
mod safety;
mod session;
mod settings;
mod sql;
mod terminalInput;
mod tui;
mod worker;
use anyhow::{Result, ensure};
fn remoteTerminal() -> bool {
    ["SSH_TTY", "SSH_CONNECTION", "SSH_CLIENT"]
        .iter()
        .any(|key| std::env::var_os(key).is_some())
}
fn main() -> Result<()> {
    let mut terminal = remoteTerminal()
        || (cfg!(target_os = "linux")
            && std::env::var_os("DISPLAY").is_none()
            && std::env::var_os("WAYLAND_DISPLAY").is_none());
    let mut path = None;
    for arg in std::env::args_os().skip(1) {
        if arg == "--tui" {
            terminal = true
        } else if arg == "--gui" {
            terminal = false
        } else {
            ensure!(path.is_none(), "一次只能打开一个文件");
            path = Some(arg.into())
        }
    }
    #[cfg(windows)]
    if terminal {
        use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole};
        // 只连接已有终端。若已连接或没有父控制台，由 TUI 检查实际输入输出。
        unsafe { AttachConsole(ATTACH_PARENT_PROCESS) };
    }
    let state = session::Session::withConfig(path, settings::path());
    if terminal {
        tui::run(state)
    } else {
        gui::run(state)
    }
}

mod filter;
#[cfg(test)]
mod tests;
