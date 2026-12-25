//! The minimum D3D12 pipeline for the spike: one root signature (eight root
//! constants plus one SRV table and a static linear sampler), one quad
//! pipeline state per alpha mode, a descriptor heap, and one RGBA file
//! texture uploaded once through a command list slot.

use std::ffi::c_void;
use std::mem::ManuallyDrop;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use sixm_ui::{AlphaMode, CompositeFrame, FrameQuad, PixelRect, TextureCache, UvRect};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D::Fxc::D3DCompile;
use windows::Win32::Graphics::Direct3D::{D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP, ID3DBlob};
use windows::Win32::Graphics::Direct3D12::{
    D3D_ROOT_SIGNATURE_VERSION_1, D3D12_BLEND_DESC, D3D12_BLEND_INV_SRC_ALPHA, D3D12_BLEND_ONE,
    D3D12_BLEND_OP_ADD, D3D12_BLEND_SRC_ALPHA, D3D12_CACHED_PIPELINE_STATE,
    D3D12_COMPARISON_FUNC_ALWAYS, D3D12_CPU_DESCRIPTOR_HANDLE, D3D12_CULL_MODE_NONE,
    D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING, D3D12_DEPTH_STENCIL_DESC, D3D12_DEPTH_STENCILOP_DESC,
    D3D12_DEPTH_WRITE_MASK_ZERO, D3D12_DESCRIPTOR_HEAP_DESC,
    D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE, D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
    D3D12_DESCRIPTOR_RANGE, D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND, D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
    D3D12_FENCE_FLAG_NONE, D3D12_FILL_MODE_SOLID, D3D12_FILTER_MIN_MAG_MIP_LINEAR,
    D3D12_GPU_DESCRIPTOR_HANDLE, D3D12_GRAPHICS_PIPELINE_STATE_DESC, D3D12_HEAP_FLAG_NONE,
    D3D12_HEAP_PROPERTIES, D3D12_HEAP_TYPE_DEFAULT, D3D12_HEAP_TYPE_UPLOAD,
    D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED, D3D12_INPUT_ELEMENT_DESC, D3D12_INPUT_LAYOUT_DESC,
    D3D12_LOGIC_OP_NOOP, D3D12_PIPELINE_STATE_FLAG_NONE, D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
    D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE, D3D12_RASTERIZER_DESC, D3D12_RENDER_TARGET_BLEND_DESC,
    D3D12_RESOURCE_BARRIER, D3D12_RESOURCE_BARRIER_0, D3D12_RESOURCE_BARRIER_FLAG_NONE,
    D3D12_RESOURCE_BARRIER_TYPE_TRANSITION, D3D12_RESOURCE_DESC, D3D12_RESOURCE_DIMENSION_BUFFER,
    D3D12_RESOURCE_DIMENSION_TEXTURE2D, D3D12_RESOURCE_FLAG_NONE, D3D12_RESOURCE_STATE_COPY_DEST,
    D3D12_RESOURCE_STATE_GENERIC_READ, D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
    D3D12_RESOURCE_STATE_PRESENT, D3D12_RESOURCE_STATE_RENDER_TARGET,
    D3D12_RESOURCE_TRANSITION_BARRIER, D3D12_ROOT_CONSTANTS, D3D12_ROOT_DESCRIPTOR_TABLE,
    D3D12_ROOT_PARAMETER, D3D12_ROOT_PARAMETER_0, D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
    D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE, D3D12_ROOT_SIGNATURE_DESC,
    D3D12_ROOT_SIGNATURE_FLAG_NONE, D3D12_ROOT_SIGNATURE_FLAGS, D3D12_SHADER_BYTECODE,
    D3D12_SHADER_RESOURCE_VIEW_DESC, D3D12_SHADER_VISIBILITY_ALL, D3D12_SHADER_VISIBILITY_PIXEL,
    D3D12_SRV_DIMENSION_TEXTURE2D, D3D12_STATIC_SAMPLER_DESC, D3D12_STREAM_OUTPUT_DESC,
    D3D12_SUBRESOURCE_FOOTPRINT, D3D12_TEX2D_SRV, D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
    D3D12_TEXTURE_COPY_LOCATION, D3D12_TEXTURE_COPY_LOCATION_0,
    D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT, D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
    D3D12_TEXTURE_LAYOUT_ROW_MAJOR, D3D12_TEXTURE_LAYOUT_UNKNOWN, D3D12_VIEWPORT,
    D3D12SerializeRootSignature, ID3D12CommandAllocator, ID3D12CommandList, ID3D12DescriptorHeap,
    ID3D12Device, ID3D12Fence, ID3D12GraphicsCommandList, ID3D12PipelineState, ID3D12Resource,
    ID3D12RootSignature,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_R8G8B8A8_UNORM, DXGI_FORMAT_UNKNOWN, DXGI_SAMPLE_DESC,
};
use windows::core::{Interface, PCSTR};

#[cfg(feature = "dev-tools")]
use super::dev_tools;
use super::texture;
use crate::metrics;

const SHADER: &str = r#"
cbuffer Quad : register(b0) {
    float4 Rect;
    float4 Uv;
};
struct VsOut {
    float4 pos : SV_Position;
    float2 uv : TEXCOORD0;
};
VsOut VSMain(uint id : SV_VertexID) {
    float2 c = float2((id & 1) ? 1.0 : 0.0, (id & 2) ? 1.0 : 0.0);
    VsOut o;
    o.pos = float4(Rect.x + c.x * Rect.z, Rect.y - c.y * Rect.w, 0.0, 1.0);
    o.uv = float2(Uv.x + c.x * (Uv.z - Uv.x), Uv.y + c.y * (Uv.w - Uv.y));
    return o;
}
Texture2D tex : register(t0);
SamplerState samp : register(s0);
float4 PSMain(VsOut input) : SV_Target {
    return tex.Sample(samp, input.uv);
}
"#;

