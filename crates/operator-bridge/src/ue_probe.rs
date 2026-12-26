use std::collections::VecDeque;

use windows::core::Interface;
use windows::Win32::Graphics::Direct3D11::ID3D11Texture2D;
use windows::Win32::Graphics::Direct3D12::{ID3D12Resource, D3D12_RESOURCE_DIMENSION_TEXTURE2D};
use windows::Win32::System::Memory::{
    VirtualQuery, MEMORY_BASIC_INFORMATION, MEM_COMMIT, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
};

use crate::logger::log_info;

/// Known UE 5.3.2 fast-path pointer chains checked before running bounded BFS.
const UE53_DX12_FAST_CHAINS: &[&[usize]] = &[
    &[0x110, 0x10, 0xB8, 0x20],
    &[0x108, 0x10, 0xB8, 0x20],
    &[0x118, 0x10, 0xB8, 0x20],
];

const UE53_DX11_FAST_CHAINS: &[&[usize]] = &[
    &[0x110, 0x10, 0x60],
    &[0x110, 0x10, 0x68],
    &[0x110, 0x10, 0x70],
];

pub fn is_readable_range(addr: usize, len: usize) -> bool {
    if addr < 0x10000 || addr > 0x0000_7FFF_FFFF_0000 {
        return false;
    }
    let mut mbi = MEMORY_BASIC_INFORMATION::default();
    let res = unsafe {
        VirtualQuery(
            Some(addr as *const _),
            &mut mbi,
            std::mem::size_of::<MEMORY_BASIC_INFORMATION>(),
        )
    };
    if res == 0 || mbi.State != MEM_COMMIT {
        return false;
    }
    let prot = mbi.Protect;
    if (prot & PAGE_GUARD).0 != 0 || (prot & PAGE_NOACCESS).0 != 0 {
        return false;
    }
    let readable = (prot & PAGE_READONLY).0 != 0
        || (prot & PAGE_READWRITE).0 != 0
        || (prot & PAGE_EXECUTE_READ).0 != 0
        || (prot & PAGE_EXECUTE_READWRITE).0 != 0;
    if !readable {
        return false;
    }
    let region_end = (mbi.BaseAddress as usize).saturating_add(mbi.RegionSize);
    addr.saturating_add(len) <= region_end
}

pub fn read_usize_safe(addr: usize) -> Option<usize> {
    if !is_readable_range(addr, std::mem::size_of::<usize>()) {
        return None;
    }
    Some(unsafe { std::ptr::read_unaligned(addr as *const usize) })
}

pub fn has_exact_vtable(obj_ptr: usize, known_vtables: &[usize]) -> bool {
    let Some(vtbl) = read_usize_safe(obj_ptr) else {
        return false;
    };
    known_vtables.contains(&vtbl)
}

fn try_as_d3d11_texture(ptr: usize, expected_w: u32, expected_h: u32) -> bool {
    unsafe {
        let raw = ptr as *mut std::ffi::c_void;
        let unk = match windows::core::IUnknown::from_raw_borrowed(&raw) {
            Some(u) => u,
            None => return false,
        };
        if let Ok(tex) = unk.cast::<ID3D11Texture2D>() {
            let mut desc = Default::default();
            tex.GetDesc(&mut desc);
            return desc.Width == expected_w && desc.Height == expected_h;
        }
        false
    }
}

fn try_as_d3d12_texture(ptr: usize, expected_w: u32, expected_h: u32) -> bool {
    unsafe {
        let raw = ptr as *mut std::ffi::c_void;
        let unk = match windows::core::IUnknown::from_raw_borrowed(&raw) {
            Some(u) => u,
            None => return false,
        };
        if let Ok(res) = unk.cast::<ID3D12Resource>() {
            let desc = res.GetDesc();
            return desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
                && desc.Width as u32 == expected_w
                && desc.Height == expected_h;
        }
        false
    }
}

