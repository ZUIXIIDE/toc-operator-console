use std::ffi::c_void;
use std::sync::atomic::Ordering;
use std::sync::{Mutex, OnceLock};

use operator_ipc::shm::{GRAPHICS_API_DX11, GRAPHICS_API_DX12};
use retour::GenericDetour;
use windows::core::{HRESULT, Interface, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_HARDWARE, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11CreateDeviceAndSwapChain, ID3D11Device, D3D11_CREATE_DEVICE_FLAG, D3D11_SDK_VERSION,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12CreateDevice, ID3D12CommandQueue, ID3D12Device,
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_MODE_DESC, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    IDXGISwapChain, DXGI_SWAP_CHAIN_DESC, DXGI_SWAP_EFFECT_DISCARD, DXGI_USAGE_RENDER_TARGET_OUTPUT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, RegisterClassW, UnregisterClassW,
    WINDOW_EX_STYLE, WNDCLASSW, WS_OVERLAPPEDWINDOW,
};

use crate::dx11_capture::Dx11Capturer;
use crate::dx12_capture::{Dx12Capturer, IN_BRIDGE_EXEC};
use crate::logger::{log_err, log_info, log_warn};
use crate::state::state;
use crate::ue_probe::discover_texture_chain;

type PresentFn = unsafe extern "system" fn(*mut c_void, u32, u32) -> HRESULT;
type ExecCmdListsFn = unsafe extern "system" fn(*mut c_void, u32, *const *mut c_void);

static PRESENT_DETOUR: OnceLock<GenericDetour<PresentFn>> = OnceLock::new();
static EXEC_DETOUR: OnceLock<GenericDetour<ExecCmdListsFn>> = OnceLock::new();

enum ActiveBackend {
    Uninitialized,
    Dx11(Dx11Capturer),
    Dx12(Dx12Capturer),
}

// SAFETY: Only accessed under BACKEND mutex on the game's Present thread.
unsafe impl Send for ActiveBackend {}

static BACKEND: OnceLock<Mutex<ActiveBackend>> = OnceLock::new();
static CAPTURED_D3D12_QUEUE: OnceLock<Mutex<Option<ID3D12CommandQueue>>> = OnceLock::new();

fn backend_lock() -> &'static Mutex<ActiveBackend> {
    BACKEND.get_or_init(|| Mutex::new(ActiveBackend::Uninitialized))
}

fn d3d12_queue_lock() -> &'static Mutex<Option<ID3D12CommandQueue>> {
    CAPTURED_D3D12_QUEUE.get_or_init(|| Mutex::new(None))
}

unsafe extern "system" fn dummy_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    DefWindowProcW(hwnd, msg, wparam, lparam)
}

