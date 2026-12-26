//! Copies what the browser painted into textures that the game opens (ui.md §3). Nothing of CEF is
//! here: the helper hands over the handle of each paint.
//!
//! There are two textures. The helper writes into one that the game does not have, and only the game
//! says when it has given one back, so nothing needs a lock across the two processes.

use std::ffi::c_void;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};

use sixm_telemetry::{Clock as _, SystemClock};
use windows::Win32::Foundation::{HANDLE, HMODULE, LUID};
use windows::Win32::Graphics::Direct3D::{
    D3D_DRIVER_TYPE, D3D_DRIVER_TYPE_HARDWARE, D3D_DRIVER_TYPE_UNKNOWN, D3D_DRIVER_TYPE_WARP,
};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_QUERY_DESC,
    D3D11_QUERY_EVENT, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11Device1, ID3D11DeviceContext, ID3D11Query, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, DXGI_SHARED_RESOURCE_READ, IDXGIAdapter,
    IDXGIAdapter1, IDXGIFactory4, IDXGIResource1,
};
use windows::core::{BOOL, Interface as _, PCWSTR};

use crate::wire::FromHelper;

/// How long a copy on the GPU may take.
const WAIT_US: i64 = 100_000;

/// The vendor of Windows' own renderer.
const MICROSOFT: u32 = 0x1414;

/// Whether the adapter with this LUID, or the usual one for 0, draws on the CPU: Windows' own
/// renderer, on a PC without a card or without its driver.
pub fn is_software(adapter: u64) -> windows::core::Result<bool> {
    // SAFETY: makes a factory and asks it for an adapter and what that is.
    let found = unsafe {
        let factory = CreateDXGIFactory1::<IDXGIFactory4>()?;
        let found: IDXGIAdapter1 = match adapter {
            0 => factory.EnumAdapters1(0)?,
            _ => factory.EnumAdapterByLuid(luid_of(adapter))?,
        };
        found.GetDesc1()?
    };
    let flags = found.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32;
    Ok(flags != 0 || found.VendorId == MICROSOFT)
}

fn luid_of(adapter: u64) -> LUID {
    LUID {
        LowPart: adapter as u32,
        HighPart: (adapter >> 32) as i32,
    }
}

/// A D3D11 device on the adapter with this LUID, `HighPart` in the upper half. 0: the usual one, and
/// WARP where there is no other.
pub fn device(adapter: u64) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    if adapter == 0 {
        return create(None, D3D_DRIVER_TYPE_HARDWARE)
            .or_else(|_| create(None, D3D_DRIVER_TYPE_WARP));
    }
    // SAFETY: makes a factory and asks it for an adapter.
    let found: IDXGIAdapter =
        unsafe { CreateDXGIFactory1::<IDXGIFactory4>()?.EnumAdapterByLuid(luid_of(adapter))? };
    create(Some(&found), D3D_DRIVER_TYPE_UNKNOWN)
}

fn create(
    adapter: Option<&IDXGIAdapter>,
    kind: D3D_DRIVER_TYPE,
) -> windows::core::Result<(ID3D11Device, ID3D11DeviceContext)> {
    let (mut device, mut context) = (None, None);
    // SAFETY: an adapter goes with the unknown driver type and none with the others, and the out
    // pointers are valid.
    unsafe {
        D3D11CreateDevice(
            adapter,
            kind,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )?;
    }
    device.zip(context).ok_or_else(windows::core::Error::empty)
}

#[derive(Clone, Copy, PartialEq)]
struct Shape {
    width: u32,
    height: u32,
    format: DXGI_FORMAT,
}

struct Slot {
    number: u64,
    texture: ID3D11Texture2D,
    shared: OwnedHandle,
    /// The game has a picture in it that it has not given back.
    at_game: bool,
    /// The game was told of it.
    is_known: bool,
}

/// The textures that the game reads.
pub struct Painter {
    device: ID3D11Device1,
    context: ID3D11DeviceContext,
    done: ID3D11Query,
    shape: Option<Shape>,
    slots: Vec<Slot>,
    /// Handles of textures of another size, each until the game says it has its own copy.
    old: Vec<(u64, OwnedHandle)>,
    textures: u64,
    pictures: u32,
    /// A paint found both textures at the game.
    is_missed: bool,
}

// SAFETY: a D3D11 device may be used from any thread, and its context from one at a time, which
// `&mut self` sees to.
unsafe impl Send for Painter {}

impl Painter {
    /// On the adapter of the game ([`device`]).
    pub fn new(adapter: u64) -> Result<Self, String> {
        let failed = |it: windows::core::Error| format!("no D3D11 device for the pages: {it}");
        let (device, context) = device(adapter).map_err(failed)?;
        let event = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        let mut done = None;
        // SAFETY: a valid description and out pointer.
        unsafe { device.CreateQuery(&event, Some(&mut done)) }.map_err(failed)?;
        Ok(Self {
            device: device.cast().map_err(failed)?,
            context,
            done: done.ok_or("no query for the pages")?,
            shape: None,
            slots: Vec::new(),
            old: Vec::new(),
            textures: 0,
            pictures: 0,
            is_missed: false,
        })
    }

