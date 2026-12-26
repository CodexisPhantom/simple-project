//! What a test needs of D3D11: a picture as the browser shares one, and a look into a shared one.
//! Also the real CEF test of `apps/ui-helper` uses it.
#![allow(dead_code)]

use std::ffi::c_void;
use std::os::windows::io::{FromRawHandle as _, OwnedHandle};

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CPU_ACCESS_READ, D3D11_MAP_READ, D3D11_MAPPED_SUBRESOURCE,
    D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SUBRESOURCE_DATA,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11_USAGE_STAGING, ID3D11Device, ID3D11Device1,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_SHARED_RESOURCE_READ, IDXGIAdapter, IDXGIFactory4, IDXGIResource1,
};
use windows::core::{Interface as _, PCWSTR};

/// The LUID of WARP, which every Windows has.
pub fn warp() -> u64 {
    // SAFETY: makes a factory and asks it for WARP and its description.
    let luid = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("a factory");
        let warp: IDXGIAdapter = factory.EnumWarpAdapter().expect("WARP");
        warp.GetDesc().expect("its description").AdapterLuid
    };
    u64::from(luid.HighPart as u32) << 32 | u64::from(luid.LowPart)
}

/// Every adapter of this machine, for a log that says where a test ran.
pub fn adapters() -> Vec<String> {
    // SAFETY: makes a factory and asks it for its adapters.
    unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().expect("a factory");
        (0..)
            .map_while(|it| factory.EnumAdapters1(it).ok())
            .filter_map(|it| it.GetDesc1().ok())
            .map(|it| {
                let name = String::from_utf16_lossy(&it.Description);
                let (name, vendor) = (name.trim_end_matches('\0'), it.VendorId);
                format!("{name}, vendor {vendor:#x}, flags {}", it.Flags)
            })
            .collect()
    }
}

pub struct Gpu {
    device: ID3D11Device,
    context: ID3D11DeviceContext,
}

impl Gpu {
    /// As the helper chooses it: by the LUID, or 0 for the usual one.
    pub fn new(adapter: u64) -> Self {
        let (device, context) = sixm_ui_cef::paint::device(adapter).expect("a D3D11 device");
        Self { device, context }
    }

    /// A shared picture of one `pixel`, as long as the handle lives.
    pub fn picture(
        &self,
        width: u32,
        height: u32,
        format: DXGI_FORMAT,
        pixel: &[u8],
    ) -> OwnedHandle {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED).0 as u32,
        };
        let pixels = pixel.repeat((width * height) as usize);
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: width * pixel.len() as u32,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: a valid description, and `pixels` holds its rows. The handle is a new one.
        unsafe {
            self.device
                .CreateTexture2D(&desc, Some(&data), Some(&mut texture))
                .expect("a texture");
            let resource: IDXGIResource1 = texture.expect("made").cast().expect("a resource");
            let handle = resource
                .CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, PCWSTR::null())
                .expect("a handle");
            self.context.Flush();
            OwnedHandle::from_raw_handle(handle.0)
        }
    }

    /// The width, the height and the middle pixel, as BGRA, of the picture behind `handle`, a
    /// handle of this process.
    pub fn look(&self, handle: u32) -> (u32, u32, [u8; 4]) {
        let handle = HANDLE(handle as i32 as isize as *mut c_void);
        let device: ID3D11Device1 = self.device.cast().expect("ID3D11Device1");
        // SAFETY: live objects and valid out pointers; the pixel that is read is inside the rows
        // that are mapped.
        unsafe {
            let shared: ID3D11Texture2D = device.OpenSharedResource1(handle).expect("opened");
            let mut desc = D3D11_TEXTURE2D_DESC::default();
            shared.GetDesc(&mut desc);
            let readable = D3D11_TEXTURE2D_DESC {
                Usage: D3D11_USAGE_STAGING,
                BindFlags: 0,
                CPUAccessFlags: D3D11_CPU_ACCESS_READ.0 as u32,
                MiscFlags: 0,
                ..desc
            };
            let mut copy = None;
            self.device
                .CreateTexture2D(&readable, None, Some(&mut copy))
                .expect("a copy");
            let copy = copy.expect("made");
            self.context.CopyResource(&copy, &shared);
            let mut mapped = D3D11_MAPPED_SUBRESOURCE::default();
            self.context
                .Map(&copy, 0, D3D11_MAP_READ, 0, Some(&mut mapped))
                .expect("mapped");
            let row = (desc.Height / 2) as usize * mapped.RowPitch as usize;
            let at = mapped
                .pData
                .cast::<u8>()
                .add(row + (desc.Width / 2) as usize * 4);
            let mut pixel = at.cast::<[u8; 4]>().read_unaligned();
            if desc.Format == DXGI_FORMAT_R8G8B8A8_UNORM {
                pixel.swap(0, 2);
            }
            self.context.Unmap(&copy, 0);
            (desc.Width, desc.Height, pixel)
        }
    }
}
