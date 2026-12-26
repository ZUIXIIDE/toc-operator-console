use std::ffi::OsStr;
use std::io::{BufRead, BufReader};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::FromRawHandle;
use std::sync::atomic::Ordering;

use operator_ipc::protocol::ControlMessage;
use operator_ipc::shm::MAX_FLOORS;
use operator_ipc::CONTROL_PIPE_NAME;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{CloseHandle, ERROR_PIPE_CONNECTED, INVALID_HANDLE_VALUE};
use windows::Win32::Storage::FileSystem::{FILE_FLAGS_AND_ATTRIBUTES, PIPE_ACCESS_INBOUND};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, DisconnectNamedPipe, PIPE_READMODE_BYTE, PIPE_TYPE_BYTE,
    PIPE_UNLIMITED_INSTANCES, PIPE_WAIT,
};

use crate::logger::{log_err, log_info, log_warn};
use crate::state::{state, BridgeState, PendingFloorCapture, ProbeRequest};

pub fn spawn_pipe_server() {
    std::thread::Builder::new()
        .name("ron-op-pipe".into())
        .spawn(pipe_loop)
        .ok();
    std::thread::Builder::new()
        .name("ron-op-cmdfwd".into())
        .spawn(command_forwarder_loop)
        .ok();
}

/// Watches the 2-way `SharedCommandMailbox` written by `RoNOperatorConsole.exe` (Desktop or Web)
/// and writes a lightweight `ron_operator_cmd.txt` file next to the DLL so UE4SS Lua applies
/// live Unlit/Lit, Ceiling-Slice Height, HD 2x2 Stitch, and Re-Capture commands immediately.
fn command_forwarder_loop() {
    let mut last_seq = 0u64;
    loop {
        std::thread::sleep(std::time::Duration::from_millis(60));
        let st = state();
        let snapshot = if let Ok(guard) = st.shm.lock() {
            guard.as_ref().map(|shm| {
                let c = &shm.layout().commands;
                (
                    c.cmd_seq.load(Ordering::Acquire),
                    c.visual_mode.load(Ordering::Relaxed),
                    c.slice_height_cm.load(Ordering::Relaxed),
                    c.hd_stitch.load(Ordering::Relaxed),
                    c.exposure_ev_x10.load(Ordering::Relaxed),
                    c.recapture_seq.load(Ordering::Relaxed),
                    c.rescan_seq.load(Ordering::Relaxed),
                )
            })
        } else {
            None
        };

        if let Some((seq, mode, slice, hd, exp_x10, recap, rescan)) = snapshot {
            if seq != last_seq {
                last_seq = seq;
                if let Some(dir) = st.dll_dir.get() {
                    let path = dir.join("ron_operator_cmd.txt");
                    let body = format!(
                        "seq={seq}\nmode={mode}\nslice={slice}\nhd={hd}\nexposure={exp_x10}\nrecapture={recap}\nrescan={rescan}\n"
                    );
                    let _ = std::fs::write(&path, body);
                    log_info(&format!(
                        "Forwarded 2-way TOC command seq={seq} (mode={mode}, slice={slice}cm, hd={hd}, ev={:.1}, recapture={recap}, rescan={rescan})",
                        exp_x10 as f32 / 10.0
                    ));
                }
            }
        }
    }
}

fn pipe_loop() {
    let wide_name: Vec<u16> = OsStr::new(CONTROL_PIPE_NAME)
        .encode_wide()
        .chain(std::iter::once(0))
        .collect();

    log_info(&format!("Named pipe server starting on {CONTROL_PIPE_NAME}"));

    loop {
        unsafe {
            let pipe = CreateNamedPipeW(
                PCWSTR(wide_name.as_ptr()),
                FILE_FLAGS_AND_ATTRIBUTES(PIPE_ACCESS_INBOUND.0),
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT,
                PIPE_UNLIMITED_INSTANCES,
                128 * 1024,
                128 * 1024,
                0,
                None,
            );

            if pipe == INVALID_HANDLE_VALUE {
                log_err("CreateNamedPipeW failed; retrying in 1s");
                std::thread::sleep(std::time::Duration::from_secs(1));
                continue;
            }

            let connected = match ConnectNamedPipe(pipe, None) {
                Ok(()) => true,
                Err(e) => e.code() == ERROR_PIPE_CONNECTED.to_hresult(),
            };

            if !connected {
                let _ = CloseHandle(pipe);
                continue;
            }

            log_info("UE4SS Lua controller connected to control pipe.");

            let file = std::fs::File::from_raw_handle(pipe.0 as *mut _);
            let mut reader = BufReader::new(file);
            let mut line = String::new();
            loop {
                line.clear();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) => {
                        let trimmed = line.trim();
                        if !trimmed.is_empty() {
                            handle_message(trimmed);
                        }
                    }
                }
            }

            let _ = DisconnectNamedPipe(pipe);
            drop(reader);
            log_info("UE4SS Lua controller disconnected; waiting for next connection.");
        }
    }
}

fn handle_message(json_line: &str) {
    match serde_json::from_str::<ControlMessage>(json_line) {
        Ok(ControlMessage::Probe {
            rt_addr,
            width,
            height,
        }) => {
            log_info(&format!(
                "Received Probe request: RT=0x{rt_addr:X} ({width}x{height})"
            ));
            state().set_probe(ProbeRequest {
                rt_addr,
                width,
                height,
            });
        }
        Ok(ControlMessage::CaptureFloor {
            mission_name,
            floor_index,
            floor_name,
            z_min,
            z_max,
            floor_z,
            rt_addr,
            rt_width,
            rt_height,
            visual_mode,
            quadrant,
            map_bounds,
        }) => {
            if (floor_index as usize) < MAX_FLOORS && rt_addr != 0 {
                state().enqueue_floor_capture(
                    &mission_name,
                    PendingFloorCapture {
                        floor_index: floor_index as usize,
                        floor_name,
                        z_min,
                        z_max,
                        floor_z,
                        rt_addr,
                        rt_width: BridgeState::clamp_rt_dim(rt_width),
                        rt_height: BridgeState::clamp_rt_dim(rt_height),
                        visual_mode,
                        quadrant,
                        map_bounds,
                        // Wait 3 Present frames so UE5's RenderThread completes CaptureScene()
                        wait_frames: 3,
                    },
                );
            }
        }
        Ok(ControlMessage::WorldSync {
            mission_name,
            mission_elapsed_sec,
            floors_meta,
            officers,
            doors,
            entities,
            objectives,
        }) => {
            state().update_world(
                &mission_name,
                mission_elapsed_sec,
                floors_meta,
                officers,
                doors,
                entities,
                objectives,
            );
        }
        Ok(ControlMessage::ClearWorld) => {
            state().clear_world_and_drain();
        }
        Err(e) => {
            let sample: String = json_line.chars().take(200).collect();
            log_warn(&format!("Ignoring malformed control message: {e} | {sample}"));
        }
    }
}
