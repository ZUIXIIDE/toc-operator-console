use std::cell::Cell;

use operator_ipc::shm::ShmHandle;
use windows::core::Interface;
use windows::Win32::Foundation::{CloseHandle, HANDLE, RECT};
use windows::Win32::Graphics::Direct3D::D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST;
use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};
use windows::Win32::System::Threading::{CreateEventW, WaitForSingleObject, INFINITE};

use crate::logger::{log_err, log_info};
use crate::shaders::{compile_blit_shaders, resolve_srv_format};
use crate::state::PendingFloorCapture;
use crate::ue_probe::{follow_chain, read_usize_safe};

thread_local! {
    pub static IN_BRIDGE_EXEC: Cell<bool> = const { Cell::new(false) };
}

fn align_up(val: usize, align: usize) -> usize {
    (val + align - 1) & !(align - 1)
}

struct Dx12MapBuffers {
    width: u32,
    height: u32,
    row_pitch: usize,
    rt_res: ID3D12Resource,
    rtv_handle: D3D12_CPU_DESCRIPTOR_HANDLE,
    readback: ID3D12Resource,
}

impl Dx12MapBuffers {
    fn new(
        device: &ID3D12Device,
        rtv_handle: D3D12_CPU_DESCRIPTOR_HANDLE,
        width: u32,
        height: u32,
    ) -> Result<Self, String> {
        let row_pitch = align_up(
            (width as usize) * 4,
            D3D12_TEXTURE_DATA_PITCH_ALIGNMENT as usize,
        );
        let rb_size = (row_pitch * (height as usize)) as u64;

        unsafe {
            let default_heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let rt_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: width as u64,
                Height: height,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
                Flags: D3D12_RESOURCE_FLAG_ALLOW_RENDER_TARGET,
                ..Default::default()
            };
            let mut rt_res: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &default_heap,
                    D3D12_HEAP_FLAG_NONE,
                    &rt_desc,
                    D3D12_RESOURCE_STATE_COPY_SOURCE,
                    None,
                    &mut rt_res,
                )
                .map_err(|e| format!("DX12 CreateCommittedResource(RT) failed: {e}"))?;
            let rt_res = rt_res.unwrap();
            device.CreateRenderTargetView(&rt_res, None, rtv_handle);

            let rb_heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_READBACK,
                ..Default::default()
            };
            let rb_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
                Width: rb_size,
                Height: 1,
                DepthOrArraySize: 1,
                MipLevels: 1,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
                ..Default::default()
            };
            let mut rb: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &rb_heap,
                    D3D12_HEAP_FLAG_NONE,
                    &rb_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut rb,
                )
                .map_err(|e| format!("DX12 CreateCommittedResource(RB) failed: {e}"))?;

            Ok(Self {
                width,
                height,
                row_pitch,
                rt_res,
                rtv_handle,
                readback: rb.unwrap(),
            })
        }
    }
}

pub struct Dx12Capturer {
    device: ID3D12Device,
    queue: ID3D12CommandQueue,
    allocator: ID3D12CommandAllocator,
    cmd_list: ID3D12GraphicsCommandList,
    root_sig: ID3D12RootSignature,
    pso: ID3D12PipelineState,
    rtv_heap: ID3D12DescriptorHeap,
    srv_heap: ID3D12DescriptorHeap,
    fence: ID3D12Fence,
    fence_event: HANDLE,
    next_fence: u64,
    map_bufs: Option<Dx12MapBuffers>,
    scratch_rgba: Vec<u8>,
    known_vtables: Vec<usize>,
}

impl Drop for Dx12Capturer {
    fn drop(&mut self) {
        unsafe {
            if !self.fence_event.is_invalid() {
                let _ = CloseHandle(self.fence_event);
            }
        }
    }
}