const EMBEDDED_BMP: &[u8] = include_bytes!("../../../../../data/spike7/overlay.bmp");
const COMMAND_SLOTS: usize = 4;
const DESCRIPTORS: u32 = 64;
/// Where our own textures are in the heap. The pages' come after them.
const CURSOR_SLOT: u32 = 0;
const TEST_SLOT: u32 = 1;

static TEXTURE: OnceLock<Arc<TextureData>> = OnceLock::new();

/// Decoded RGBA8 pixels of the file texture.
pub(crate) struct TextureData {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) rgba: Vec<u8>,
}

/// Load the spike texture on the worker thread: `SIXM_SPIKE_TEXTURE` when set
/// and readable, else the embedded `data/spike7/overlay.bmp`.
pub(crate) fn init_texture() {
    let texture = match std::env::var("SIXM_SPIKE_TEXTURE") {
        Ok(path) if !path.trim().is_empty() => match std::fs::read(path.trim())
            .map_err(|error| error.to_string())
            .and_then(|bytes| parse_bmp(&bytes))
        {
            Ok(texture) => texture,
            Err(error) => {
                tracing::warn!(%error, path = %path, "spike texture unreadable; using embedded overlay.bmp");
                parse_embedded()
            }
        },
        _ => parse_embedded(),
    };
    let _ = TEXTURE.set(Arc::new(texture));
}

fn parse_embedded() -> TextureData {
    match parse_bmp(EMBEDDED_BMP) {
        Ok(texture) => texture,
        Err(error) => {
            tracing::error!(%error, "embedded overlay.bmp is invalid; drawing an 8x8 white quad texture");
            TextureData {
                width: 8,
                height: 8,
                rgba: vec![255; 8 * 8 * 4],
            }
        }
    }
}

pub(crate) fn texture_data() -> Arc<TextureData> {
    TEXTURE.get_or_init(|| Arc::new(parse_embedded())).clone()
}

/// Parse an uncompressed 24- or 32-bit BMP into top-down RGBA8.
pub(crate) fn parse_bmp(bytes: &[u8]) -> Result<TextureData, String> {
    if bytes.len() < 54 || &bytes[0..2] != b"BM" {
        return Err("not a BMP file".to_owned());
    }
    let pixel_offset = u32::from_le_bytes([bytes[10], bytes[11], bytes[12], bytes[13]]) as usize;
    let header_size = u32::from_le_bytes([bytes[14], bytes[15], bytes[16], bytes[17]]);
    if header_size < 40 {
        return Err("BMP header is too small".to_owned());
    }
    let width = i32::from_le_bytes([bytes[18], bytes[19], bytes[20], bytes[21]]);
    let height = i32::from_le_bytes([bytes[22], bytes[23], bytes[24], bytes[25]]);
    let planes = u16::from_le_bytes([bytes[26], bytes[27]]);
    let bpp = u16::from_le_bytes([bytes[28], bytes[29]]);
    let compression = u32::from_le_bytes([bytes[30], bytes[31], bytes[32], bytes[33]]);
    if planes != 1 || compression != 0 || (bpp != 24 && bpp != 32) {
        return Err(format!(
            "unsupported BMP layout: planes={planes} bpp={bpp} compression={compression}"
        ));
    }
    if width <= 0 || height == 0 {
        return Err(format!("invalid BMP size {width}x{height}"));
    }
    let width = width as u32;
    let abs_height = height.unsigned_abs();
    if width > 8192 || abs_height > 8192 {
        return Err(format!("BMP too large: {width}x{abs_height}"));
    }
    let bytes_per_pixel = usize::from(bpp / 8);
    let row_bytes = usize::try_from(width)
        .ok()
        .and_then(|width| width.checked_mul(bytes_per_pixel))
        .ok_or_else(|| "BMP row overflow".to_owned())?;
    let stride = row_bytes.div_ceil(4) * 4;
    let pixel_bytes = stride
        .checked_mul(abs_height as usize)
        .ok_or_else(|| "BMP size overflow".to_owned())?;
    if pixel_offset
        .checked_add(pixel_bytes)
        .is_none_or(|end| end > bytes.len())
    {
        return Err("BMP pixel data is truncated".to_owned());
    }
    let top_down = height < 0;
    let mut rgba = Vec::with_capacity(row_bytes.saturating_mul(abs_height as usize));
    for y in 0..abs_height {
        let source_y = if top_down { y } else { abs_height - 1 - y };
        let row_start = pixel_offset + source_y as usize * stride;
        let row = &bytes[row_start..row_start + row_bytes];
        for pixel in row.chunks_exact(bytes_per_pixel) {
            let blue = pixel[0];
            let green = pixel[1];
            let red = pixel[2];
            let alpha = if bytes_per_pixel == 4 { pixel[3] } else { 255 };
            rgba.extend_from_slice(&[red, green, blue, alpha]);
        }
    }
    Ok(TextureData {
        width,
        height: abs_height,
        rgba,
    })
}

pub(super) fn compile_shader(source: &str, entry: PCSTR, target: PCSTR) -> Result<Vec<u8>, String> {
    let mut code: Option<ID3DBlob> = None;
    let mut errors: Option<ID3DBlob> = None;
    // SAFETY: source and names live through the call; both out pointers are
    // ours and the compiler writes owned `ID3DBlob` values into them.
    let compiled = unsafe {
        D3DCompile(
            source.as_ptr().cast(),
            source.len(),
            windows::core::s!("sixm-spike7"),
            None,
            None,
            entry,
            target,
            0,
            0,
            &mut code,
            Some(&mut errors),
        )
    };
    if let Err(error) = compiled {
        let message = errors.map_or_else(String::new, |blob| {
            // SAFETY: the blob's pointer and size describe its live buffer.
            let bytes = unsafe {
                std::slice::from_raw_parts(
                    blob.GetBufferPointer().cast::<u8>(),
                    blob.GetBufferSize(),
                )
            };
            String::from_utf8_lossy(bytes).into_owned()
        });
        return Err(format!("D3DCompile failed: {error}: {message}"));
    }
    let blob = code.ok_or_else(|| "D3DCompile returned no blob".to_owned())?;
    // SAFETY: the blob's pointer and size describe its live bytecode buffer.
    let bytes = unsafe {
        std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize())
    };
    Ok(bytes.to_vec())
}