/// Self-calibrating pointer-chain finder from a UE5.3 `UTexture*` (`UTextureRenderTarget2D`
/// or `UTexture2D`) to its native DX11/DX12 texture.
///
/// Only invokes COM `QueryInterface` / `GetDesc` on pointers whose vtable EXACTLY matches
/// a known real texture vtable obtained from the game's own DX11/DX12 device, making it
/// impossible to crash on unrelated internal DirectX structs.
pub fn discover_texture_chain(
    uobject_addr: u64,
    expected_w: u32,
    expected_h: u32,
    is_dx12: bool,
    known_vtables: &[usize],
) -> Option<Vec<usize>> {
    let root = uobject_addr as usize;
    if !is_readable_range(root, 0x200) || known_vtables.is_empty() {
        return None;
    }

    // 1. Fast-path check for known UE 5.3.2 layouts (avoids scanning unrelated UObject fields)
    let fast_chains = if is_dx12 {
        UE53_DX12_FAST_CHAINS
    } else {
        UE53_DX11_FAST_CHAINS
    };
    for &chain in fast_chains {
        if let Some(child) = follow_chain(uobject_addr, chain, known_vtables) {
            let matched = if is_dx12 {
                try_as_d3d12_texture(child, expected_w, expected_h)
            } else {
                try_as_d3d11_texture(child, expected_w, expected_h)
            };
            if matched {
                log_info(&format!(
                    "Self-calibrated {} texture chain (fast-path, {expected_w}x{expected_h}): {:X?}",
                    if is_dx12 { "DX12" } else { "DX11" },
                    chain
                ));
                return Some(chain.to_vec());
            }
        }
    }

    // 2. Bounded BFS fallback guarded strictly by exact known texture vtable match
    const MAX_DEPTH: usize = 5;
    const SCAN_LIMIT: usize = 0x240;
    const MAX_NODES: usize = 4000;

    let mut queue: VecDeque<(usize, Vec<usize>)> = VecDeque::new();
    queue.push_back((root, Vec::new()));

    let mut visited_count = 0usize;

    while let Some((node, path)) = queue.pop_front() {
        if path.len() >= MAX_DEPTH || visited_count >= MAX_NODES {
            continue;
        }
        visited_count += 1;

        let max_off = if path.is_empty() { SCAN_LIMIT } else { 0x160 };
        let start_off = if path.is_empty() { 0x40 } else { 0x00 };

        for off in (start_off..max_off).step_by(8) {
            let Some(child) = read_usize_safe(node + off) else {
                break;
            };
            if child < 0x10000 || child > 0x0000_7FFF_FFFF_0000 || (child & 7) != 0 {
                continue;
            }
            if !is_readable_range(child, 16) {
                continue;
            }

            let mut next_path = path.clone();
            next_path.push(off);

            if has_exact_vtable(child, known_vtables) {
                let matched = if is_dx12 {
                    try_as_d3d12_texture(child, expected_w, expected_h)
                } else {
                    try_as_d3d11_texture(child, expected_w, expected_h)
                };
                if matched {
                    log_info(&format!(
                        "Self-calibrated {} texture chain ({expected_w}x{expected_h}): {:X?}",
                        if is_dx12 { "DX12" } else { "DX11" },
                        next_path
                    ));
                    return Some(next_path);
                }
            } else if next_path.len() < MAX_DEPTH {
                queue.push_back((child, next_path));
            }
        }
    }

    log_info(&format!(
        "discover_texture_chain did not match 0x{uobject_addr:X} ({expected_w}x{expected_h}, dx12={is_dx12}): visited={visited_count}"
    ));
    None
}

/// Resolves a cached pointer chain on a live `UTexture*` into a borrowed raw COM pointer,
/// verifying the target still carries an exact known texture vtable.
pub fn follow_chain(uobject_addr: u64, chain: &[usize], known_vtables: &[usize]) -> Option<usize> {
    let mut cur = uobject_addr as usize;
    for &off in chain {
        cur = read_usize_safe(cur.checked_add(off)?)?;
        if !(0x10000..=0x0000_7FFF_FFFF_0000).contains(&cur) {
            return None;
        }
    }
    if !has_exact_vtable(cur, known_vtables) {
        return None;
    }
    Some(cur)
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Graphics::Direct3D::D3D_FEATURE_LEVEL_11_0;
    use windows::Win32::Graphics::Direct3D12::*;
    use windows::Win32::Graphics::Dxgi::Common::{DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC};

    #[test]
    fn exact_vtable_probe_ignores_trap_non_com_objects() {
        let mut dev: Option<ID3D12Device> = None;
        let Ok(()) = (unsafe { D3D12CreateDevice(None, D3D_FEATURE_LEVEL_11_0, &mut dev) }) else {
            return; // Skip on headless machines without DX12 adapter
        };
        let dev = dev.unwrap();

        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 257,
            Height: 131,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            ..Default::default()
        };
        let mut res: Option<ID3D12Resource> = None;
        unsafe {
            dev.CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &desc,
                D3D12_RESOURCE_STATE_COMMON,
                None,
                &mut res,
            )
            .expect("create probe d3d12 texture");
        }
        let res = res.unwrap();
        let real_ptr = res.as_raw() as usize;
        let known_vtbl = read_usize_safe(real_ptr).expect("read real vtable");

        // Fake trap object whose first qword is a bogus pointer (would crash if QueryInterface were called)
        let fake_trap: [usize; 4] = [known_vtbl.wrapping_add(0x40), usize::MAX, 0, 0];
        let mut l3 = [0usize; 16];
        l3[0x20 / 8] = real_ptr;
        let mut l2 = [0usize; 32];
        l2[0xB8 / 8] = l3.as_ptr() as usize;
        let mut l1 = [0usize; 8];
        l1[0x10 / 8] = l2.as_ptr() as usize;
        let mut fake_utexture = [0usize; 80];
        // Place trap BEFORE real resource pointer
        fake_utexture[0x50 / 8] = fake_trap.as_ptr() as usize;
        fake_utexture[0x110 / 8] = l1.as_ptr() as usize;

        let chain = discover_texture_chain(
            fake_utexture.as_ptr() as u64,
            257,
            131,
            true,
            &[known_vtbl],
        )
        .expect("must discover chain without touching trap object");
        assert_eq!(chain, vec![0x110, 0x10, 0xB8, 0x20]);
    }
}