/// Installs DXGI `Present` and D3D12 `ExecuteCommandLists` hooks by probing vtables
/// on short-lived dummy DX11/DX12 objects.
pub fn install_hooks() -> Result<(), String> {
    unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| format!("GetModuleHandleW: {e}"))?;
        let class_name: Vec<u16> = "RoNOperatorDummyWnd\0".encode_utf16().collect();

        let wc = WNDCLASSW {
            lpfnWndProc: Some(dummy_wnd_proc),
            hInstance: hinst.into(),
            lpszClassName: PCWSTR(class_name.as_ptr()),
            ..Default::default()
        };
        RegisterClassW(&wc);

        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            PCWSTR(class_name.as_ptr()),
            PCWSTR(class_name.as_ptr()),
            WS_OVERLAPPEDWINDOW,
            0,
            0,
            64,
            64,
            None,
            None,
            hinst,
            None,
        )
        .map_err(|e| format!("CreateWindowExW dummy failed: {e}"))?;

        // 1. Dummy DX11 SwapChain -> IDXGISwapChain::Present (vtable slot 8)
        let sc_desc = DXGI_SWAP_CHAIN_DESC {
            BufferDesc: DXGI_MODE_DESC {
                Width: 64,
                Height: 64,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                ..Default::default()
            },
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
            BufferCount: 1,
            OutputWindow: hwnd,
            Windowed: true.into(),
            SwapEffect: DXGI_SWAP_EFFECT_DISCARD,
            ..Default::default()
        };

        let mut dummy_sc: Option<IDXGISwapChain> = None;
        let mut dummy_dev: Option<ID3D11Device> = None;
        let sc_res = D3D11CreateDeviceAndSwapChain(
            None,
            D3D_DRIVER_TYPE_HARDWARE,
            None,
            D3D11_CREATE_DEVICE_FLAG(0),
            Some(&[D3D_FEATURE_LEVEL_11_0]),
            D3D11_SDK_VERSION,
            Some(&sc_desc),
            Some(&mut dummy_sc),
            Some(&mut dummy_dev),
            None,
            None,
        );

        let present_addr = if let (Ok(()), Some(sc)) = (sc_res, dummy_sc) {
            let vtbl = *(sc.as_raw() as *const *const usize);
            Some(*vtbl.add(8))
        } else {
            None
        };

        // 2. Dummy DX12 CommandQueue -> ID3D12CommandQueue::ExecuteCommandLists (vtable slot 10)
        let mut dummy_d12: Option<ID3D12Device> = None;
        let exec_addr = if D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut dummy_d12).is_ok() {
            if let Some(dev12) = dummy_d12 {
                let q_desc = D3D12_COMMAND_QUEUE_DESC {
                    Type: D3D12_COMMAND_LIST_TYPE_DIRECT,
                    ..Default::default()
                };
                if let Ok(q) = dev12.CreateCommandQueue::<ID3D12CommandQueue>(&q_desc) {
                    let vtbl = *(q.as_raw() as *const *const usize);
                    Some(*vtbl.add(10))
                } else {
                    None
                }
            } else {
                None
            }
        } else {
            None
        };

        let _ = DestroyWindow(hwnd);
        let _ = UnregisterClassW(PCWSTR(class_name.as_ptr()), hinst);

        if let Some(addr) = exec_addr {
            let target: ExecCmdListsFn = std::mem::transmute(addr);
            match GenericDetour::new(target, hooked_execute_command_lists) {
                Ok(detour) => {
                    if let Err(e) = detour.enable() {
                        log_warn(&format!("Failed to enable D3D12 ExecuteCommandLists hook: {e}"));
                    } else {
                        let _ = EXEC_DETOUR.set(detour);
                        log_info(&format!("Hooked D3D12 ExecuteCommandLists at 0x{addr:X}"));
                    }
                }
                Err(e) => log_warn(&format!("GenericDetour(ExecuteCommandLists) failed: {e}")),
            }
        }

        let Some(p_addr) = present_addr else {
            return Err("Could not resolve IDXGISwapChain::Present vtable address".into());
        };
        let target: PresentFn = std::mem::transmute(p_addr);
        let detour = GenericDetour::new(target, hooked_present)
            .map_err(|e| format!("GenericDetour(Present) failed: {e}"))?;
        detour
            .enable()
            .map_err(|e| format!("Enable Present hook failed: {e}"))?;
        let _ = PRESENT_DETOUR.set(detour);
        log_info(&format!("Hooked IDXGISwapChain::Present at 0x{p_addr:X}"));
        Ok(())
    }
}

unsafe extern "system" fn hooked_execute_command_lists(
    queue_raw: *mut c_void,
    num_lists: u32,
    lists: *const *mut c_void,
) {
    if !IN_BRIDGE_EXEC.with(|f| f.get()) && !queue_raw.is_null() {
        if let Ok(mut guard) = d3d12_queue_lock().try_lock() {
            if guard.is_none() {
                if let Some(unk) = windows::core::IUnknown::from_raw_borrowed(&queue_raw) {
                    if let Ok(q) = unk.cast::<ID3D12CommandQueue>() {
                        if q.GetDesc().Type == D3D12_COMMAND_LIST_TYPE_DIRECT {
                            *guard = Some(q);
                            log_info("Captured Ready or Not DIRECT ID3D12CommandQueue.");
                        }
                    }
                }
            }
        }
    }

    if let Some(detour) = EXEC_DETOUR.get() {
        detour.call(queue_raw, num_lists, lists);
    }
}

unsafe extern "system" fn hooked_present(
    swapchain_raw: *mut c_void,
    sync_interval: u32,
    flags: u32,
) -> HRESULT {
    let st = state();
    if !st.clearing.load(Ordering::SeqCst) {
        st.in_present.store(true, Ordering::SeqCst);
        on_present_frame(swapchain_raw);
        st.in_present.store(false, Ordering::SeqCst);
    }

    if let Some(detour) = PRESENT_DETOUR.get() {
        detour.call(swapchain_raw, sync_interval, flags)
    } else {
        HRESULT(0)
    }
}