fn blend_desc(alpha: AlphaMode) -> D3D12_BLEND_DESC {
    let mut render_targets = [D3D12_RENDER_TARGET_BLEND_DESC::default(); 8];
    render_targets[0] = D3D12_RENDER_TARGET_BLEND_DESC {
        BlendEnable: true.into(),
        LogicOpEnable: false.into(),
        SrcBlend: match alpha {
            AlphaMode::Premultiplied => D3D12_BLEND_ONE,
            AlphaMode::Straight => D3D12_BLEND_SRC_ALPHA,
        },
        DestBlend: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOp: D3D12_BLEND_OP_ADD,
        SrcBlendAlpha: D3D12_BLEND_ONE,
        DestBlendAlpha: D3D12_BLEND_INV_SRC_ALPHA,
        BlendOpAlpha: D3D12_BLEND_OP_ADD,
        LogicOp: D3D12_LOGIC_OP_NOOP,
        RenderTargetWriteMask: 0x0f,
    };
    D3D12_BLEND_DESC {
        AlphaToCoverageEnable: false.into(),
        IndependentBlendEnable: false.into(),
        RenderTarget: render_targets,
    }
}

pub(super) fn create_root_signature(
    device: &ID3D12Device,
    flags: D3D12_ROOT_SIGNATURE_FLAGS,
) -> Result<ID3D12RootSignature, String> {
    let ranges = [D3D12_DESCRIPTOR_RANGE {
        RangeType: D3D12_DESCRIPTOR_RANGE_TYPE_SRV,
        NumDescriptors: 1,
        BaseShaderRegister: 0,
        RegisterSpace: 0,
        OffsetInDescriptorsFromTableStart: D3D12_DESCRIPTOR_RANGE_OFFSET_APPEND,
    }];
    let params = [
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_32BIT_CONSTANTS,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                Constants: D3D12_ROOT_CONSTANTS {
                    ShaderRegister: 0,
                    RegisterSpace: 0,
                    Num32BitValues: 8,
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_ALL,
        },
        D3D12_ROOT_PARAMETER {
            ParameterType: D3D12_ROOT_PARAMETER_TYPE_DESCRIPTOR_TABLE,
            Anonymous: D3D12_ROOT_PARAMETER_0 {
                DescriptorTable: D3D12_ROOT_DESCRIPTOR_TABLE {
                    NumDescriptorRanges: ranges.len() as u32,
                    pDescriptorRanges: ranges.as_ptr(),
                },
            },
            ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        },
    ];
    let sampler = D3D12_STATIC_SAMPLER_DESC {
        Filter: D3D12_FILTER_MIN_MAG_MIP_LINEAR,
        AddressU: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressV: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        AddressW: D3D12_TEXTURE_ADDRESS_MODE_CLAMP,
        ComparisonFunc: D3D12_COMPARISON_FUNC_ALWAYS,
        MinLOD: 0.0,
        MaxLOD: f32::MAX,
        ShaderRegister: 0,
        RegisterSpace: 0,
        ShaderVisibility: D3D12_SHADER_VISIBILITY_PIXEL,
        ..Default::default()
    };
    let desc = D3D12_ROOT_SIGNATURE_DESC {
        NumParameters: params.len() as u32,
        pParameters: params.as_ptr(),
        NumStaticSamplers: 1,
        pStaticSamplers: &sampler,
        Flags: flags,
    };
    // SAFETY: `desc` points at live params, range and sampler; the serialized
    // blob is consumed completely before it is dropped.
    unsafe {
        let mut blob: Option<ID3DBlob> = None;
        D3D12SerializeRootSignature(&desc, D3D_ROOT_SIGNATURE_VERSION_1, &mut blob, None)
            .map_err(|error| format!("D3D12SerializeRootSignature failed: {error}"))?;
        let blob = blob.ok_or_else(|| "D3D12SerializeRootSignature returned no blob".to_owned())?;
        let bytes =
            std::slice::from_raw_parts(blob.GetBufferPointer().cast::<u8>(), blob.GetBufferSize());
        device
            .CreateRootSignature(0, bytes)
            .map_err(|error| format!("CreateRootSignature failed: {error}"))
    }
}

pub(super) fn create_pipeline_state(
    device: &ID3D12Device,
    root: &ID3D12RootSignature,
    vs: &[u8],
    ps: &[u8],
    format: DXGI_FORMAT,
    alpha: AlphaMode,
    layout: &[D3D12_INPUT_ELEMENT_DESC],
) -> Result<ID3D12PipelineState, String> {
    let mut rtv_formats = [DXGI_FORMAT_UNKNOWN; 8];
    rtv_formats[0] = format;
    // SAFETY: `root` stays alive across `CreateGraphicsPipelineState`; the
    // copied interface pointer is held in `ManuallyDrop` so the descriptor
    // borrows it without an AddRef/Release pair.
    let borrowed_root = unsafe { std::ptr::read(root) };
    let desc = D3D12_GRAPHICS_PIPELINE_STATE_DESC {
        pRootSignature: ManuallyDrop::new(Some(borrowed_root)),
        VS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: vs.as_ptr().cast(),
            BytecodeLength: vs.len(),
        },
        PS: D3D12_SHADER_BYTECODE {
            pShaderBytecode: ps.as_ptr().cast(),
            BytecodeLength: ps.len(),
        },
        StreamOutput: D3D12_STREAM_OUTPUT_DESC::default(),
        BlendState: blend_desc(alpha),
        SampleMask: u32::MAX,
        RasterizerState: D3D12_RASTERIZER_DESC {
            FillMode: D3D12_FILL_MODE_SOLID,
            CullMode: D3D12_CULL_MODE_NONE,
            DepthClipEnable: true.into(),
            ..Default::default()
        },
        DepthStencilState: D3D12_DEPTH_STENCIL_DESC {
            DepthEnable: false.into(),
            DepthWriteMask: D3D12_DEPTH_WRITE_MASK_ZERO,
            DepthFunc: D3D12_COMPARISON_FUNC_ALWAYS,
            FrontFace: D3D12_DEPTH_STENCILOP_DESC::default(),
            BackFace: D3D12_DEPTH_STENCILOP_DESC::default(),
            ..Default::default()
        },
        InputLayout: D3D12_INPUT_LAYOUT_DESC {
            pInputElementDescs: layout.as_ptr(),
            NumElements: layout.len() as u32,
        },
        IBStripCutValue: D3D12_INDEX_BUFFER_STRIP_CUT_VALUE_DISABLED,
        PrimitiveTopologyType: D3D12_PRIMITIVE_TOPOLOGY_TYPE_TRIANGLE,
        NumRenderTargets: 1,
        RTVFormats: rtv_formats,
        DSVFormat: DXGI_FORMAT_UNKNOWN,
        SampleDesc: DXGI_SAMPLE_DESC {
            Count: 1,
            Quality: 0,
        },
        CachedPSO: D3D12_CACHED_PIPELINE_STATE::default(),
        Flags: D3D12_PIPELINE_STATE_FLAG_NONE,
        ..Default::default()
    };
    // SAFETY: all pointers in `desc` reference live data for the call; the
    // root signature and shader blobs outlive the created pipeline state.
    unsafe {
        device
            .CreateGraphicsPipelineState(&desc)
            .map_err(|error| format!("CreateGraphicsPipelineState failed: {error}"))
    }
}

