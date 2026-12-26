use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use operator_ipc::shm::now_ms;
use windows::Win32::Foundation::HMODULE;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;

static LOG_FILE: OnceLock<Mutex<Option<File>>> = OnceLock::new();

pub fn init_logger(module: HMODULE) {
    let mut path = dll_directory(module).unwrap_or_else(|| std::env::temp_dir());
    path.push("ron_operator_bridge.log");
    let file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&path)
        .ok();
    let _ = LOG_FILE.set(Mutex::new(file));
    log_info(&format!("Logger initialized at {}", path.display()));
}

pub fn dll_directory(module: HMODULE) -> Option<PathBuf> {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(module, &mut buf) } as usize;
    if len == 0 || len >= buf.len() {
        return None;
    }
    let s = String::from_utf16_lossy(&buf[..len]);
    PathBuf::from(s).parent().map(|p| p.to_path_buf())
}

pub fn log_info(msg: &str) {
    write_line("INFO", msg);
}

pub fn log_warn(msg: &str) {
    write_line("WARN", msg);
}

pub fn log_err(msg: &str) {
    write_line("ERROR", msg);
}

fn write_line(level: &str, msg: &str) {
    if let Some(lock) = LOG_FILE.get() {
        if let Ok(mut guard) = lock.lock() {
            if let Some(file) = guard.as_mut() {
                let _ = writeln!(file, "[{}][{}] {}", now_ms(), level, msg);
                let _ = file.flush();
            }
        }
    }
}