impl Dx12Capturer {
    pub fn new(device: ID3D12Device, queue: ID3D12CommandQueue) -> Result<Self, String> {
        let shaders = compile_blit_shaders()?;
        unsafe {
            let srv_range = D3D12_DESCRIPTOR_RANGE {
                RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
                NumDescriptors: 1,
                BaseShaderRegister: 0,
                RegisterSpace: 0,
                OffsetInDescriptorsFromTableStart: 0,
            };
            let params = [
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        Constants: D3D12_ROOT_CONSTANTS {
                            ShaderRegister: 0,
                            RegisterSpace: 0,
                            Num32BitValues: 4,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
                D3D12_ROOT_PARAMETER {
                    ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
                    Anonymous: D3D12_ROOT_PARAMETER_0 {
                        DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                            NumDescriptorRanges: 1,
                            pDescriptorRanges: &srv_range,
                        },
                    },
                    ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                },
            ];
            let static_sampler = D3D12_STATIC_SAMPLER_DESC {
                Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
                ComparisonFunc: D3D12_COMPARISON_FUNC_NEVER,
                MaxLOD: f32::MAX,
                ShaderRegister: 0,
                RegisterSpace: 0,
                ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
                ..Default::default()
            };
            let rs_desc = D3D12_ROOT_SIGNATURE_DESC {
                NumParameters: params.len() as u32,
                pParameters: params.as_ptr(),
                NumStaticSamplers: 1,
                pStaticSamplers: &static_sampler,
                Flags: D3D12_ROOT_SIGNATURE_FLAG_NONE,
            };
            let mut sig_blob = None;
            D3D12SerializeRootSignature(
                &rs_desc,
                D3D_ROOT_SIGNATURE_VERSION_1,
                &mut sig_blob,
                None,
            )
            .map_err(|e| format!("D3D12SerializeRootSignature failed: {e}"))?;
            let sig_blob = sig_blob.unwrap();
            let sig_bytes = std::slice::from_raw_parts(
                sig_blob.GetBufferPointer() as *const u8,
                sig_blob.GetBufferSize(),
            );
            let root_sig: ID3D12RootSignature = device
                .CreateRootSignature(0, sig_bytes)
                .map_err(|e| format!("DX12 CreateRootSignature failed: {e}"))?;

            let mut blend_state = D3D12_BLEND_DESC::default();
            blend_state.RenderTarget[0].RenderTargetWriteMask = D3D12_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let raster_state = D3D12_RASTERIZER_DESC {
                FillMode: D3D12_FILL_MODE_SOLID,
                CullMode: D3D12_CULL_MODE_NONE,
                DepthClipEnable: false.into(),
                ..Default::default()
            };
            let mut rtv_formats = [Default::default(); 8];
            rtv_formats[0] = DXGI_FORMAT_R8G8B8A8_UNORM;

            let pso_desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
                pRootSignature: std::mem::ManuallyDrop::new(Some(root_sig.clone())),
                VS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: shaders.vs_bytecode.as_ptr() as *const _,
                    BytecodeLength: shaders.vs_bytecode.len(),
                },
                PS: D3D12_SHADER_BYTECODE {
                    pShaderBytecode: shaders.ps_bytecode.as_ptr() as *const _,
                    BytecodeLength: shaders.ps_bytecode.len(),
                },
                BlendState: blend_state,
                SampleMask: u32::MAX,
                RasterizerState: raster_state,
                PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
                NumRenderTargets: 1,
                RTVFormats: rtv_formats,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let pso: ID3D12PipelineState = device
                .CreateGraphicsPipelineState(&pso_desc)
                .map_err(|e| format!("DX12 CreateGraphicsPipelineState failed: {e}"))?;
            std::mem::ManuallyDrop::into_inner(pso_desc.pRootSignature);

            let rtv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_RTV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_NONE,
                    NodeMask: 0,
                })
                .map_err(|e| format!("DX12 CreateDescriptorHeap(RTV) failed: {e}"))?;

            let srv_heap: ID3D12DescriptorHeap = device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: 2,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|e| format!("DX12 CreateDescriptorHeap(SRV) failed: {e}"))?;

            let allocator: ID3D12CommandAllocator = device
                .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
                .map_err(|e| format!("DX12 CreateCommandAllocator failed: {e}"))?;
            let cmd_list: ID3D12GraphicsCommandList = device
                .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, Some(&pso))
                .map_err(|e| format!("DX12 CreateCommandList failed: {e}"))?;
            let _ = cmd_list.Close();

            let fence: ID3D12Fence = device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .map_err(|e| format!("DX12 CreateFence failed: {e}"))?;
            let fence_event = CreateEventW(None, false, false, None)
                .map_err(|e| format!("CreateEventW failed: {e}"))?;

            // Discover exact ID3D12Resource vtables for crash-proof UE5 probe
            let mut known_vtables = Vec::new();
            let probe_heap = D3D12_HEAP_PROPERTIES {
                Type: D3D12_HEAP_TYPE_DEFAULT,
                ..Default::default()
            };
            let probe_desc = D3D12_RESOURCE_DESC {
                Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
                Width: 16,
                Height: 16,
                DepthOrArraySize: 1,
                MipLevels: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                ..Default::default()
            };
            let mut probe_res: Option<ID3D12Resource> = None;
            if device
                .CreateCommittedResource(
                    &probe_heap,
                    D3D12_HEAP_FLAG_NONE,
                    &probe_desc,
                    D3D12_RESOURCE_STATE_COMMON,
                    None,
                    &mut probe_res,
                )
                .is_ok()
            {
                if let Some(r) = probe_res {
                    if let Some(vt) = read_usize_safe(r.as_raw() as usize) {
                        known_vtables.push(vt);
                    }
                }
            }

            log_info(&format!(
                "DX12 map-only GPU capturer initialized (vtables={:X?}).",
                known_vtables
            ));

            Ok(Self {
                device,
                queue,
                allocator,
                cmd_list,
                root_sig,
                pso,
                rtv_heap,
                srv_heap,
                fence,
                fence_event,
                next_fence: 1,
                map_bufs: None,
                scratch_rgba: Vec::with_capacity(1024 * 1024 * 4),
                known_vtables,
            })
        }
    }

    pub fn known_vtables(&self) -> &[usize] {
        &self.known_vtables
    }

    pub fn capture_floor_job(
        &mut self,
        rt_chain: &[usize],
        job: &PendingFloorCapture,
        shm: &ShmHandle,
    ) {
        let Some(raw_ptr) = follow_chain(job.rt_addr, rt_chain, &self.known_vtables) else {
            return;
        };
        let raw_void = raw_ptr as *mut std::ffi::c_void;
        let res_opt = unsafe {
            windows::core::IUnknown::from_raw_borrowed(&raw_void)
                .and_then(|u| u.cast::<ID3D12Resource>().ok())
        };
        let Some(src_res) = res_opt else {
            return;
        };

        let needs_alloc = match &self.map_bufs {
            Some(b) => b.width != job.rt_width || b.height != job.rt_height,
            None => true,
        };
        if needs_alloc {
            let rtv = unsafe { self.rtv_heap.GetCPUDescriptorHandleForHeapStart() };
            match Dx12MapBuffers::new(&self.device, rtv, job.rt_width, job.rt_height) {
                Ok(b) => self.map_bufs = Some(b),
                Err(e) => {
                    log_err(&e);
                    return;
                }
            }
        }

        let Some(bufs) = self.map_bufs.take() else {
            return;
        };

        let read_ok = unsafe {
            let desc = src_res.GetDesc();
            let (srv_fmt, apply_srgb) = resolve_srv_format(desc.Format);
            let srv_cpu = self.srv_heap.GetCPUDescriptorHandleForHeapStart();
            let srv_gpu = self.srv_heap.GetGPUDescriptorHandleForHeapStart();

            let mut srv_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
                Format: srv_fmt,
                ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
                Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
                ..Default::default()
            };
            srv_desc.Anonymous.Texture2D = D3D12_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
                PlaneSlice: 0,
                ResourceMinLODClamp: 0.0,
            };
            self.device
                .CreateShaderResourceView(&src_res, Some(&srv_desc), srv_cpu);

            if self.allocator.Reset().is_err()
                || self.cmd_list.Reset(&self.allocator, Some(&self.pso)).is_err()
            {
                self.map_bufs = Some(bufs);
                return;
            }

            let to_rt = [transition_barrier(
                &bufs.rt_res,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
            )];
            self.cmd_list.ResourceBarrier(&to_rt);
            for b in to_rt {
                drop_transition_barrier(b);
            }

            let heaps = [Some(self.srv_heap.clone())];
            self.cmd_list.SetDescriptorHeaps(&heaps);
            self.cmd_list.SetGraphicsRootSignature(&self.root_sig);
            let params: [u32; 4] = [u32::from(apply_srgb), 0, 0, 0];
            self.cmd_list
                .SetGraphicsRoot32BitConstants(0, 4, params.as_ptr() as *const _, 0);
            self.cmd_list.SetGraphicsRootDescriptorTable(1, srv_gpu);

            let vp = D3D12_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: bufs.width as f32,
                Height: bufs.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            let scissor = RECT {
                left: 0,
                top: 0,
                right: bufs.width as i32,
                bottom: bufs.height as i32,
            };
            self.cmd_list.RSSetViewports(&[vp]);
            self.cmd_list.RSSetScissorRects(&[scissor]);
            self.cmd_list
                .OMSetRenderTargets(1, Some(&bufs.rtv_handle), false, None);
            self.cmd_list
                .IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.cmd_list.DrawInstanced(3, 1, 0, 0);

            let to_copy = [transition_barrier(
                &bufs.rt_res,
                D3D12_RESOURCE_STATE_RENDER_TARGET,
                D3D12_RESOURCE_STATE_COPY_SOURCE,
            )];
            self.cmd_list.ResourceBarrier(&to_copy);
            for b in to_copy {
                drop_transition_barrier(b);
            }

            let dst_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(bufs.readback.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                    PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                        Offset: 0,
                        Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                            Width: bufs.width,
                            Height: bufs.height,
                            Depth: 1,
                            RowPitch: bufs.row_pitch as u32,
                        },
                    },
                },
            };
            let src_loc = D3D12_TEXTURE_COPY_LOCATION {
                pResource: std::mem::ManuallyDrop::new(Some(bufs.rt_res.clone())),
                Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
                Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
            };
            self.cmd_list
                .CopyTextureRegion(&dst_loc, 0, 0, 0, &src_loc, None);
            std::mem::ManuallyDrop::into_inner(dst_loc.pResource);
            std::mem::ManuallyDrop::into_inner(src_loc.pResource);

            if self.cmd_list.Close().is_err() {
                self.map_bufs = Some(bufs);
                return;
            }

            let cmd_base: ID3D12CommandList = self.cmd_list.cast().unwrap();
            IN_BRIDGE_EXEC.with(|f| f.set(true));
            self.queue.ExecuteCommandLists(&[Some(cmd_base)]);
            IN_BRIDGE_EXEC.with(|f| f.set(false));

            let fv = self.next_fence;
            self.next_fence += 1;
            if self.queue.Signal(&self.fence, fv).is_ok() {
                if self.fence.GetCompletedValue() < fv {
                    let _ = self.fence.SetEventOnCompletion(fv, self.fence_event);
                    WaitForSingleObject(self.fence_event, INFINITE);
                }

                let mut ptr: *mut std::ffi::c_void = std::ptr::null_mut();
                let read_range = D3D12_RANGE {
                    Begin: 0,
                    End: bufs.row_pitch * (bufs.height as usize),
                };
                if bufs.readback.Map(0, Some(&read_range), Some(&mut ptr)).is_ok()
                    && !ptr.is_null()
                {
                    let row_bytes = (bufs.width as usize) * 4;
                    let total = row_bytes * (bufs.height as usize);
                    self.scratch_rgba.resize(total, 0);
                    let src = ptr as *const u8;
                    for y in 0..(bufs.height as usize) {
                        std::ptr::copy_nonoverlapping(
                            src.add(y * bufs.row_pitch),
                            self.scratch_rgba.as_mut_ptr().add(y * row_bytes),
                            row_bytes,
                        );
                    }
                    let empty = D3D12_RANGE { Begin: 0, End: 0 };
                    bufs.readback.Unmap(0, Some(&empty));
                    true
                } else {
                    false
                }
            } else {
                false
            }
        };

        if read_ok {
            shm.write_floor_pixels(
                job.floor_index,
                &job.floor_name,
                job.z_min,
                job.z_max,
                job.floor_z,
                job.map_bounds,
                bufs.width,
                bufs.height,
                job.visual_mode,
                job.quadrant,
                &self.scratch_rgba,
            );
            log_info(&format!(
                "DX12 captured floor '{}' ({}x{}, mode={})",
                job.floor_name, bufs.width, bufs.height, job.visual_mode
            ));
        }

        self.map_bufs = Some(bufs);
    }
}

fn drop_transition_barrier(b: D3D12_RESOURCE_BARRIER) {
    unsafe {
        let t = std::mem::ManuallyDrop::into_inner(b.Anonymous.Transition);
        let _ = std::mem::ManuallyDrop::into_inner(t.pResource);
    }
}

fn transition_barrier(
    res: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                pResource: std::mem::ManuallyDrop::new(Some(res.clone())),
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}