struct CommandSlot {
    allocator: ID3D12CommandAllocator,
    list: ID3D12GraphicsCommandList,
    fence_value: u64,
    /// The epoch of the frame it drew.
    epoch: u64,
}

/// A texture of our own: uploaded with the first list that is recorded, and kept.
pub(super) struct Builtin {
    texture: ID3D12Resource,
    upload: ID3D12Resource,
    footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
}

impl Builtin {
    pub(super) fn new(
        device: &ID3D12Device,
        texture: &TextureData,
        descriptor: D3D12_CPU_DESCRIPTOR_HANDLE,
    ) -> Result<Self, String> {
        let row_pitch = (texture.width.saturating_mul(4).saturating_add(255)) & !255;
        let upload_size = u64::from(row_pitch)
            .checked_mul(u64::from(texture.height))
            .ok_or_else(|| "texture upload size overflow".to_owned())?;
        let upload_heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_UPLOAD,
            ..Default::default()
        };
        let upload_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
            Alignment: 0,
            Width: upload_size,
            Height: 1,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_UNKNOWN,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        // SAFETY: plain committed-resource creation with live descriptions.
        let upload: ID3D12Resource = unsafe {
            let mut upload: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &upload_heap,
                    D3D12_HEAP_FLAG_NONE,
                    &upload_desc,
                    D3D12_RESOURCE_STATE_GENERIC_READ,
                    None,
                    &mut upload,
                )
                .map_err(|error| format!("CreateCommittedResource(upload) failed: {error}"))?;
            upload
                .ok_or_else(|| "CreateCommittedResource(upload) returned no resource".to_owned())?
        };
        // SAFETY: the upload resource is mapped once for the whole upload and
        // unmapped before it is used; all rows fit in `upload_size`.
        unsafe {
            let mut mapped: *mut c_void = null_mut();
            upload
                .Map(0, None, Some(&mut mapped))
                .map_err(|error| format!("Map(upload) failed: {error}"))?;
            if mapped.is_null() {
                return Err("Map(upload) returned a null pointer".to_owned());
            }
            let row_bytes = texture.width as usize * 4;
            for y in 0..texture.height as usize {
                let destination = (mapped.cast::<u8>()).add(y * row_pitch as usize);
                let source = &texture.rgba[y * row_bytes..(y + 1) * row_bytes];
                std::ptr::copy_nonoverlapping(source.as_ptr(), destination, row_bytes);
            }
            upload.Unmap(0, None);
        }

        let texture_heap = D3D12_HEAP_PROPERTIES {
            Type: D3D12_HEAP_TYPE_DEFAULT,
            ..Default::default()
        };
        let texture_desc = D3D12_RESOURCE_DESC {
            Dimension: D3D12_RESOURCE_DIMENSION_TEXTURE2D,
            Alignment: 0,
            Width: u64::from(texture.width),
            Height: texture.height,
            DepthOrArraySize: 1,
            MipLevels: 1,
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Layout: D3D12_TEXTURE_LAYOUT_UNKNOWN,
            Flags: D3D12_RESOURCE_FLAG_NONE,
        };
        // SAFETY: plain committed-resource creation with live descriptions.
        let texture_resource: ID3D12Resource = unsafe {
            let mut made: Option<ID3D12Resource> = None;
            device
                .CreateCommittedResource(
                    &texture_heap,
                    D3D12_HEAP_FLAG_NONE,
                    &texture_desc,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                    None,
                    &mut made,
                )
                .map_err(|error| format!("CreateCommittedResource(texture) failed: {error}"))?;
            made.ok_or_else(|| "CreateCommittedResource(texture) returned no resource".to_owned())?
        };
        let srv_desc = D3D12_SHADER_RESOURCE_VIEW_DESC {
            Format: DXGI_FORMAT_R8G8B8A8_UNORM,
            ViewDimension: D3D12_SRV_DIMENSION_TEXTURE2D,
            Shader4ComponentMapping: D3D12_DEFAULT_SHADER_4_COMPONENT_MAPPING,
            Anonymous: windows::Win32::Graphics::Direct3D12::D3D12_SHADER_RESOURCE_VIEW_DESC_0 {
                Texture2D: D3D12_TEX2D_SRV {
                    MostDetailedMip: 0,
                    MipLevels: 1,
                    PlaneSlice: 0,
                    ResourceMinLODClamp: 0.0,
                },
            },
        };
        // SAFETY: the texture is a live resource and the descriptor handle
        // points into the SRV heap created above.
        unsafe {
            device.CreateShaderResourceView(&texture_resource, Some(&srv_desc), descriptor);
        }

        Ok(Self {
            texture: texture_resource,
            upload,
            footprint: D3D12_PLACED_SUBRESOURCE_FOOTPRINT {
                Offset: 0,
                Footprint: D3D12_SUBRESOURCE_FOOTPRINT {
                    Format: DXGI_FORMAT_R8G8B8A8_UNORM,
                    Width: texture.width,
                    Height: texture.height,
                    Depth: 1,
                    RowPitch: row_pitch,
                },
            },
        })
    }

    /// # Safety
    /// `list` is open, and `self` is kept until it has run.
    pub(super) unsafe fn upload(&self, list: &ID3D12GraphicsCommandList) {
        // SAFETY: bit-copying each live interface pointer into a `ManuallyDrop` lets the copy
        // locations borrow them for the call without a spurious AddRef or Release.
        let texture_ref = unsafe { std::ptr::read(&self.texture) };
        // SAFETY: the same borrow for the upload buffer.
        let upload_ref = unsafe { std::ptr::read(&self.upload) };
        let texture_location = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(texture_ref)),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                SubresourceIndex: 0,
            },
        };
        let upload_location = D3D12_TEXTURE_COPY_LOCATION {
            pResource: ManuallyDrop::new(Some(upload_ref)),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 {
                PlacedFootprint: self.footprint,
            },
        };
        let to_shader = transition_barrier(
            &self.texture,
            D3D12_RESOURCE_STATE_COPY_DEST,
            D3D12_RESOURCE_STATE_PIXEL_SHADER_RESOURCE,
        );
        // SAFETY: both locations name live resources, the footprint describes the upload buffer,
        // and the texture is in COPY_DEST until the barrier.
        unsafe {
            list.CopyTextureRegion(&texture_location, 0, 0, 0, &upload_location, None);
            list.ResourceBarrier(&[to_shader]);
        }
    }
}