unsafe fn on_present_frame(swapchain_raw: *mut c_void) {
    let st = state();
    let Some(unk) = windows::core::IUnknown::from_raw_borrowed(&swapchain_raw) else {
        return;
    };
    let Ok(sc) = unk.cast::<IDXGISwapChain>() else {
        return;
    };

    let Ok(mut backend) = backend_lock().try_lock() else {
        return;
    };

    // Lazy backend initialization matching the game's actual DirectX API
    if matches!(*backend, ActiveBackend::Uninitialized) {
        if let Ok(dev11) = sc.GetDevice::<ID3D11Device>() {
            match Dx11Capturer::new(dev11) {
                Ok(cap) => {
                    *backend = ActiveBackend::Dx11(cap);
                    st.graphics_api.store(GRAPHICS_API_DX11, Ordering::Relaxed);
                }
                Err(e) => {
                    log_err(&format!("DX11 init error: {e}"));
                    return;
                }
            }
        } else if let Ok(dev12) = sc.GetDevice::<ID3D12Device>() {
            let queue_opt = d3d12_queue_lock()
                .lock()
                .ok()
                .and_then(|g| g.clone());
            if let Some(queue) = queue_opt {
                match Dx12Capturer::new(dev12, queue) {
                    Ok(cap) => {
                        *backend = ActiveBackend::Dx12(cap);
                        st.graphics_api.store(GRAPHICS_API_DX12, Ordering::Relaxed);
                    }
                    Err(e) => {
                        log_err(&format!("DX12 init error: {e}"));
                        return;
                    }
                }
            } else {
                return; // Wait until ExecuteCommandLists captures the direct queue
            }
        } else {
            return;
        }
    }

    let (is_dx12, known_vtables): (bool, &[usize]) = match &*backend {
        ActiveBackend::Dx11(cap) => (false, cap.known_vtables()),
        ActiveBackend::Dx12(cap) => (true, cap.known_vtables()),
        ActiveBackend::Uninitialized => return,
    };
    let api_code = if is_dx12 {
        GRAPHICS_API_DX12
    } else {
        GRAPHICS_API_DX11
    };

    let Ok(mut queue) = st.queue.try_lock() else {
        return;
    };

    // 1. Run self-calibrating probe if requested (rate-limited to avoid ever stalling Present)
    static LAST_PROBE_MS: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    if let Some(req) = queue.probe_request.clone() {
        let now = operator_ipc::shm::now_ms();
        let prev = LAST_PROBE_MS.load(Ordering::Relaxed);
        if now.saturating_sub(prev) >= 250 {
            LAST_PROBE_MS.store(now, Ordering::Relaxed);
            if queue.rt_chain.is_none() && req.rt_addr != 0 {
                if let Some(chain) = discover_texture_chain(
                    req.rt_addr,
                    req.width,
                    req.height,
                    is_dx12,
                    known_vtables,
                ) {
                    queue.rt_chain = Some(chain);
                    queue.probe_request = None;
                }
            } else if queue.rt_chain.is_some() {
                queue.probe_request = None;
            }
        }
    }

    let calibrated = queue.rt_chain.is_some();

    let Ok(mut shm_guard) = st.shm.try_lock() else {
        return;
    };
    let Some(shm) = shm_guard.as_mut() else {
        return;
    };
    shm.touch_heartbeat(api_code, calibrated);

    let Some(rt_chain) = queue.rt_chain.clone() else {
        return;
    };

    // 2. Process at most 1 queued floor map capture after its UE5 RenderThread settle delay
    if let Some(front) = queue.pending_floors.front_mut() {
        if front.wait_frames > 0 {
            front.wait_frames -= 1;
            return;
        }
    }
    let Some(job) = queue.pending_floors.pop_front() else {
        return;
    };
    drop(queue);

    match &mut *backend {
        ActiveBackend::Dx11(cap) => {
            cap.capture_floor_job(&rt_chain, &job, shm);
        }
        ActiveBackend::Dx12(cap) => {
            cap.capture_floor_job(&rt_chain, &job, shm);
        }
        ActiveBackend::Uninitialized => {}
    }
}
