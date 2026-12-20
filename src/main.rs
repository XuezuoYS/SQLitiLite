#![allow(non_snake_case)]
mod backup;
mod csv;
mod database;
mod dropColumn;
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
    if !terminal {
        // 保留默认控制台子系统，让 PowerShell 等待 TUI 退出。只有 GUI 需要脱离控制台。
        unsafe { windows_sys::Win32::System::Console::FreeConsole() };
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
