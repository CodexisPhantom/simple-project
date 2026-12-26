//! The copy of a paint into the textures that the game reads, on WARP: what a browser shares is a
//! texture of this test.
#![cfg(windows)]

mod d3d;

use std::os::windows::io::{AsRawHandle as _, OwnedHandle};

use sixm_ui_cef::paint::{Painter, is_software};
use sixm_ui_cef::wire::FromHelper;
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R16G16B16A16_FLOAT,
};
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, IDXGIAdapter, IDXGIFactory4};

const RED: [u8; 4] = [0, 0, 255, 255];
const BLUE: [u8; 4] = [255, 0, 0, 255];
const GREEN: [u8; 4] = [0, 255, 0, 255];

fn paint(painter: &mut Painter, source: &OwnedHandle) -> Vec<FromHelper> {
    let mut said = Vec::new();
    painter.paint(source.as_raw_handle(), 3, &mut said).unwrap();
    said
}

/// The number of the texture and the handle of a paint that the game hears of.
fn painted(said: &FromHelper) -> (u64, u32) {
    match said {
        FromHelper::Painted {
            texture,
            handle,
            after: 3,
            ..
        } => (*texture, *handle),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_paint_goes_into_a_texture_that_the_game_does_not_have() {
    let adapter = d3d::warp();
    let gpu = d3d::Gpu::new(adapter);
    let mut painter = Painter::new(adapter).unwrap();
    let bgra = DXGI_FORMAT_B8G8R8A8_UNORM;
    let [red, blue, green] = [RED, BLUE, GREEN].map(|it| gpu.picture(64, 32, bgra, &it));

    let (first, at_first) = painted(&paint(&mut painter, &red)[0]);
    assert_eq!(gpu.look(at_first), (64, 32, RED));
    let (second, at_second) = painted(&paint(&mut painter, &blue)[0]);
    assert_ne!(second, first);
    assert_eq!(gpu.look(at_second), (64, 32, BLUE));
    assert_eq!(gpu.look(at_first), (64, 32, RED), "the game still reads it");
    // Both are at the game: the paint is dropped, and there is no third texture.
    assert_eq!(paint(&mut painter, &green), []);
    assert_eq!(painter.held(), 2);
    assert!(painter.release(first), "a paint is due");
    assert_eq!(painted(&paint(&mut painter, &green)[0]), (first, at_first));
    assert_eq!(gpu.look(at_first), (64, 32, GREEN));
    assert!(!painter.release(second), "nothing is due");
    assert!(!painter.release(99));
}

#[test]
fn another_size_makes_other_textures_and_keeps_each_handle_until_the_game_has_its_own() {
    let adapter = d3d::warp();
    let gpu = d3d::Gpu::new(adapter);
    let mut painter = Painter::new(adapter).unwrap();
    let bgra = DXGI_FORMAT_B8G8R8A8_UNORM;
    let small = gpu.picture(64, 32, bgra, &RED);
    let large = gpu.picture(128, 96, bgra, &BLUE);

    let (first, _) = painted(&paint(&mut painter, &small)[0]);
    let said = paint(&mut painter, &large);
    // Only of the one that the game has heard of.
    assert_eq!(said[0], FromHelper::Dropped { texture: first });
    let (new, at_new) = painted(&said[1]);
    assert_ne!(new, first);
    assert_eq!(gpu.look(at_new), (128, 96, BLUE));
    assert_eq!(painter.held(), 3);
    painter.release(first);
    assert_eq!(painter.held(), 2);

    let wrong = gpu.picture(64, 32, DXGI_FORMAT_R16G16B16A16_FLOAT, &[0; 8]);
    let mut said = Vec::new();
    assert!(painter.paint(wrong.as_raw_handle(), 3, &mut said).is_err());
    assert_eq!(said, []);
}

#[test]
fn windows_own_renderer_is_told_from_a_card() {
    // SAFETY: asks a new factory for the software adapter that every Windows has.
    let warp = unsafe {
        let factory: IDXGIFactory4 = CreateDXGIFactory1().unwrap();
        let warp: IDXGIAdapter = factory.EnumWarpAdapter().unwrap();
        warp.GetDesc().unwrap().AdapterLuid
    };
    let warp = (u64::from(warp.HighPart as u32) << 32) | u64::from(warp.LowPart);
    assert!(is_software(warp).unwrap());
    assert!(is_software(u64::MAX).is_err(), "no such adapter");
}
