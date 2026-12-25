//! Another process that makes shared textures with D3D11 on WARP, as the browser's helper does, and
//! the copying of their handles into this one, as the client does.

use std::ffi::c_void;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_UNKNOWN;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_QUERY_DESC,
    D3D11_QUERY_EVENT, D3D11_RESOURCE_MISC_SHARED, D3D11_RESOURCE_MISC_SHARED_NTHANDLE,
    D3D11_SDK_VERSION, D3D11_SUBRESOURCE_DATA, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SHARED_RESOURCE_READ, IDXGIAdapter,
    IDXGIFactory4, IDXGIResource1,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{BOOL, Interface, PCWSTR};

/// Set for the process that makes the textures.
const MAKER: &str = "SIXM_TEST_TEXTURE_MAKER";
/// The width and the height of each texture.
pub(super) const SIDE: u32 = 64;
/// One BGRA pixel that no cleared memory has.
pub(super) const COLOUR: [u8; 4] = [0x20, 0x40, 0x80, 0xff];
const PATIENCE: Duration = Duration::from_secs(30);

/// The running process with its textures; it is ended when this goes.
pub(super) struct Maker {
    child: Child,
    /// Handles of this process: of a picture of [`COLOUR`], and of one in a format that is refused.
    pub(super) handles: [u32; 2],
}

impl Maker {
    pub(super) fn start() -> Self {
        let child = Command::new(std::env::current_exe().expect("this test"))
            .args(["present::tests::maker::process", "--exact", "--ignored"])
            .arg("--nocapture")
            .env(MAKER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the other process");
        let mut maker = Self {
            child,
            handles: [0; 2],
        };
        let stdout = maker.child.stdout.take().expect("piped");
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if send.send(line).is_err() {
                    break;
                }
            }
        });
        let mut handles = Vec::new();
        while handles.len() < maker.handles.len() {
            let line = lines.recv_timeout(PATIENCE).expect("a line of the maker");
            if let Some(remote) = line.strip_prefix("TEXTURE ") {
                handles.push(maker.duplicate(remote.parse().expect("a handle")));
            }
        }
        maker.handles.copy_from_slice(&handles);
        maker
    }

    fn duplicate(&self, remote: usize) -> u32 {
        let mut local = HANDLE::default();
        // SAFETY: the process handle is the live child's, and `remote` is a handle it keeps open.
        unsafe {
            DuplicateHandle(
                HANDLE(self.child.as_raw_handle()),
                HANDLE(remote as *mut c_void),
                GetCurrentProcess(),
                &mut local,
                0,
                false,
                DUPLICATE_SAME_ACCESS,
            )
        }
        .expect("duplicated");
        u32::try_from(local.0 as usize).expect("a handle has 32 bits")
    }
}

impl Drop for Maker {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The other process. It writes a line for each texture and keeps them until its stdin ends.
#[test]
#[ignore = "the other process of the present test"]
fn process() {
    if std::env::var_os(MAKER).is_none() {
        return;
    }
    let (mut device, mut context) = (None, None);
    // SAFETY: WARP's adapter with the matching driver type, and valid out pointers.
    unsafe {
        let factory: IDXGIFactory4 =
            CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        let warp: IDXGIAdapter = factory.EnumWarpAdapter().expect("WARP");
        D3D11CreateDevice(
            &warp,
            D3D_DRIVER_TYPE_UNKNOWN,
            HMODULE::default(),
            D3D11_CREATE_DEVICE_BGRA_SUPPORT,
            None,
            D3D11_SDK_VERSION,
            Some(&mut device),
            None,
            Some(&mut context),
        )
        .expect("a D3D11 device");
    }
    let (device, context) = (device.expect("a device"), context.expect("a context"));
    let make = |format: DXGI_FORMAT, pixel: &[u8]| {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: SIDE,
            Height: SIDE,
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
        let pixels = pixel.repeat((SIDE * SIDE) as usize);
        let data = D3D11_SUBRESOURCE_DATA {
            pSysMem: pixels.as_ptr().cast(),
            SysMemPitch: SIDE * pixel.len() as u32,
            SysMemSlicePitch: 0,
        };
        let mut texture = None;
        // SAFETY: a valid description, and `pixels` holds SIDE rows of SIDE pixels.
        unsafe { device.CreateTexture2D(&desc, Some(&data), Some(&mut texture)) }.expect("made");
        let texture = texture.expect("a texture");
        let resource: IDXGIResource1 = texture.cast().expect("IDXGIResource1");
        // SAFETY: the resource is live.
        let handle = unsafe {
            resource.CreateSharedHandle(None, DXGI_SHARED_RESOURCE_READ.0, PCWSTR::null())
        }
        .expect("a handle");
        (texture, handle)
    };
    let kept = [
        make(DXGI_FORMAT_B8G8R8A8_UNORM, &COLOUR),
        make(DXGI_FORMAT_R16G16B16A16_FLOAT, &[0; 8]),
    ];

    // A picture is sent only once the GPU has made it.
    let event = D3D11_QUERY_DESC {
        Query: D3D11_QUERY_EVENT,
        MiscFlags: 0,
    };
    let mut query = None;
    // SAFETY: a valid description, and `done` has the size of what the query answers.
    unsafe {
        device.CreateQuery(&event, Some(&mut query)).expect("made");
        let query = query.expect("a query");
        context.End(&query);
        context.Flush();
        let start = Instant::now();
        let mut done = BOOL(0);
        while !done.as_bool() {
            let out = std::ptr::from_mut(&mut done).cast::<c_void>();
            context
                .GetData(&query, Some(out), size_of::<BOOL>() as u32, 0)
                .expect("asked");
            assert!(start.elapsed() < PATIENCE, "the GPU does not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
    for (_, handle) in &kept {
        // The empty line ends what the test runner wrote without one.
        println!("\nTEXTURE {}", handle.0 as usize);
    }
    std::io::stdout().flush().expect("flushed");
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}