/// The pointer, its tip at the top left: `#` is its black edge and `o` its white inside.
const CURSOR: [&str; 17] = [
    "#",
    "##",
    "#o#",
    "#oo#",
    "#ooo#",
    "#oooo#",
    "#ooooo#",
    "#oooooo#",
    "#ooooooo#",
    "#oooooooo#",
    "#ooooo#####",
    "#oo#oo#",
    "#o# #oo#",
    "##  #oo#",
    "#    #oo#",
    "     #oo#",
    "      ##",
];
pub(crate) const CURSOR_SIZE: (u32, u32) = (12, CURSOR.len() as u32);

fn cursor_data() -> TextureData {
    let (width, height) = CURSOR_SIZE;
    let mut rgba = Vec::with_capacity((width * height * 4) as usize);
    for row in CURSOR {
        let pixels = row.bytes().chain(std::iter::repeat(b' '));
        for pixel in pixels.take(width as usize) {
            rgba.extend_from_slice(match pixel {
                b'#' => &[0, 0, 0, 255],
                b'o' => &[255, 255, 255, 255],
                _ => &[0, 0, 0, 0],
            });
        }
    }
    TextureData {
        width,
        height,
        rgba,
    }
}

/// Counts a picture that did not open, and says why the first time.
fn refused(device: &ID3D12Device, error: &str) {
    static SAID: AtomicBool = AtomicBool::new(false);
    metrics::record_texture_refusal();
    if !SAID.swap(true, Ordering::Relaxed) {
        // SAFETY: the device is live.
        let luid = unsafe { device.GetAdapterLuid() };
        let adapter = format!("{:08x}:{:08x}", luid.HighPart, luid.LowPart);
        tracing::warn!(%adapter, %error, "the picture of a page does not open; it is not shown");
    }
}

/// The quad pipeline and its command list ring for one swap chain state.
pub(crate) struct QuadPipeline {
    root: ID3D12RootSignature,
    pipelines: [ID3D12PipelineState; 2],
    srv_heap: ID3D12DescriptorHeap,
    srv_gpu: D3D12_GPU_DESCRIPTOR_HANDLE,
    srv_step: u64,
    srv_cpu: D3D12_CPU_DESCRIPTOR_HANDLE,
    device: ID3D12Device,
    /// What pages share and is open, with views in the places after the built-in ones.
    pub(super) pages: TextureCache<ID3D12Resource>,
    /// How many times a page was unloaded when the pictures were last let go.
    unloads: u64,
    builtins: [Builtin; 2],
    needs_upload: bool,
    fence: ID3D12Fence,
    fence_value: u64,
    drawn: u64,
    slots: Vec<CommandSlot>,
    #[cfg(feature = "dev-tools")]
    overlay: dev_tools::Pass,
}

