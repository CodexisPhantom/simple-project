//! Opens the picture that a page shares on the game's device (ui.md §4). Its maker is a browser in
//! another process that the game does not trust: what a handle opens is checked against fixed limits
//! before anything draws it.

use std::ffi::c_void;

use windows::Win32::Foundation::HANDLE;
use windows::Win32::Graphics::Direct3D12::{
    D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_TEXTURE2D,
    D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE, ID3D12Device, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
};

/// The longest side that D3D12 has, and the pixels of an 8K picture.
const MAX_SIDE: u64 = 16_384;
const MAX_PIXELS: u64 = 7680 * 4320;

/// Whether what a handle opened can be a picture of a page.
fn check(desc: &D3D12_RESOURCE_DESC) -> Result<(), &'static str> {
    let (width, height) = (desc.Width, u64::from(desc.Height));
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_TEXTURE2D {
        Err("it is not a 2D texture")
    } else if width == 0 || height == 0 || width > MAX_SIDE || height > MAX_SIDE {
        Err("its sides are out of bounds")
    } else if width * height > MAX_PIXELS {
        Err("it has too many pixels")
    } else if ![DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM].contains(&desc.Format) {
        Err("its format is neither BGRA8 nor RGBA8")
    } else if desc.MipLevels != 1 || desc.DepthOrArraySize != 1 || desc.SampleDesc.Count != 1 {
        Err("it has mips, layers or samples")
    } else if desc.Flags.0 & D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE.0 != 0 {
        Err("a shader may not read it")
    } else {
        Ok(())
    }
}

/// Opens the texture that `handle`, a handle of this process, names and writes its view to `view`.
/// Nothing here waits for the maker: it has no lock and no fence.
pub(super) fn open(
    device: &ID3D12Device,
    handle: u32,
    view: D3D12_CPU_DESCRIPTOR_HANDLE,
) -> Result<ID3D12Resource, String> {
    // A handle keeps its sign when it is widened, which is how Windows passes one between
    // processes of 32 and 64 bits.
    let handle = HANDLE(handle as i32 as isize as *mut c_void);
    let mut texture: Option<ID3D12Resource> = None;
    // SAFETY: the device is live, and a handle that names nothing of use is refused by the call.
    unsafe { device.OpenSharedHandle(handle, &mut texture) }
        .map_err(|error| format!("OpenSharedHandle failed: {error}"))?;
    let texture = texture.ok_or("OpenSharedHandle gave nothing")?;
    // SAFETY: the resource is live.
    check(&unsafe { texture.GetDesc() })?;
    // SAFETY: the resource is a texture that a shader may read, and `view` is a free place in the
    // pipeline's heap that no list in flight reads.
    unsafe { device.CreateShaderResourceView(&texture, None, view) };
    Ok(texture)
}

#[cfg(test)]
mod tests {
    use windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_DIMENSION_BUFFER;
    use windows::Win32::Graphics::Dxgi::Common::{
        DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
    };

    use super::*;

    fn picture() -> D3D12_RESOURCE_DESC {
        D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Width: 3840,
            Height: 2160,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_B8G8R8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            ..Default::default()
        }
    }

    #[test]
    fn only_a_plain_2d_picture_of_a_sane_size_passes() {
        assert_eq!(check(&picture()), Ok(()));
        let rgba = D3D12_RESOURCE_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ..picture()
        };
        assert_eq!(check(&rgba), Ok(()));
        let cases: [fn(&mut D3D12_RESOURCE_DESC); 8] = [
            |it| it.Dimension = D3D12_RESOURCE_DIMENSION_BUFFER,
            |it| it.Width = 0,
            |it| (it.Width, it.Height) = (16_385, 1),
            |it| (it.Width, it.Height) = (16_384, 16_384),
            |it| it.Format = DXGI_FORMAT_R16G16B16A16_FLOAT,
            |it| it.MipLevels = 2,
            |it| it.DepthOrArraySize = 2,
            |it| it.Flags = D3D12_RESOURCE_FLAG_DENY_SHADER_RESOURCE,
        ];
        for (index, spoil) in cases.iter().enumerate() {
            let mut desc = picture();
            spoil(&mut desc);
            assert!(check(&desc).is_err(), "case {index}");
        }
    }
}
