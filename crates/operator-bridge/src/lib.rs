mod dx11_capture;
mod dx12_capture;
mod dx_hook;
mod logger;
mod pipe_server;
pub mod shaders;
mod state;
mod ue_probe;

use std::ffi::c_void;
use std::sync::atomic::{AtomicBool, Ordering};

use windows::Win32::Foundation::{BOOL, HMODULE, TRUE};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;

static INITIALIZED: AtomicBool = AtomicBool::new(false);

fn start_bridge(module_raw: usize) {
    if INITIALIZED.swap(true, Ordering::SeqCst) {
        return;
    }
    let module = HMODULE(module_raw as *mut c_void);
    logger::init_logger(module);
    logger::log_info("RoN Operator Map Bridge DLL starting...");

    let st = state::state();
    if let Some(dir) = logger::dll_directory(module) {
        let _ = st.dll_dir.set(dir);
    }

    // Start the Named Pipe server for UE4SS Lua control & telemetry messages.
    pipe_server::spawn_pipe_server();

    // Install DX11 / DX12 hooks on a short delay so the game's graphics runtime is loaded.
    std::thread::Builder::new()
        .name("ron-op-dxhook".into())
        .spawn(|| {
            std::thread::sleep(std::time::Duration::from_millis(500));
            if let Err(e) = dx_hook::install_hooks() {
                logger::log_err(&format!("Failed to install DirectX hooks: {e}"));
            }
        })
        .ok();
}

/// No-op C export used by UE4SS Lua's `package.loadlib(dll_path, "ron_operator_bridge_noop")`.
/// Never touches `lua_State*`, avoiding Lua C-API symbol mismatches with UE4SS.dll.
#[no_mangle]
pub extern "C" fn ron_operator_bridge_noop(_lua_state: *mut c_void) -> i32 {
    0
}

#[no_mangle]
pub extern "system" fn DllMain(module: HMODULE, reason: u32, _reserved: *mut c_void) -> BOOL {
    if reason == DLL_PROCESS_ATTACH {
        let raw = module.0 as usize;
        std::thread::Builder::new()
            .name("ron-op-init".into())
            .spawn(move || start_bridge(raw))
            .ok();
    }
    TRUE
}