impl QuadPipeline {
    pub(crate) fn new(
        device: &ID3D12Device,
        format: DXGI_FORMAT,
        texture: Arc<TextureData>,
    ) -> Result<Self, String> {
        let vs = compile_shader(
            SHADER,
            windows::core::s!("VSMain"),
            windows::core::s!("vs_5_0"),
        )?;
        let ps = compile_shader(
            SHADER,
            windows::core::s!("PSMain"),
            windows::core::s!("ps_5_0"),
        )?;
        let root = create_root_signature(device, D3D12_ROOT_SIGNATURE_FLAG_NONE)?;
        let state = |alpha| create_pipeline_state(device, &root, &vs, &ps, format, alpha, &[]);
        let premultiplied = state(AlphaMode::Premultiplied)?;
        let straight = state(AlphaMode::Straight)?;

        // SAFETY: the device is live and the heap description is valid.
        let srv_heap: ID3D12DescriptorHeap = unsafe {
            device
                .CreateDescriptorHeap(&D3D12_DESCRIPTOR_HEAP_DESC {
                    Type: D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV,
                    NumDescriptors: DESCRIPTORS,
                    Flags: D3D12_DESCRIPTOR_HEAP_FLAG_SHADER_VISIBLE,
                    NodeMask: 0,
                })
                .map_err(|error| format!("CreateDescriptorHeap(SRV) failed: {error}"))?
        };
        // SAFETY: the heap is live.
        let (srv_gpu, srv_cpu) = unsafe {
            (
                srv_heap.GetGPUDescriptorHandleForHeapStart(),
                srv_heap.GetCPUDescriptorHandleForHeapStart(),
            )
        };

        // SAFETY: the device is live.
        let step = unsafe {
            device.GetDescriptorHandleIncrementSize(D3D12_DESCRIPTOR_HEAP_TYPE_CBV_SRV_UAV)
        };
        let at = |slot: u32| D3D12_CPU_DESCRIPTOR_HANDLE {
            ptr: srv_cpu.ptr + (slot * step) as usize,
        };
        let builtins = [
            Builtin::new(device, &cursor_data(), at(CURSOR_SLOT))?,
            Builtin::new(device, &texture, at(TEST_SLOT))?,
        ];

        // SAFETY: fence creation has no pointer preconditions.
        let fence: ID3D12Fence = unsafe {
            device
                .CreateFence(0, D3D12_FENCE_FLAG_NONE)
                .map_err(|error| format!("CreateFence failed: {error}"))?
        };
        let mut slots = Vec::with_capacity(COMMAND_SLOTS);
        for _ in 0..COMMAND_SLOTS {
            // SAFETY: command allocator and list creation have live pointers
            // and the list is closed before any reset or execution.
            let slot = unsafe {
                let allocator: ID3D12CommandAllocator = device
                    .CreateCommandAllocator(
                        windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_DIRECT,
                    )
                    .map_err(|error| format!("CreateCommandAllocator failed: {error}"))?;
                let list: ID3D12GraphicsCommandList = device
                    .CreateCommandList(
                        0,
                        windows::Win32::Graphics::Direct3D12::D3D12_COMMAND_LIST_TYPE_DIRECT,
                        &allocator,
                        None,
                    )
                    .map_err(|error| format!("CreateCommandList failed: {error}"))?;
                list.Close()
                    .map_err(|error| format!("Close(initial command list) failed: {error}"))?;
                CommandSlot {
                    allocator,
                    list,
                    fence_value: 0,
                    epoch: 0,
                }
            };
            slots.push(slot);
        }

        Ok(Self {
            root,
            pipelines: [premultiplied, straight],
            srv_heap,
            srv_gpu,
            srv_step: u64::from(step),
            srv_cpu,
            device: device.clone(),
            pages: TextureCache::new(TEST_SLOT + 1..DESCRIPTORS),
            unloads: 0,
            builtins,
            needs_upload: true,
            fence,
            fence_value: 0,
            drawn: 0,
            slots,
            #[cfg(feature = "dev-tools")]
            overlay: dev_tools::Pass::new(format),
        })
    }

    /// Record and execute one composite. Returns `Ok(false)` when every
    /// command slot is still in flight, so the caller draws nothing.
    pub(crate) fn draw(
        &mut self,
        queue: &windows::Win32::Graphics::Direct3D12::ID3D12CommandQueue,
        back_buffer: &ID3D12Resource,
        rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
        width: u32,
        height: u32,
        frame: &CompositeFrame,
    ) -> Result<bool, String> {
        let Some(completed) = self.completed() else {
            return Err("fence completed value is u64::MAX (D3D12 device removed)".to_owned());
        };
        // shortcut: the pictures of pages that are gone stay open until the next draw; the gate in
        // front of this would have to lock the state for a present with nothing to draw otherwise.
        if self.unloads != frame.unloads {
            self.unloads = frame.unloads;
            self.pages.clear();
        }
        self.pages.recycle(completed);
        // Before a slot is used again and forgets what it drew.
        for slot in &self.slots {
            if slot.fence_value != 0 && slot.fence_value <= completed {
                self.drawn = self.drawn.max(slot.epoch);
            }
        }
        let Some(slot_index) = self
            .slots
            .iter()
            .position(|slot| slot.fence_value == 0 || slot.fence_value <= completed)
        else {
            return Ok(false);
        };
        let mut slot = self.slots.swap_remove(slot_index);
        slot.epoch = frame.epoch;
        // SAFETY: the allocator's previous list has completed (selected by
        // fence value) and the list was closed after its previous execution.
        let recorded = unsafe {
            let result = (|| -> Result<(), windows::core::Error> {
                slot.allocator.Reset()?;
                slot.list.Reset(&slot.allocator, None)?;
                self.record(&slot.list, back_buffer, rtv, width, height, frame)?;
                slot.list.Close()
            })();
            if result.is_err() {
                let _ = slot.list.Close();
            }
            result
        };
        if let Err(error) = recorded {
            slot.fence_value = 0;
            self.slots.push(slot);
            return Err(format!("recording composite failed: {error}"));
        }
        let command_list: ID3D12CommandList = match slot.list.cast() {
            Ok(list) => list,
            Err(error) => {
                slot.fence_value = 0;
                self.slots.push(slot);
                return Err(format!("command list cast failed: {error}"));
            }
        };
        // SAFETY: the list is closed and recorded against a completed
        // allocator; the queue is the live queue recorded at swap-chain
        // creation.
        let signal = unsafe {
            queue.ExecuteCommandLists(&[Some(command_list)]);
            self.needs_upload = false;
            self.fence_value = self.fence_value.saturating_add(1);
            queue.Signal(&self.fence, self.fence_value)
        };
        if let Err(error) = signal {
            slot.fence_value = self.fence_value;
            self.slots.push(slot);
            return Err(format!("queue Signal failed: {error}"));
        }
        slot.fence_value = self.fence_value;
        self.slots.push(slot);
        Ok(true)
    }

    /// The place of the view of a page's picture, opened if it is not yet.
    fn open_page(&mut self, quad: &FrameQuad, handle: u32) -> Option<u32> {
        let (device, start, step) = (&self.device, self.srv_cpu.ptr, self.srv_step);
        // What the list that is being recorded signals.
        let fence = self.fence_value.saturating_add(1);
        self.pages
            .slot(quad.page, quad.paint.texture, fence, |slot| {
                let view = D3D12_CPU_DESCRIPTOR_HANDLE {
                    ptr: start + (u64::from(slot) * step) as usize,
                };
                texture::open(device, handle, view)
                    .inspect_err(|error| refused(device, error))
                    .ok()
            })
    }

