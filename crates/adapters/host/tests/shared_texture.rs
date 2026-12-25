//! What the game's D3D12 device opens of a picture that another process made with D3D11 (#154).
//!
//! The browser's helper makes each picture, the client copies its handle out of the helper, and the
//! compositor opens it. Here the two sides are two processes on WARP, for both kinds of sharing
//! that could be used, and the answer for each is written to the log.

#![cfg(windows)]

use std::ffi::c_void;
use std::io::{BufRead, BufReader, Read, Write};
use std::mem::ManuallyDrop;
use std::os::windows::io::AsRawHandle;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use windows::Win32::Foundation::{
    CloseHandle, DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HMODULE,
};
use windows::Win32::Graphics::Direct3D::{D3D_DRIVER_TYPE_UNKNOWN, D3D_FEATURE_LEVEL_11_0};
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT, D3D11_QUERY_DESC,
    D3D11_QUERY_EVENT, D3D11_RESOURCE_MISC_FLAG, D3D11_RESOURCE_MISC_SHARED,
    D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX, D3D11_RESOURCE_MISC_SHARED_NTHANDLE, D3D11_SDK_VERSION,
    D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT, D3D11CreateDevice, ID3D11Device,
    ID3D11DeviceContext, ID3D11Texture2D,
};
use windows::Win32::Graphics::Direct3D12::{
    D3D12_COMMAND_LIST_TYPE_DIRECT, D3D12_COMMAND_QUEUE_DESC, D3D12_FENCE_FLAG_NONE,
    D3D12_HEAP_FLAG_NONE, D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_READBACK,
    D3D12_PLACED_SUBRESOURCE_FOOTPRINT, D3D12_RANGE, D3D12_RESOURCE_DESC,
    D3D12_RESOURCE_DIMENSION_BUFFER, D3D12_RESOURCE_STATE_COPY_DEST, D3D12_SUBRESOURCE_FOOTPRINT,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12CreateDevice, ID3D12CommandAllocator, ID3D12CommandQueue,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12Resource,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory2, DXGI_CREATE_FACTORY_FLAGS, DXGI_SHARED_RESOURCE_READ, IDXGIAdapter,
    IDXGIFactory4, IDXGIKeyedMutex, IDXGIResource1,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::{BOOL, Interface, PCWSTR};

/// Set for the process that makes the textures.
const MAKER: &str = "SIXM_TEST_TEXTURE_MAKER";
/// The width and the height; one row is then exactly the pitch that a copy asks for.
const SIDE: u32 = 64;
/// One BGRA pixel that no cleared memory has.
const COLOUR: [u8; 4] = [0x20, 0x40, 0x80, 0xff];
const PATIENCE: Duration = Duration::from_secs(30);

fn kinds() -> [(&'static str, D3D11_RESOURCE_MISC_FLAG); 2] {
    let nt = D3D11_RESOURCE_MISC_SHARED_NTHANDLE;
    [
        ("plain", nt | D3D11_RESOURCE_MISC_SHARED),
        ("keyed", nt | D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX),
    ]
}

fn warp() -> IDXGIAdapter {
    // SAFETY: plain creation calls.
    unsafe {
        let factory: IDXGIFactory4 =
            CreateDXGIFactory2(DXGI_CREATE_FACTORY_FLAGS(0)).expect("a factory");
        factory.EnumWarpAdapter().expect("WARP")
    }
}

/// Makes one texture, fills it, waits until the GPU has done so, and names it with an NT handle.
fn make(
    device: &ID3D11Device,
    context: &ID3D11DeviceContext,
    flags: D3D11_RESOURCE_MISC_FLAG,
) -> windows::core::Result<(ID3D11Texture2D, HANDLE)> {
    let desc = D3D11_TEXTURE2D_DESC {
        Width: SIDE,
        Height: SIDE,
        MipLevels: 1,
        ArraySize: 1,
        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        Usage: D3D11_USAGE_DEFAULT,
        BindFlags: D3D11_BIND_SHADER_RESOURCE.0 as u32,
        CPUAccessFlags: 0,
        MiscFlags: flags.0 as u32,
    };
    let pixels = COLOUR.repeat((SIDE * SIDE) as usize);
    // SAFETY: valid descriptions and out pointers; `pixels` holds SIDE rows of SIDE pixels.
    unsafe {
        let mut texture = None;
        device.CreateTexture2D(&desc, None, Some(&mut texture))?;
        let texture: ID3D11Texture2D = texture.expect("a texture");
        let mutex = (flags & D3D11_RESOURCE_MISC_SHARED_KEYEDMUTEX != D3D11_RESOURCE_MISC_FLAG(0))
            .then(|| texture.cast::<IDXGIKeyedMutex>())
            .transpose()?;
        if let Some(mutex) = &mutex {
            mutex.AcquireSync(0, 5000)?;
        }
        context.UpdateSubresource(&texture, 0, None, pixels.as_ptr().cast(), SIDE * 4, 0);
        if let Some(mutex) = &mutex {
            mutex.ReleaseSync(0)?;
        }

        let mut query = None;
        let event = D3D11_QUERY_DESC {
            Query: D3D11_QUERY_EVENT,
            MiscFlags: 0,
        };
        device.CreateQuery(&event, Some(&mut query))?;
        let query = query.expect("a query");
        context.End(&query);
        context.Flush();
        let start = Instant::now();
        let mut done = BOOL(0);
        while !done.as_bool() {
            let out = std::ptr::from_mut(&mut done).cast::<c_void>();
            context.GetData(&query, Some(out), size_of::<BOOL>() as u32, 0)?;
            assert!(start.elapsed() < PATIENCE, "the copy does not finish");
            std::thread::sleep(Duration::from_millis(1));
        }

        let handle = texture.cast::<IDXGIResource1>()?.CreateSharedHandle(
            None,
            DXGI_SHARED_RESOURCE_READ.0,
            PCWSTR::null(),
        )?;
        Ok((texture, handle))
    }
}

/// The other process. It writes one line for each kind and keeps its textures until its stdin ends.
#[test]
#[ignore = "the other process of the test below"]
fn maker() {
    if std::env::var_os(MAKER).is_none() {
        return;
    }
    let (mut device, mut context) = (None, None);
    // SAFETY: WARP's adapter with the matching driver type, and valid out pointers.
    unsafe {
        D3D11CreateDevice(
            &warp(),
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
    let mut kept = Vec::new();
    for (kind, flags) in kinds() {
        // The empty line ends what the test runner wrote without one.
        match make(&device, &context, flags) {
            Ok((texture, handle)) => {
                println!("\nTEXTURE {kind} {}", handle.0 as usize);
                kept.push(texture);
            }
            Err(error) => println!("\nREFUSED {kind} {error}"),
        }
    }
    println!("DONE");
    std::io::stdout().flush().expect("flushed");
    let _ = std::io::stdin().read_to_end(&mut Vec::new());
}

struct Maker(Child);

impl Drop for Maker {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Opens the other process's handle on `device` and reads its first pixel back.
fn read_pixel(device: &ID3D12Device, maker: &Child, remote: usize) -> Result<[u8; 4], String> {
    let step = |step: &'static str| move |error: windows::core::Error| format!("{step}: {error}");
    // SAFETY: the process handle is the live child's, `remote` is a handle it keeps open, every
    // description and out pointer is valid, and the list is closed before it is executed.
    unsafe {
        let mut local = HANDLE::default();
        DuplicateHandle(
            HANDLE(maker.as_raw_handle()),
            HANDLE(remote as *mut c_void),
            GetCurrentProcess(),
            &mut local,
            0,
            false,
            DUPLICATE_SAME_ACCESS,
        )
        .map_err(step("DuplicateHandle"))?;
        let mut texture: Option<ID3D12Resource> = None;
        let opened = device.OpenSharedHandle(local, &mut texture);
        let _ = CloseHandle(local);
        opened.map_err(step("OpenSharedHandle"))?;
        let texture = texture.ok_or("OpenSharedHandle gave nothing")?;

        let size = u64::from(SIDE * SIDE * 4);
        let heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_READBACK,
            ..Default::default()
        };
        let buffer = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Width: size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            ..Default::default()
        };
        let mut readback: Option<ID3D12Resource> = None;
        device
            .CreateCommittedResource(
                &heap,
                D3D12_HEAP_FLAG_NONE,
                &buffer,
                D3D12_RESOURCE_STATE_COPY_DEST,
                None,
                &mut readback,
            )
            .map_err(step("the readback buffer"))?;
        let readback = readback.expect("a buffer");

        let queue: ID3D12CommandQueue = device
            .CreateCommandQueue(&D3D12_COMMAND_QUEUE_DESC::default())
            .map_err(step("a queue"))?;
        let allocator: ID3D12CommandAllocator = device
            .CreateCommandAllocator(D3D12_COMMAND_LIST_TYPE_DIRECT)
            .map_err(step("an allocator"))?;
        let list: ID3D12GraphicsCommandList = device
            .CreateCommandList(0, D3D12_COMMAND_LIST_TYPE_DIRECT, &allocator, None)
            .map_err(step("a list"))?;
        // The copies of the two resources in the locations are not released: the test ends.
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(readback.clone())),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                    Offset: 0,
                    Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                        Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                        Width: SIDE,
                        Height: SIDE,
                        Depth: 1,
                        RowPitch: SIDE * 4,
                    },
                },
            },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture)),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        // A shared texture is in the common state, from which a copy needs no barrier.
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        list.Close().map_err(step("the list"))?;
        queue.ExecuteCommandLists(&[Some(list.cast().map_err(step("the list"))?)]);
        let fence: ID3D12Fence = device
            .CreateFence(0, D3D12_FENCE_FLAG_NONE)
            .map_err(step("a fence"))?;
        queue.Signal(&fence, 1).map_err(step("the signal"))?;
        let start = Instant::now();
        while fence.GetCompletedValue() < 1 {
            if start.elapsed() > PATIENCE {
                return Err("the copy does not finish".into());
            }
            std::thread::sleep(Duration::from_millis(1));
        }
        device
            .GetDeviceRemovedReason()
            .map_err(step("the device"))?;

        let mut data = std::ptr::null_mut();
        let all = D3D12_RANGE {
            Begin: 0,
            End: size as usize,
        };
        readback
            .Map(0, Some(&all), Some(&mut data))
            .map_err(step("Map"))?;
        let pixel = *data.cast::<[u8; 4]>();
        readback.Unmap(0, None);
        Ok(pixel)
    }
}

