use operator_ipc::shm::ShmHandle;
use windows::core::Interface;
use windows::Win32::Graphics::Direct3D::{
    D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST, D3D11_SRV_DIMENSION_TEXTURE2D,
};
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

use crate::logger::{log_err, log_info};
use crate::shaders::{compile_blit_shaders, resolve_srv_format};
use crate::state::PendingFloorCapture;
use crate::ue_probe::{follow_chain, read_usize_safe};

struct Dx11MapBuffers {
    width: u32,
    height: u32,
    rt_tex: ID3D11Texture2D,
    rtv: ID3D11RenderTargetView,
    staging: ID3D11Texture2D,
}

impl Dx11MapBuffers {
    fn new(device: &ID3D11Device, width: u32, height: u32) -> Result<Self, String> {
        unsafe {
            let rt_desc = D3D11_TEXTURE2D_DESC {
                Width: width,
                Height: height,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC {
                    Count: 1,
                    Quality: 0,
                },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_RENDER_TARGET.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut rt_tex = None;
            device
                .CreateTexture2D(&rt_desc, None, Some(&mut rt_tex))
                .map_err(|e| format!("DX11 CreateTexture2D(RT) failed: {e}"))?;
            let rt_tex = rt_tex.unwrap();

            let mut rtv = None;
            device
                .CreateRenderTargetView(&rt_tex, None, Some(&mut rtv))
                .map_err(|e| format!("DX11 CreateRenderTargetView failed: {e}"))?;

            let staging_desc = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                ..rt_desc
            };
            let mut staging = None;
            device
                .CreateTexture2D(&staging_desc, None, Some(&mut staging))
                .map_err(|e| format!("DX11 CreateTexture2D(staging) failed: {e}"))?;

            Ok(Self {
                width,
                height,
                rt_tex,
                rtv: rtv.unwrap(),
                staging: staging.unwrap(),
            })
        }
    }
}

pub struct Dx11Capturer {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    vs: ID3D11VertexShader,
    ps: ID3D11PixelShader,
    sampler: ID3D11SamplerState,
    cbuffer: ID3D11Buffer,
    rasterizer: ID3D11RasterizerState,
    blend: ID3D11BlendState,
    depth_stencil: ID3D11DepthStencilState,
    map_bufs: Option<Dx11MapBuffers>,
    scratch_rgba: Vec<u8>,
    known_vtables: Vec<usize>,
}