    /// Lets every picture go; what a page shows is opened again by the next draw.
    pub(crate) fn drop_pictures(&mut self) {
        self.pages.clear();
    }

    /// The newest frame epoch whose list the GPU is known to have run.
    pub(crate) fn drawn_epoch(&self) -> u64 {
        self.drawn
    }

    /// The last fence value the GPU has reached. `None` once the device is removed: the fence
    /// then reads `u64::MAX`, which says nothing about who still reads.
    fn completed(&self) -> Option<u64> {
        // SAFETY: reading the completed fence value has no preconditions.
        let value = unsafe { self.fence.GetCompletedValue() };
        (value != u64::MAX).then_some(value)
    }

    /// Whether the GPU is done with everything this pipeline submitted. Never on a removed
    /// device, so such a pipeline is kept: a software adapter's threads may still read it, and
    /// the game ends with its device.
    fn is_idle(&self) -> bool {
        self.completed().is_some_and(|it| self.fence_value <= it)
    }

    /// Record the upload (once), the barriers and one quad per visible entry.
    ///
    /// # Safety
    /// `list` is open against this pipeline's allocator and all referenced
    /// resources are alive for the duration of the call and the execution.
    unsafe fn record(
        &mut self,
        list: &ID3D12GraphicsCommandList,
        back_buffer: &ID3D12Resource,
        rtv: D3D12_CPU_DESCRIPTOR_HANDLE,
        width: u32,
        height: u32,
        frame: &CompositeFrame,
    ) -> Result<(), windows::core::Error> {
        let to_render = transition_barrier(
            back_buffer,
            D3D12_RESOURCE_STATE_PRESENT,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
        );
        // SAFETY: the resource is alive and the barrier names its live state.
        unsafe { list.ResourceBarrier(&[to_render]) };

        if self.needs_upload {
            for builtin in &self.builtins {
                // SAFETY: the list is open and the pipeline keeps the textures.
                unsafe { builtin.upload(list) };
            }
        }

        let viewport = D3D12_VIEWPORT {
            TopLeftX: 0.0,
            TopLeftY: 0.0,
            Width: width as f32,
            Height: height as f32,
            MinDepth: 0.0,
            MaxDepth: 1.0,
        };
        // SAFETY: the list is open, the heap is shader-visible and live, and
        // the RTV handle points into the state's RTV heap.
        unsafe {
            list.SetDescriptorHeaps(&[Some(self.srv_heap.clone())]);
            list.SetGraphicsRootSignature(&self.root);
            list.RSSetViewports(&[viewport]);
            list.OMSetRenderTargets(1, Some(&rtv), false, None);
            list.IASetPrimitiveTopology(D3D_PRIMITIVE_TOPOLOGY_TRIANGLESTRIP);
        }

        for quad in frame.visible_quads() {
            // Handle 0 is the test picture.
            let slot = match quad.paint.handle {
                0 => Some(TEST_SLOT),
                handle => self.open_page(quad, handle),
            };
            if let Some(slot) = slot {
                let size = (width, height);
                // SAFETY: the list is set up above and the slot holds a texture.
                unsafe { self.quad(list, quad.dst, quad.src, quad.alpha, slot, size) };
            }
        }
        if let Some((x, y)) = frame.cursor {
            let dst = PixelRect::new(x, y, CURSOR_SIZE.0, CURSOR_SIZE.1);
            let all = UvRect::new(0.0, 0.0, 1.0, 1.0);
            // SAFETY: as above.
            unsafe {
                self.quad(
                    list,
                    dst,
                    all,
                    AlphaMode::Straight,
                    CURSOR_SLOT,
                    (width, height),
                );
            }
        }

        // Over the pages and the pointer, so that no page hides it.
        #[cfg(feature = "dev-tools")]
        // SAFETY: the target and the viewport are set, this list signals the next fence value, and
        // the pipeline keeps the overlay until it has run.
        unsafe {
            // 0 on a removed device: the overlay lets go of nothing.
            let fences = (
                self.completed().unwrap_or(0),
                self.fence_value.saturating_add(1),
            );
            self.overlay
                .record(&self.device, list, (width, height), fences);
        }

        let to_present = transition_barrier(
            back_buffer,
            D3D12_RESOURCE_STATE_RENDER_TARGET,
            D3D12_RESOURCE_STATE_PRESENT,
        );
        // SAFETY: the back buffer was transitioned to RENDER_TARGET above.
        unsafe { list.ResourceBarrier(&[to_present]) };
        Ok(())
    }

    /// One textured rectangle, cut off at the edges of the target.
    ///
    /// # Safety
    /// `list` is open with this pipeline's heap and root signature set, and `slot` holds a texture.
    unsafe fn quad(
        &self,
        list: &ID3D12GraphicsCommandList,
        dst: PixelRect,
        src: UvRect,
        alpha: AlphaMode,
        slot: u32,
        (width, height): (u32, u32),
    ) {
        let Some((left, top, right, bottom)) = clip_quad(dst, width, height) else {
            return;
        };
        let constants = quad_constants(dst, src, width, height);
        let scissor = RECT {
            left,
            top,
            right,
            bottom,
        };
        let texture = D3D12_GPU_DESCRIPTOR_HANDLE {
            ptr: self.srv_gpu.ptr + u64::from(slot) * self.srv_step,
        };
        // SAFETY: `constants` is eight f32 values matching the root constant layout, the descriptor
        // is in the heap that is set, and the scissor is inside the viewport.
        unsafe {
            list.SetPipelineState(&self.pipelines[super::composite::alpha_index(alpha)]);
            list.SetGraphicsRoot32BitConstants(0, 8, constants.as_ptr().cast::<c_void>(), 0);
            list.SetGraphicsRootDescriptorTable(1, texture);
            list.RSSetScissorRects(&[scissor]);
            list.DrawInstanced(4, 1, 0, 0);
        }
    }
}