    /// Copies the picture behind `source`, which lives until this returns, and adds what the game is
    /// to hear to `said`: that has to be sent also when this fails. `after` is how many changes of
    /// the view the picture has seen.
    pub fn paint(
        &mut self,
        source: RawHandle,
        after: u32,
        said: &mut Vec<FromHelper>,
    ) -> Result<(), String> {
        let failed = |it: windows::core::Error| format!("a paint cannot be copied: {it}");
        // SAFETY: a handle that names nothing of use is refused by the call.
        let source: ID3D11Texture2D =
            unsafe { self.device.OpenSharedResource1(HANDLE(source)) }.map_err(failed)?;
        let mut desc = D3D11_TEXTURE2D_DESC::default();
        // SAFETY: the texture is live and `desc` is a place for its description.
        unsafe { source.GetDesc(&mut desc) };
        if ![DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM].contains(&desc.Format) {
            return Err(format!("a paint has the format {}", desc.Format.0));
        }
        let shape = Shape {
            width: desc.Width,
            height: desc.Height,
            format: desc.Format,
        };
        if self.shape != Some(shape) {
            let new = vec![self.slot(shape)?, self.slot(shape)?];
            for old in std::mem::replace(&mut self.slots, new) {
                if old.is_known {
                    said.push(FromHelper::Dropped {
                        texture: old.number,
                    });
                    self.old.push((old.number, old.shared));
                }
            }
            self.shape = Some(shape);
        }
        let Some(slot) = self.slots.iter_mut().find(|it| !it.at_game) else {
            self.is_missed = true;
            return Ok(());
        };
        // SAFETY: two live textures of one size and format, and a query of this context.
        unsafe {
            self.context.CopyResource(&slot.texture, &source);
            self.context.End(&self.done);
            self.context.Flush();
        }
        // The game reads it without a lock, so it hears of it when the GPU is done.
        let start = SystemClock.monotonic_us().0;
        loop {
            let mut is_done = BOOL(0);
            let out = std::ptr::from_mut(&mut is_done).cast::<c_void>();
            // SAFETY: `is_done` has the size of what an event query answers.
            unsafe {
                self.context
                    .GetData(&self.done, Some(out), size_of::<BOOL>() as u32, 0)
            }
            .map_err(failed)?;
            if is_done.as_bool() {
                break;
            }
            if SystemClock.monotonic_us().0 - start > WAIT_US {
                return Err("the GPU does not finish a copy".to_owned());
            }
            std::thread::yield_now();
        }
        slot.at_game = true;
        slot.is_known = true;
        self.pictures = self.pictures.wrapping_add(1);
        said.push(FromHelper::Painted {
            texture: slot.number,
            // Windows keeps 32 bits of a handle.
            handle: slot.shared.as_raw_handle() as usize as u32,
            number: self.pictures,
            after,
        });
        Ok(())
    }

    /// The game gave back the texture with this number. `true`: a paint found none free, so the view
    /// has to be painted again.
    pub fn release(&mut self, number: u64) -> bool {
        self.old.retain(|(it, _)| *it != number);
        let Some(slot) = self.slots.iter_mut().find(|it| it.number == number) else {
            return false;
        };
        slot.at_game = false;
        std::mem::take(&mut self.is_missed)
    }

    /// How many shared textures are held.
    pub fn held(&self) -> usize {
        self.slots.len() + self.old.len()
    }

    fn slot(&mut self, shape: Shape) -> Result<Slot, String> {
        let failed = |it: windows::core::Error| format!("no texture for the pages: {it}");
        let desc = D3D11_TEXTURE2D_DESC {
            Width: shape.width,
            Height: shape.height,
            MipLevels: 1,
            ArraySize: 1,
            Format: shape.format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
            CPUAccessFlags: 0,
            MiscFlags: (D3D11_RESOURCE_MISC_SHARED_NTHANDLE | D3D11_RESOURCE_MISC_SHARED).0 as u32,
        };
        let mut texture = None;
        // SAFETY: a valid description and out pointer.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }.map_err(failed)?;
        let texture: ID3D11Texture2D = texture.ok_or("no texture for the pages")?;
        let resource: IDXGIResource1 = texture.cast().map_err(failed)?;
        // SAFETY: the resource is live, and the handle is a new one of this process that nothing else
        // closes.
        let shared = unsafe {
            let handle = resource
                .CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, PCWSTR::null())
                .map_err(failed)?;
            OwnedHandle::from_raw_handle(handle.0)
        };
        self.textures += 1;
        Ok(Slot {
            number: self.textures,
            texture,
            shared,
            at_game: false,
            is_known: false,
        })
    }
}