impl Dx11Capturer {
    pub fn new(device: ID3D11Device) -> Result<Self, String> {
        let shaders = compile_blit_shaders()?;
        unsafe {
            let context = device
                .GetImmediateContext()
                .map_err(|e| format!("DX11 GetImmediateContext failed: {e}"))?;

            let mut vs = None;
            device
                .CreateVertexShader(&shaders.vs_bytecode, None, Some(&mut vs))
                .map_err(|e| format!("DX11 CreateVertexShader failed: {e}"))?;
            let mut ps = None;
            device
                .CreatePixelShader(&shaders.ps_bytecode, None, Some(&mut ps))
                .map_err(|e| format!("DX11 CreatePixelShader failed: {e}"))?;

            let samp_desc = D3D11_SAMPLER_DESC {
                Filter: D3D11_FILTER_MIN_MAG_MIP_LINEAR,
                AddressU: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressV: D3D11_TEXTURE_ADDRESS_CLAMP,
                AddressW: D3D11_TEXTURE_ADDRESS_CLAMP,
                ComparisonFunc: D3D11_COMPARISON_NEVER,
                MaxLOD: f32::MAX,
                ..Default::default()
            };
            let mut sampler = None;
            device
                .CreateSamplerState(&samp_desc, Some(&mut sampler))
                .map_err(|e| format!("DX11 CreateSamplerState failed: {e}"))?;

            let cb_desc = D3D11_BUFFER_DESC {
                ByteWidth: 16,
                Usage: D3D11_USAGE_DYNAMIC,
                BindFlags: D3D11_BIND_CONSTANT_BUFFER.0 as u32,
                CPUAccessFlags: D3D11_CPU_ACCESS_WRITE.0 as u32,
                ..Default::default()
            };
            let mut cbuffer = None;
            device
                .CreateBuffer(&cb_desc, None, Some(&mut cbuffer))
                .map_err(|e| format!("DX11 CreateBuffer failed: {e}"))?;

            let rs_desc = D3D11_RASTERIZER_DESC {
                FillMode: D3D11_FILL_SOLID,
                CullMode: D3D11_CULL_NONE,
                DepthClipEnable: false.into(),
                ..Default::default()
            };
            let mut rasterizer = None;
            device
                .CreateRasterizerState(&rs_desc, Some(&mut rasterizer))
                .map_err(|e| format!("DX11 CreateRasterizerState failed: {e}"))?;

            let mut blend_desc = D3D11_BLEND_DESC::default();
            blend_desc.RenderTarget[0].RenderTargetWriteMask = D3D11_COLOR_WRITE_ENABLE_ALL.0 as u8;
            let mut blend = None;
            device
                .CreateBlendState(&blend_desc, Some(&mut blend))
                .map_err(|e| format!("DX11 CreateBlendState failed: {e}"))?;

            let ds_desc = D3D11_DEPTH_STENCIL_DESC {
                DepthEnable: false.into(),
                StencilEnable: false.into(),
                ..Default::default()
            };
            let mut depth_stencil = None;
            device
                .CreateDepthStencilState(&ds_desc, Some(&mut depth_stencil))
                .map_err(|e| format!("DX11 CreateDepthStencilState failed: {e}"))?;

            let probe_desc = D3D11_TEXTURE2D_DESC {
                Width: 16,
                Height: 16,
                MipLevels: 1,
                ArraySize: 1,
                Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                Usage: D3D11_USAGE_DEFAULT,
                BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
                CPUAccessFlags: 0,
                MiscFlags: 0,
            };
            let mut probe_tex = None;
            let mut known_vtables = Vec::new();
            if device
                .CreateTexture2D(&probe_desc, None, Some(&mut probe_tex))
                .is_ok()
            {
                if let Some(t) = probe_tex {
                    if let Some(vt) = read_usize_safe(t.as_raw() as usize) {
                        known_vtables.push(vt);
                    }
                }
            }

            log_info(&format!(
                "DX11 map-only GPU capturer initialized (vtables={:X?}).",
                known_vtables
            ));

            Ok(Self {
                device,
                context,
                vs: vs.unwrap(),
                ps: ps.unwrap(),
                sampler: sampler.unwrap(),
                cbuffer: cbuffer.unwrap(),
                rasterizer: rasterizer.unwrap(),
                blend: blend.unwrap(),
                depth_stencil: depth_stencil.unwrap(),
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
        let tex_opt = unsafe {
            windows::core::IUnknown::from_raw_borrowed(&raw_void)
                .and_then(|u| u.cast::<ID3D11Texture2D>().ok())
        };
        let Some(src_tex) = tex_opt else {
            return;
        };

        let needs_alloc = match &self.map_bufs {
            Some(b) => b.width != job.rt_width || b.height != job.rt_height,
            None => true,
        };
        if needs_alloc {
            match Dx11MapBuffers::new(&self.device, job.rt_width, job.rt_height) {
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
            let mut src_desc = Default::default();
            src_tex.GetDesc(&mut src_desc);
            let (srv_fmt, apply_srgb) = resolve_srv_format(src_desc.Format);

            let mut srv_desc = D3D11_SHADER_RESOURCE_VIEW_DESC {
                Format: srv_fmt,
                ViewDimension: D3D11_SRV_DIMENSION_TEXTURE2D,
                ..Default::default()
            };
            srv_desc.Anonymous.Texture2D = D3D11_TEX2D_SRV {
                MostDetailedMip: 0,
                MipLevels: 1,
            };

            let mut srv = None;
            if self
                .device
                .CreateShaderResourceView(&src_tex, Some(&srv_desc), Some(&mut srv))
                .is_err()
            {
                self.map_bufs = Some(bufs);
                return;
            }
            let srv = srv.unwrap();

            let mut mapped_cb = Default::default();
            if self
                .context
                .Map(&self.cbuffer, 0, D3D11_MAP_WRITE_DISCARD, 0, Some(&mut mapped_cb))
                .is_ok()
            {
                let params: [u32; 4] = [u32::from(apply_srgb), 0, 0, 0];
                std::ptr::copy_nonoverlapping(
                    params.as_ptr() as *const u8,
                    mapped_cb.pData as *mut u8,
                    16,
                );
                self.context.Unmap(&self.cbuffer, 0);
            }

            // Save minimal state
            let mut old_rtv: [Option<ID3D11RenderTargetView>; 1] = [None];
            let mut old_dsv: Option<ID3D11DepthStencilView> = None;
            self.context
                .OMGetRenderTargets(Some(&mut old_rtv), Some(&mut old_dsv));
            let mut num_vps = 1u32;
            let mut old_vp = [D3D11_VIEWPORT::default()];
            self.context
                .RSGetViewports(&mut num_vps, Some(old_vp.as_mut_ptr()));
            let mut old_vs: Option<ID3D11VertexShader> = None;
            let mut old_ps: Option<ID3D11PixelShader> = None;
            self.context.VSGetShader(&mut old_vs, None, None);
            self.context.PSGetShader(&mut old_ps, None, None);
            let mut old_srv: [Option<ID3D11ShaderResourceView>; 1] = [None];
            self.context.PSGetShaderResources(0, Some(&mut old_srv));
            let mut old_samp: [Option<ID3D11SamplerState>; 1] = [None];
            self.context.PSGetSamplers(0, Some(&mut old_samp));
            let mut old_cb: [Option<ID3D11Buffer>; 1] = [None];
            self.context.PSGetConstantBuffers(0, Some(&mut old_cb));
            let old_il = self.context.IAGetInputLayout().ok();
            let old_topo = self.context.IAGetPrimitiveTopology();
            let old_rs = self.context.RSGetState().ok();
            let mut old_blend: Option<ID3D11BlendState> = None;
            let mut old_bf = [0.0f32; 4];
            let mut old_sm = 0u32;
            self.context
                .OMGetBlendState(Some(&mut old_blend), Some(&mut old_bf), Some(&mut old_sm));
            let mut old_ds: Option<ID3D11DepthStencilState> = None;
            let mut old_stencil_ref = 0u32;
            self.context
                .OMGetDepthStencilState(Some(&mut old_ds), Some(&mut old_stencil_ref));

            let vp = D3D11_VIEWPORT {
                TopLeftX: 0.0,
                TopLeftY: 0.0,
                Width: bufs.width as f32,
                Height: bufs.height as f32,
                MinDepth: 0.0,
                MaxDepth: 1.0,
            };
            self.context.RSSetViewports(Some(&[vp]));
            self.context.RSSetState(&self.rasterizer);
            self.context
                .OMSetRenderTargets(Some(&[Some(bufs.rtv.clone())]), None);
            self.context
                .OMSetBlendState(&self.blend, Some(&[0.0; 4]), 0xFFFF_FFFF);
            self.context.OMSetDepthStencilState(&self.depth_stencil, 0);
            self.context.IASetInputLayout(None);
            self.context
                .IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
            self.context.VSSetShader(&self.vs, None);
            self.context.PSSetShader(&self.ps, None);
            self.context.PSSetShaderResources(0, Some(&[Some(srv)]));
            self.context
                .PSSetSamplers(0, Some(&[Some(self.sampler.clone())]));
            self.context
                .PSSetConstantBuffers(0, Some(&[Some(self.cbuffer.clone())]));
            self.context.Draw(3, 0);
            self.context.CopyResource(&bufs.staging, &bufs.rt_tex);

            // Restore state
            self.context.PSSetShaderResources(0, Some(&old_srv));
            self.context.PSSetSamplers(0, Some(&old_samp));
            self.context.PSSetConstantBuffers(0, Some(&old_cb));
            self.context.VSSetShader(old_vs.as_ref(), None);
            self.context.PSSetShader(old_ps.as_ref(), None);
            self.context.IASetInputLayout(old_il.as_ref());
            self.context.IASetPrimitiveTopology(old_topo);
            self.context.RSSetState(old_rs.as_ref());
            if num_vps > 0 {
                self.context.RSSetViewports(Some(&old_vp));
            }
            self.context
                .OMSetBlendState(old_blend.as_ref(), Some(&old_bf), old_sm);
            self.context
                .OMSetDepthStencilState(old_ds.as_ref(), old_stencil_ref);
            self.context
                .OMSetRenderTargets(Some(&old_rtv), old_dsv.as_ref());

            let mut mapped = Default::default();
            if self
                .context
                .Map(&bufs.staging, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .is_ok()
            {
                let row_bytes = (bufs.width as usize) * 4;
                let total = row_bytes * (bufs.height as usize);
                self.scratch_rgba.resize(total, 0);
                let src_ptr = mapped.pData as *const u8;
                let pitch = mapped.RowPitch as usize;
                for y in 0..(bufs.height as usize) {
                    std::ptr::copy_nonoverlapping(
                        src_ptr.add(y * pitch),
                        self.scratch_rgba.as_mut_ptr().add(y * row_bytes),
                        row_bytes,
                    );
                }
                self.context.Unmap(&bufs.staging, 0);
                true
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
                "DX11 captured floor '{}' ({}x{}, mode={})",
                job.floor_name, bufs.width, bufs.height, job.visual_mode
            ));
        }
        self.map_bufs = Some(bufs);
    }
}