/// Pipelines that the GPU may still read.
static PARKED: Mutex<Vec<QuadPipeline>> = Mutex::new(Vec::new());

#[cfg(test)]
pub(super) fn parked() -> usize {
    PARKED.lock().unwrap_or_else(PoisonError::into_inner).len()
}

/// Lets go of a pipeline without waiting: one that is still in use is kept until a later one is
/// let go of.
pub(crate) fn release(pipeline: QuadPipeline) {
    let mut parked = PARKED.lock().unwrap_or_else(PoisonError::into_inner);
    parked.push(pipeline);
    parked.retain(|it| !it.is_idle());
}

fn quad_constants(dst: PixelRect, src: UvRect, width: u32, height: u32) -> [f32; 8] {
    let width_f = width.max(1) as f32;
    let height_f = height.max(1) as f32;
    let left = dst.x as f32;
    let top = dst.y as f32;
    let right = dst.x.saturating_add_unsigned(dst.width) as f32;
    let bottom = dst.y.saturating_add_unsigned(dst.height) as f32;
    let x0 = (left / width_f) * 2.0 - 1.0;
    let x1 = (right / width_f) * 2.0 - 1.0;
    let y_top = 1.0 - (top / height_f) * 2.0;
    let y_bottom = 1.0 - (bottom / height_f) * 2.0;
    [
        x0,
        y_top,
        x1 - x0,
        y_top - y_bottom,
        src.u0,
        src.v0,
        src.u1,
        src.v1,
    ]
}

fn transition_barrier(
    resource: &ID3D12Resource,
    before: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
    after: windows::Win32::Graphics::Direct3D12::D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: the caller keeps `resource` alive across the barrier
                // call; `ManuallyDrop` prevents a spurious Release.
                pResource: ManuallyDrop::new(Some(unsafe { std::ptr::read(resource) })),
                Subresource: 0xffff_ffff,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

fn clip_quad(dst: PixelRect, width: u32, height: u32) -> Option<(i32, i32, i32, i32)> {
    let left = dst.x.max(0);
    let top = dst.y.max(0);
    let right = dst.x.saturating_add_unsigned(dst.width).min(width as i32);
    let bottom = dst.y.saturating_add_unsigned(dst.height).min(height as i32);
    (left < right && top < bottom).then_some((left, top, right, bottom))
}

#[cfg(test)]
mod tests {
    use super::{EMBEDDED_BMP, parse_bmp};
    use sixm_ui::{PixelRect, UvRect};

    #[test]
    fn embedded_overlay_bmp_decodes_to_a_rgba_texture() {
        let texture = parse_bmp(EMBEDDED_BMP).expect("embedded BMP parses");
        assert_eq!(texture.width, 64);
        assert_eq!(texture.height, 64);
        assert_eq!(texture.rgba.len(), 64 * 64 * 4);
        let top_left = &texture.rgba[0..4];
        assert!(top_left[0] > top_left[1], "border is red-dominant in RGBA");
    }

    #[test]
    fn bmp_rejects_malformed_input() {
        assert!(parse_bmp(b"").is_err());
        assert!(parse_bmp(b"BM not really a bmp").is_err());
        let mut truncated = EMBEDDED_BMP.to_vec();
        truncated.truncate(60);
        assert!(parse_bmp(&truncated).is_err());
        let mut wrong_bpp = EMBEDDED_BMP.to_vec();
        wrong_bpp[28] = 8;
        assert!(parse_bmp(&wrong_bpp).is_err());
    }

    #[test]
    fn top_down_bmp_rows_keep_their_orientation() {
        let mut bmp = EMBEDDED_BMP.to_vec();
        let height = i32::from_le_bytes([bmp[22], bmp[23], bmp[24], bmp[25]]);
        bmp[22..26].copy_from_slice(&(-height).to_le_bytes());
        let flipped = parse_bmp(&bmp).expect("top-down BMP parses");
        let normal = parse_bmp(EMBEDDED_BMP).expect("bottom-up BMP parses");
        assert_eq!(flipped.width, normal.width);
        assert_eq!(flipped.rgba.len(), normal.rgba.len());
        let row = normal.width as usize * 4;
        assert_eq!(
            &flipped.rgba[..row],
            &normal.rgba[row * (normal.height as usize - 1)..]
        );
    }

    #[test]
    fn quad_clipping_keeps_only_visible_pixels() {
        let dst = PixelRect::new(-10, 20, 40, 30);
        assert_eq!(super::clip_quad(dst, 100, 100), Some((0, 20, 30, 50)));
        assert_eq!(
            super::clip_quad(PixelRect::new(200, 0, 10, 10), 100, 100),
            None
        );
    }

    #[test]
    fn quad_constants_use_unclipped_rect_so_scissor_crops() {
        let dst = PixelRect::new(-10, 20, 40, 30);
        let constants = super::quad_constants(dst, UvRect::new(0.0, 0.0, 1.0, 1.0), 100, 100);
        let close = |actual: f32, expected: f32| (actual - expected).abs() < 1e-5;
        assert!(close(constants[0], -1.2), "x0 = {}", constants[0]);
        assert!(close(constants[1], 0.6), "y_top = {}", constants[1]);
        assert!(close(constants[2], 0.8), "width = {}", constants[2]);
        assert!(close(constants[3], 0.6), "height = {}", constants[3]);
        assert_eq!(&constants[4..], &[0.0, 0.0, 1.0, 1.0]);
    }

    #[test]
    fn the_cursor_is_a_whole_picture() {
        let cursor = super::cursor_data();
        let (width, height) = super::CURSOR_SIZE;
        assert_eq!(cursor.rgba.len(), (width * height * 4) as usize);
        assert!(super::CURSOR.iter().all(|row| row.len() <= width as usize));
        // The tip is at the place of the pointer.
        assert_eq!(&cursor.rgba[..4], &[0, 0, 0, 255]);
    }
}
