use windows::core::PCSTR;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::ID3DBlob;

/// Fullscreen-triangle shader pair (SM 5.0 DXBC — works natively on both DX11 and DX12).
/// Samples any SRV (BC7, DXT, HDR float, R10G10B10A2, BGRA8, RGBA8) and outputs RGBA8_UNORM.
const BLIT_HLSL: &str = r#"
cbuffer BlitParams : register(b0) {
    uint apply_srgb_encode;
    uint _pad0;
    uint _pad1;
    uint _pad2;
};

Texture2D<float4> gSrcTex : register(t0);
SamplerState gSampler : register(s0);

struct VSOut {
    float4 pos : SV_POSITION;
    float2 uv  : TEXCOORD0;
};

VSOut VSMain(uint vid : SV_VertexID) {
    VSOut o;
    float2 uv = float2((vid << 1) & 2, vid & 2);
    o.uv = uv;
    o.pos = float4(uv * float2(2.0, -2.0) + float2(-1.0, 1.0), 0.0, 1.0);
    return o;
}

float3 LinearToSRGB(float3 c) {
    c = saturate(c);
    float3 low = c * 12.92;
    float3 high = 1.055 * pow(max(c, 1e-6), 1.0 / 2.4) - 0.055;
    return lerp(low, high, step(0.0031308, c));
}

float4 PSMain(VSOut i) : SV_TARGET {
    float4 col = gSrcTex.SampleLevel(gSampler, i.uv, 0);
    float3 rgb = (apply_srgb_encode != 0) ? LinearToSRGB(col.rgb) : saturate(col.rgb);
    return float4(rgb, 1.0);
}
"#;

pub struct CompiledBlitShaders {
    pub vs_bytecode: Vec<u8>,
    pub ps_bytecode: Vec<u8>,
}

fn compile_stage(entry: &str, target: &str) -> Result<Vec<u8>, String> {
    let mut blob: Option<ID3DBlob> = None;
    let mut err_blob: Option<ID3DBlob> = None;
    let entry_c = format!("{entry}\0");
    let target_c = format!("{target}\0");

    unsafe {
        let res = D3DCompile(
            BLIT_HLSL.as_ptr() as *const _,
            BLIT_HLSL.len(),
            PCSTR::null(),
            None,
            None,
            PCSTR(entry_c.as_ptr()),
            PCSTR(target_c.as_ptr()),
            0,
            0,
            &mut blob,
            Some(&mut err_blob),
        );

        if let Err(e) = res {
            let err_msg = err_blob
                .map(|b| {
                    let slice = std::slice::from_raw_parts(
                        b.GetBufferPointer() as *const u8,
                        b.GetBufferSize(),
                    );
                    String::from_utf8_lossy(slice).into_owned()
                })
                .unwrap_or_default();
            return Err(format!("D3DCompile({entry}, {target}) failed: {e} {err_msg}"));
        }

        let b = blob.ok_or_else(|| format!("D3DCompile({entry}) returned empty blob"))?;
        let slice = std::slice::from_raw_parts(b.GetBufferPointer() as *const u8, b.GetBufferSize());
        Ok(slice.to_vec())
    }
}

pub fn compile_blit_shaders() -> Result<CompiledBlitShaders, String> {
    let vs_bytecode = compile_stage("VSMain", "vs_5_0")?;
    let ps_bytecode = compile_stage("PSMain", "ps_5_0")?;
    Ok(CompiledBlitShaders {
        vs_bytecode,
        ps_bytecode,
    })
}

/// Maps typeless DXGI formats to concrete SRV-compatible formats and reports whether
/// the sampled shader values are linear (requiring linear->sRGB encoding in PSMain).
pub fn resolve_srv_format(fmt: windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT) -> (windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT, bool) {
    use windows::Win32::Graphics::Dxgi::Common::*;
    match fmt {
        DXGI_FORMAT_R8G8B8A8_TYPELESS => (DXGI_FORMAT_R8G8B8A8_UNORM, false),
        DXGI_FORMAT_B8G8R8A8_TYPELESS => (DXGI_FORMAT_B8G8R8A8_UNORM, false),
        DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => (DXGI_FORMAT_R8G8B8A8_UNORM_SRGB, true),
        DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => (DXGI_FORMAT_B8G8R8A8_UNORM_SRGB, true),
        DXGI_FORMAT_R16G16B16A16_TYPELESS | DXGI_FORMAT_R16G16B16A16_FLOAT => {
            (DXGI_FORMAT_R16G16B16A16_FLOAT, true)
        }
        DXGI_FORMAT_R11G11B10_FLOAT => (DXGI_FORMAT_R11G11B10_FLOAT, true),
        DXGI_FORMAT_R10G10B10A2_TYPELESS | DXGI_FORMAT_R10G10B10A2_UNORM => {
            (DXGI_FORMAT_R10G10B10A2_UNORM, false)
        }
        DXGI_FORMAT_BC1_TYPELESS | DXGI_FORMAT_BC1_UNORM_SRGB => (DXGI_FORMAT_BC1_UNORM_SRGB, true),
        DXGI_FORMAT_BC2_TYPELESS | DXGI_FORMAT_BC2_UNORM_SRGB => (DXGI_FORMAT_BC2_UNORM_SRGB, true),
        DXGI_FORMAT_BC3_TYPELESS | DXGI_FORMAT_BC3_UNORM_SRGB => (DXGI_FORMAT_BC3_UNORM_SRGB, true),
        DXGI_FORMAT_BC7_TYPELESS | DXGI_FORMAT_BC7_UNORM_SRGB => (DXGI_FORMAT_BC7_UNORM_SRGB, true),
        other => (other, false),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hlsl_compiles_via_d3dcompiler() {
        let compiled = compile_blit_shaders().expect("HLSL should compile with d3dcompiler_47");
        assert!(compiled.vs_bytecode.len() > 64);
        assert!(compiled.ps_bytecode.len() > 64);
    }
}