#[test]
fn the_games_device_opens_a_texture_of_another_process() {
    let mut maker = Maker(
        Command::new(std::env::current_exe().expect("this test"))
            .args(["maker", "--exact", "--ignored", "--nocapture"])
            .env(MAKER, "1")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .expect("the other process"),
    );
    let stdout = maker.0.stdout.take().expect("piped");
    let (send, lines) = mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });

    let mut device: Option<ID3D12Device> = None;
    // SAFETY: a valid adapter and out pointer.
    unsafe { D3D12CreateDevice(&warp(), D3D_FEATURE_LEVEL_11_0, &mut device) }.expect("a device");
    let device = device.expect("a device");

    let mut answers = Vec::new();
    loop {
        let line = lines.recv_timeout(PATIENCE).expect("a line of the maker");
        let mut words = line.splitn(3, ' ');
        let answer = match (words.next(), words.next(), words.next()) {
            (Some("DONE"), ..) => break,
            (Some("TEXTURE"), Some(kind), Some(handle)) => {
                let handle = handle.parse().expect("a handle");
                (kind.to_owned(), read_pixel(&device, &maker.0, handle))
            }
            (Some("REFUSED"), Some(kind), Some(why)) => {
                (kind.to_owned(), Err(format!("D3D11 refuses it: {why}")))
            }
            _ => continue,
        };
        // Past the capture of the test runner, so that the CI log has it when the test passes.
        writeln!(
            std::io::stderr(),
            "shared texture, {}: {:?}",
            answer.0,
            answer.1
        )
        .expect("stderr");
        answers.push(answer);
    }

    assert_eq!(answers.len(), 2, "one answer for each kind");
    // The contract with the helper: no keyed mutex.
    assert_eq!(answers[0], ("plain".to_owned(), Ok(COLOUR)));
}
