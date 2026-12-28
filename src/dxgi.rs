//! Zero-dependency DXGI Desktop Duplication capturer (Windows 8+).
//! Uses exact COM vtable indices from d3d11.h / dxgi.h / dxgi1_2.h.
//! Automatically falls back to GDI on failure (lock screen, UAC, RDP, driver reset)
//! and retries DXGI after a short cooldown.

use std::ffi::c_void;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

#[repr(C)]
#[derive(Clone, Copy)]
struct Guid {
    data1: u32,
    data2: u16,
    data3: u16,
    data4: [u8; 8],
}

const IID_IDXGIDEVICE: Guid = Guid {
    data1: 0x54ec77fa,
    data2: 0x1377,
    data3: 0x44e6,
    data4: [0x8c, 0x32, 0x88, 0xfd, 0x5f, 0x44, 0xc8, 0x4c],
};

const IID_IDXGI_OUTPUT1: Guid = Guid {
    data1: 0x00cddea8,
    data2: 0x939b,
    data3: 0x4b83,
    data4: [0xa3, 0x40, 0xa6, 0x85, 0x22, 0x66, 0x66, 0xcc],
};

const IID_ID3D11_TEXTURE2D: Guid = Guid {
    data1: 0x6f15aaf2,
    data2: 0xd208,
    data3: 0x4e89,
    data4: [0x9a, 0xb4, 0x48, 0x95, 0x35, 0xd3, 0x4f, 0x9c],
};

const D3D_DRIVER_TYPE_HARDWARE: i32 = 1;
const D3D11_SDK_VERSION: u32 = 7;
const D3D11_CREATE_DEVICE_BGRA_SUPPORT: u32 = 0x20;
const D3D11_USAGE_STAGING: u32 = 3;
const D3D11_CPU_ACCESS_READ: u32 = 0x20000;
const D3D11_MAP_READ: u32 = 1;

const DXGI_ERROR_WAIT_TIMEOUT: i32 = 0x887A_0027_u32 as i32;
const DXGI_ERROR_ACCESS_LOST: i32 = 0x887A_0026_u32 as i32;
const DXGI_ERROR_DEVICE_REMOVED: i32 = 0x887A_0005_u32 as i32;
const DXGI_ERROR_DEVICE_RESET: i32 = 0x887A_0007_u32 as i32;

const RETRY_COOLDOWN: Duration = Duration::from_secs(2);

#[repr(C)]
struct D3d11Texture2dDesc {
    width: u32,
    height: u32,
    mip_levels: u32,
    array_size: u32,
    format: u32,
    sample_count: u32,
    sample_quality: u32,
    usage: u32,
    bind_flags: u32,
    cpu_access_flags: u32,
    misc_flags: u32,
}

#[repr(C)]
struct D3d11MappedSubresource {
    p_data: *mut u8,
    row_pitch: u32,
    depth_pitch: u32,
}

#[repr(C)]
struct DxgiOutduplFrameInfo {
    last_present_time: i64,
    last_mouse_update_time: i64,
    accumulated_frames: u32,
    rects_coalesced: i32,
    protected_content_masked_out: i32,
    pointer_x: i32,
    pointer_y: i32,
    pointer_visible: i32,
    total_metadata_buffer_size: u32,
    pointer_shape_buffer_size: u32,
}

type D3d11CreateDeviceFn = unsafe extern "system" fn(
    p_adapter: *mut c_void,
    driver_type: i32,
    software: *mut c_void,
    flags: u32,
    p_feature_levels: *const u32,
    feature_levels: u32,
    sdk_version: u32,
    pp_device: *mut *mut c_void,
    p_feature_level: *mut u32,
    pp_immediate_context: *mut *mut c_void,
) -> i32;

fn load_d3d11_create_device() -> Option<D3d11CreateDeviceFn> {
    use windows_sys::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let dll = crate::win32::wide("d3d11.dll");
        let h = LoadLibraryW(dll.as_ptr());
        if h.is_null() {
            return None;
        }
        let fp = GetProcAddress(h, b"D3D11CreateDevice\0".as_ptr())?;
        Some(std::mem::transmute(fp))
    }
}

#[inline]
unsafe fn vtbl(obj: *mut c_void) -> *const *const c_void {
    *(obj as *const *const *const c_void)
}

#[inline]
unsafe fn com_release(obj: *mut c_void) {
    if !obj.is_null() {
        let f: unsafe extern "system" fn(*mut c_void) -> u32 =
            std::mem::transmute(*vtbl(obj).add(2));
        f(obj);
    }
}

#[inline]
unsafe fn com_qi(obj: *mut c_void, iid: &Guid, ppv: *mut *mut c_void) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void, *const Guid, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vtbl(obj).add(0));
    f(obj, iid, ppv)
}

#[inline]
unsafe fn dxgi_device_get_adapter(dev: *mut c_void, pp_adapter: *mut *mut c_void) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vtbl(dev).add(7));
    f(dev, pp_adapter)
}

#[inline]
unsafe fn dxgi_adapter_enum_outputs(
    adapter: *mut c_void,
    index: u32,
    pp_output: *mut *mut c_void,
) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void, u32, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vtbl(adapter).add(7));
    f(adapter, index, pp_output)
}

#[inline]
unsafe fn dxgi_output1_duplicate_output(
    out1: *mut c_void,
    device: *mut c_void,
    pp_dupl: *mut *mut c_void,
) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut *mut c_void) -> i32 =
        std::mem::transmute(*vtbl(out1).add(22));
    f(out1, device, pp_dupl)
}

#[inline]
unsafe fn dupl_acquire_next_frame(
    dupl: *mut c_void,
    timeout_ms: u32,
    info: *mut DxgiOutduplFrameInfo,
    pp_resource: *mut *mut c_void,
) -> i32 {
    let f: unsafe extern "system" fn(
        *mut c_void,
        u32,
        *mut DxgiOutduplFrameInfo,
        *mut *mut c_void,
    ) -> i32 = std::mem::transmute(*vtbl(dupl).add(8));
    f(dupl, timeout_ms, info, pp_resource)
}

#[inline]
unsafe fn dupl_release_frame(dupl: *mut c_void) -> i32 {
    let f: unsafe extern "system" fn(*mut c_void) -> i32 =
        std::mem::transmute(*vtbl(dupl).add(14));
    f(dupl)
}

#[inline]
unsafe fn d3d_tex2d_get_desc(tex: *mut c_void, desc: *mut D3d11Texture2dDesc) {
    let f: unsafe extern "system" fn(*mut c_void, *mut D3d11Texture2dDesc) =
        std::mem::transmute(*vtbl(tex).add(10));
    f(tex, desc);
}

#[inline]
unsafe fn d3d_device_create_texture2d(
    dev: *mut c_void,
    desc: *const D3d11Texture2dDesc,
    init: *const c_void,
    pp_tex: *mut *mut c_void,
) -> i32 {
    let f: unsafe extern "system" fn(
        *mut c_void,
        *const D3d11Texture2dDesc,
        *const c_void,
        *mut *mut c_void,
    ) -> i32 = std::mem::transmute(*vtbl(dev).add(5));
    f(dev, desc, init, pp_tex)
}

#[inline]
unsafe fn d3d_ctx_copy_resource(ctx: *mut c_void, dst: *mut c_void, src: *mut c_void) {
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, *mut c_void) =
        std::mem::transmute(*vtbl(ctx).add(47));
    f(ctx, dst, src);
}

#[inline]
unsafe fn d3d_ctx_map(
    ctx: *mut c_void,
    res: *mut c_void,
    sub: u32,
    map_type: u32,
    map_flags: u32,
    mapped: *mut D3d11MappedSubresource,
) -> i32 {
    let f: unsafe extern "system" fn(
        *mut c_void,
        *mut c_void,
        u32,
        u32,
        u32,
        *mut D3d11MappedSubresource,
    ) -> i32 = std::mem::transmute(*vtbl(ctx).add(14));
    f(ctx, res, sub, map_type, map_flags, mapped)
}

#[inline]
unsafe fn d3d_ctx_unmap(ctx: *mut c_void, res: *mut c_void, sub: u32) {
    let f: unsafe extern "system" fn(*mut c_void, *mut c_void, u32) =
        std::mem::transmute(*vtbl(ctx).add(15));
    f(ctx, res, sub);
}

pub enum AcquireResult {
    /// A brand new desktop frame was copied into the internal BGRA buffer.
    NewFrame,
    /// No new desktop pixels changed during timeout; cached BGRA buffer is still current.
    NoChange,
    /// DXGI failed or is unavailable; caller should fall back to GDI for this frame.
    Failed,
}

struct DxgiInner {
    device: *mut c_void,
    context: *mut c_void,
    dupl: *mut c_void,
    staging: *mut c_void,
    width: u32,
    height: u32,
    cached_bgra: Vec<u8>,
    rgb_buf: Vec<u8>,
    jpeg_buf: Vec<u8>,
    retry_after: Option<Instant>,
    forced_fail: bool,
}

unsafe impl Send for DxgiInner {}

impl DxgiInner {
    fn new() -> Self {
        let forced_fail = std::env::var("MUSE_FORCE_DXGI_FAIL")
            .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
            .unwrap_or(false);
        Self {
            device: std::ptr::null_mut(),
            context: std::ptr::null_mut(),
            dupl: std::ptr::null_mut(),
            staging: std::ptr::null_mut(),
            width: 0,
            height: 0,
            cached_bgra: Vec::new(),
            rgb_buf: Vec::new(),
            jpeg_buf: Vec::new(),
            retry_after: None,
            forced_fail,
        }
    }

    fn release_all(&mut self) {
        unsafe {
            com_release(self.staging);
            com_release(self.dupl);
            com_release(self.context);
            com_release(self.device);
        }
        self.staging = std::ptr::null_mut();
        self.dupl = std::ptr::null_mut();
        self.context = std::ptr::null_mut();
        self.device = std::ptr::null_mut();
        self.width = 0;
        self.height = 0;
    }

    fn ensure_init(&mut self) -> Result<(), i32> {
        if self.forced_fail {
            return Err(-1);
        }
        if !self.dupl.is_null() && !self.device.is_null() && !self.context.is_null() {
            return Ok(());
        }
        if let Some(until) = self.retry_after {
            if Instant::now() < until {
                return Err(-2);
            }
        }
        self.release_all();

        unsafe {
            let create_dev = match load_d3d11_create_device() {
                Some(f) => f,
                None => {
                    self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                    return Err(-3);
                }
            };
            let mut device: *mut c_void = std::ptr::null_mut();
            let mut context: *mut c_void = std::ptr::null_mut();
            let mut feat_lvl: u32 = 0;
            let hr = create_dev(
                std::ptr::null_mut(),
                D3D_DRIVER_TYPE_HARDWARE,
                std::ptr::null_mut(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                std::ptr::null(),
                0,
                D3D11_SDK_VERSION,
                &mut device,
                &mut feat_lvl,
                &mut context,
            );
            if hr < 0 || device.is_null() || context.is_null() {
                com_release(context);
                com_release(device);
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return Err(hr);
            }

            let mut dxgi_dev: *mut c_void = std::ptr::null_mut();
            let hr = com_qi(device, &IID_IDXGIDEVICE, &mut dxgi_dev);
            if hr < 0 || dxgi_dev.is_null() {
                com_release(context);
                com_release(device);
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return Err(hr);
            }

            let mut adapter: *mut c_void = std::ptr::null_mut();
            let hr = dxgi_device_get_adapter(dxgi_dev, &mut adapter);
            com_release(dxgi_dev);
            if hr < 0 || adapter.is_null() {
                com_release(context);
                com_release(device);
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return Err(hr);
            }

            let mut output: *mut c_void = std::ptr::null_mut();
            let hr = dxgi_adapter_enum_outputs(adapter, 0, &mut output);
            com_release(adapter);
            if hr < 0 || output.is_null() {
                com_release(context);
                com_release(device);
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return Err(hr);
            }

            let mut output1: *mut c_void = std::ptr::null_mut();
            let hr = com_qi(output, &IID_IDXGI_OUTPUT1, &mut output1);
            com_release(output);
            if hr < 0 || output1.is_null() {
                com_release(context);
                com_release(device);
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return Err(hr);
            }

            let mut dupl: *mut c_void = std::ptr::null_mut();
            let hr = dxgi_output1_duplicate_output(output1, device, &mut dupl);
            com_release(output1);
            if hr < 0 || dupl.is_null() {
                com_release(context);
                com_release(device);
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return Err(hr);
            }

            self.device = device;
            self.context = context;
            self.dupl = dupl;
            self.retry_after = None;
            Ok(())
        }
    }

    fn ensure_staging(&mut self, w: u32, h: u32, fmt: u32) -> Result<(), i32> {
        if !self.staging.is_null() && self.width == w && self.height == h {
            return Ok(());
        }
        unsafe {
            com_release(self.staging);
            self.staging = std::ptr::null_mut();
            let desc = D3d11Texture2dDesc {
                width: w,
                height: h,
                mip_levels: 1,
                array_size: 1,
                format: fmt,
                sample_count: 1,
                sample_quality: 0,
                usage: D3D11_USAGE_STAGING,
                bind_flags: 0,
                cpu_access_flags: D3D11_CPU_ACCESS_READ,
                misc_flags: 0,
            };
            let mut staging: *mut c_void = std::ptr::null_mut();
            let hr = d3d_device_create_texture2d(self.device, &desc, std::ptr::null(), &mut staging);
            if hr < 0 || staging.is_null() {
                return Err(hr);
            }
            self.staging = staging;
            self.width = w;
            self.height = h;
            let needed = (w as usize) * (h as usize) * 4;
            if self.cached_bgra.len() != needed {
                self.cached_bgra.resize(needed, 0);
            }
            Ok(())
        }
    }

    fn acquire(&mut self, timeout_ms: u32) -> AcquireResult {
        if self.ensure_init().is_err() {
            return AcquireResult::Failed;
        }
        unsafe {
            let mut info = DxgiOutduplFrameInfo {
                last_present_time: 0,
                last_mouse_update_time: 0,
                accumulated_frames: 0,
                rects_coalesced: 0,
                protected_content_masked_out: 0,
                pointer_x: 0,
                pointer_y: 0,
                pointer_visible: 0,
                total_metadata_buffer_size: 0,
                pointer_shape_buffer_size: 0,
            };
            let mut resource: *mut c_void = std::ptr::null_mut();
            let hr = dupl_acquire_next_frame(self.dupl, timeout_ms, &mut info, &mut resource);
            if hr == DXGI_ERROR_WAIT_TIMEOUT {
                return if !self.cached_bgra.is_empty() && self.width > 0 && self.height > 0 {
                    AcquireResult::NoChange
                } else {
                    AcquireResult::Failed
                };
            }
            if hr < 0 || resource.is_null() {
                com_release(resource);
                if hr == DXGI_ERROR_ACCESS_LOST
                    || hr == DXGI_ERROR_DEVICE_REMOVED
                    || hr == DXGI_ERROR_DEVICE_RESET
                {
                    self.release_all();
                    self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                } else {
                    self.release_all();
                    self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                }
                return AcquireResult::Failed;
            }

            // Skip cursor-only updates when we already have a cached desktop image.
            if info.last_present_time == 0
                && info.accumulated_frames == 0
                && !self.cached_bgra.is_empty()
                && self.width > 0
                && self.height > 0
            {
                com_release(resource);
                let _ = dupl_release_frame(self.dupl);
                return AcquireResult::NoChange;
            }

            let mut tex2d: *mut c_void = std::ptr::null_mut();
            let qi_hr = com_qi(resource, &IID_ID3D11_TEXTURE2D, &mut tex2d);
            com_release(resource);
            if qi_hr < 0 || tex2d.is_null() {
                let _ = dupl_release_frame(self.dupl);
                return AcquireResult::Failed;
            }

            let mut desc = D3d11Texture2dDesc {
                width: 0,
                height: 0,
                mip_levels: 0,
                array_size: 0,
                format: 0,
                sample_count: 0,
                sample_quality: 0,
                usage: 0,
                bind_flags: 0,
                cpu_access_flags: 0,
                misc_flags: 0,
            };
            d3d_tex2d_get_desc(tex2d, &mut desc);

            if self.ensure_staging(desc.width, desc.height, desc.format).is_err() {
                com_release(tex2d);
                let _ = dupl_release_frame(self.dupl);
                self.release_all();
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return AcquireResult::Failed;
            }

            d3d_ctx_copy_resource(self.context, self.staging, tex2d);
            com_release(tex2d);
            let _ = dupl_release_frame(self.dupl);

            let mut mapped = D3d11MappedSubresource {
                p_data: std::ptr::null_mut(),
                row_pitch: 0,
                depth_pitch: 0,
            };
            let map_hr = d3d_ctx_map(self.context, self.staging, 0, D3D11_MAP_READ, 0, &mut mapped);
            if map_hr < 0 || mapped.p_data.is_null() {
                self.release_all();
                self.retry_after = Some(Instant::now() + RETRY_COOLDOWN);
                return AcquireResult::Failed;
            }

            let w = desc.width as usize;
            let h = desc.height as usize;
            let row_bytes = w * 4;
            let pitch = mapped.row_pitch as usize;
            if pitch == row_bytes {
                std::ptr::copy_nonoverlapping(
                    mapped.p_data,
                    self.cached_bgra.as_mut_ptr(),
                    row_bytes * h,
                );
            } else {
                for y in 0..h {
                    std::ptr::copy_nonoverlapping(
                        mapped.p_data.add(y * pitch),
                        self.cached_bgra.as_mut_ptr().add(y * row_bytes),
                        row_bytes,
                    );
                }
            }
            d3d_ctx_unmap(self.context, self.staging, 0);
            AcquireResult::NewFrame
        }
    }
}

impl Drop for DxgiInner {
    fn drop(&mut self) {
        self.release_all();
    }
}

fn state() -> &'static Mutex<DxgiInner> {
    static DXGI: OnceLock<Mutex<DxgiInner>> = OnceLock::new();
    DXGI.get_or_init(|| Mutex::new(DxgiInner::new()))
}

/// Crop + high-quality area/bilinear resize directly from full-res BGRA into caller's reusable `rgb` Vec.
/// Includes exact 2:1 (e.g. 1920x1080 -> 960x540) and 3:2 (e.g. 1920x1080 -> 1280x720) zero-division fast paths.
pub fn resize_bgra_to_rgb_into(
    src: &[u8],
    sw: u32,
    sh: u32,
    sx: u32,
    sy: u32,
    crop_w: u32,
    crop_h: u32,
    tw: u32,
    th: u32,
    rgb: &mut Vec<u8>,
) {
    let sw_u = sw as usize;
    let cw = crop_w.max(1) as usize;
    let ch = crop_h.max(1) as usize;
    let sx0 = sx.min(sw.saturating_sub(1)) as usize;
    let sy0 = sy.min(sh.saturating_sub(1)) as usize;
    let tw_u = tw.max(1) as usize;
    let th_u = th.max(1) as usize;
    let needed = tw_u * th_u * 3;
    if rgb.len() != needed {
        rgb.resize(needed, 0);
    }

    if sx0 == 0 && sy0 == 0 && cw == sw_u && ch == sh as usize && tw_u == cw && th_u == ch {
        for (dst, px) in rgb.chunks_exact_mut(3).zip(src.chunks_exact(4)) {
            dst[0] = px[2];
            dst[1] = px[1];
            dst[2] = px[0];
        }
        return;
    }

    // Ultra-fast exact 2:1 integer box-filter fast path (e.g. 1920x1080 -> 960x540)
    // Averages each 2x2 source block into 1 RGB pixel with exact >> 2 shift (zero divisions, crisp text!).
    if sx0 == 0
        && sy0 == 0
        && cw == sw_u
        && ch == sh as usize
        && cw == tw_u * 2
        && ch == th_u * 2
    {
        let s_stride = sw_u * 4;
        let d_stride = tw_u * 3;
        for dy in 0..th_u {
            let sy = dy * 2;
            let r0 = &src[sy * s_stride..(sy + 1) * s_stride];
            let r1 = &src[(sy + 1) * s_stride..(sy + 2) * s_stride];
            let out_row = &mut rgb[dy * d_stride..(dy + 1) * d_stride];
            for dx in 0..tw_u {
                let s0 = dx * 8; // 2 pixels * 4 bytes
                let d0 = dx * 3;
                let b = (r0[s0] as u32 + r0[s0 + 4] as u32 + r1[s0] as u32 + r1[s0 + 4] as u32 + 2) >> 2;
                let g = (r0[s0 + 1] as u32 + r0[s0 + 5] as u32 + r1[s0 + 1] as u32 + r1[s0 + 5] as u32 + 2) >> 2;
                let r = (r0[s0 + 2] as u32 + r0[s0 + 6] as u32 + r1[s0 + 2] as u32 + r1[s0 + 6] as u32 + 2) >> 2;
                out_row[d0] = r as u8;
                out_row[d0 + 1] = g as u8;
                out_row[d0 + 2] = b as u8;
            }
        }
        return;
    }

    // Ultra-fast exact 3:2 integer area-average fast path (e.g. 1920x1080 -> 1280x720, 2560x1440 -> 1706x960)
    // Maps each 3x3 source block into 2x2 dest pixels with exact weights [2,1] / [1,2] and zero divisions!
    if sx0 == 0
        && sy0 == 0
        && cw == sw_u
        && ch == sh as usize
        && cw * 2 == tw_u * 3
        && ch * 2 == th_u * 3
    {
        let s_stride = sw_u * 4;
        let d_stride = tw_u * 3;
        let blocks_y = ch / 3;
        let blocks_x = cw / 3;
        for by in 0..blocks_y {
            let sy = by * 3;
            let r0 = &src[sy * s_stride..(sy + 1) * s_stride];
            let r1 = &src[(sy + 1) * s_stride..(sy + 2) * s_stride];
            let r2 = &src[(sy + 2) * s_stride..(sy + 3) * s_stride];
            let dy = by * 2;
            let (out0, out1) = rgb[dy * d_stride..(dy + 2) * d_stride].split_at_mut(d_stride);
            for bx in 0..blocks_x {
                let s0 = bx * 12; // 3 pixels * 4 bytes
                let d0 = bx * 6; // 2 pixels * 3 bytes
                for c in 0..3 {
                    let sc = 2 - c; // BGRA -> RGB
                    let p00 = r0[s0 + sc] as u32;
                    let p01 = r0[s0 + 4 + sc] as u32;
                    let p02 = r0[s0 + 8 + sc] as u32;
                    let p10 = r1[s0 + sc] as u32;
                    let p11 = r1[s0 + 4 + sc] as u32;
                    let p12 = r1[s0 + 8 + sc] as u32;
                    let p20 = r2[s0 + sc] as u32;
                    let p21 = r2[s0 + 4 + sc] as u32;
                    let p22 = r2[s0 + 8 + sc] as u32;
                    out0[d0 + c] = ((p00 * 4 + p01 * 2 + p10 * 2 + p11 + 4) / 9) as u8;
                    out0[d0 + 3 + c] = ((p01 * 2 + p02 * 4 + p11 + p12 * 2 + 4) / 9) as u8;
                    out1[d0 + c] = ((p10 * 2 + p11 + p20 * 4 + p21 * 2 + 4) / 9) as u8;
                    out1[d0 + 3 + c] = ((p11 + p12 * 2 + p21 * 2 + p22 * 4 + 4) / 9) as u8;
                }
            }
        }
        return;
    }

    let x_ratio = cw as f32 / tw_u as f32;
    let y_ratio = ch as f32 / th_u as f32;

    if x_ratio >= 1.0 && y_ratio >= 1.0 {
        // Fast integer box/weighted-edge downsample (crisp small text, never drops thin stems!)
        let x_edges: Vec<(usize, usize, u32, u32)> = (0..tw_u)
            .map(|dx| {
                let fx0 = sx0 as f32 + dx as f32 * x_ratio;
                let fx1 = (fx0 + x_ratio).min(sw_u as f32);
                let ix0 = (fx0 as usize).min(sw_u - 1);
                let ix1 = ((fx1 - 1e-4) as usize).clamp(ix0, sw_u - 1);
                let w_left = (((ix0 + 1) as f32 - fx0).clamp(0.0, x_ratio) / x_ratio * 256.0) as u32;
                let w_right = if ix1 > ix0 {
                    ((fx1 - ix1 as f32).clamp(0.0, x_ratio) / x_ratio * 256.0) as u32
                } else {
                    0
                };
                (ix0, ix1, w_left, w_right)
            })
            .collect();

        let max_y = sh as usize - 1;
        for dy in 0..th_u {
            let fy0 = sy0 as f32 + dy as f32 * y_ratio;
            let fy1 = (fy0 + y_ratio).min(sh as f32);
            let iy0 = (fy0 as usize).min(max_y);
            let iy1 = ((fy1 - 1e-4) as usize).clamp(iy0, max_y);
            let row_out = &mut rgb[dy * tw_u * 3..(dy + 1) * tw_u * 3];

            for (dx, &(ix0, ix1, wl, wr)) in x_edges.iter().enumerate() {
                let mut r_acc: u32 = 0;
                let mut g_acc: u32 = 0;
                let mut b_acc: u32 = 0;
                let mut w_tot: u32 = 0;
                for iy in iy0..=iy1 {
                    let wy = if iy0 == iy1 {
                        256
                    } else if iy == iy0 {
                        (((iy0 + 1) as f32 - fy0).clamp(0.0, y_ratio) / y_ratio * 256.0) as u32
                    } else if iy == iy1 {
                        ((fy1 - iy1 as f32).clamp(0.0, y_ratio) / y_ratio * 256.0) as u32
                    } else {
                        (256.0 / y_ratio) as u32
                    };
                    let row = &src[iy * sw_u * 4..];
                    if ix0 == ix1 {
                        let o = ix0 * 4;
                        let w = wy * 256;
                        b_acc += row[o] as u32 * w;
                        g_acc += row[o + 1] as u32 * w;
                        r_acc += row[o + 2] as u32 * w;
                        w_tot += w;
                    } else {
                        let o0 = ix0 * 4;
                        let w0 = (wy * wl) >> 8;
                        b_acc += row[o0] as u32 * w0;
                        g_acc += row[o0 + 1] as u32 * w0;
                        r_acc += row[o0 + 2] as u32 * w0;
                        w_tot += w0;
                        let mid_w = (wy * ((256.0 / x_ratio) as u32)) >> 8;
                        for ix in (ix0 + 1)..ix1 {
                            let om = ix * 4;
                            b_acc += row[om] as u32 * mid_w;
                            g_acc += row[om + 1] as u32 * mid_w;
                            r_acc += row[om + 2] as u32 * mid_w;
                            w_tot += mid_w;
                        }
                        let o1 = ix1 * 4;
                        let w1 = (wy * wr) >> 8;
                        b_acc += row[o1] as u32 * w1;
                        g_acc += row[o1 + 1] as u32 * w1;
                        r_acc += row[o1 + 2] as u32 * w1;
                        w_tot += w1;
                    }
                }
                if w_tot == 0 {
                    w_tot = 1;
                }
                let out_i = dx * 3;
                row_out[out_i] = (r_acc / w_tot).min(255) as u8;
                row_out[out_i + 1] = (g_acc / w_tot).min(255) as u8;
                row_out[out_i + 2] = (b_acc / w_tot).min(255) as u8;
            }
        }
        return;
    }

    // Bilinear interpolation (for upscaled zoomed regions or mixed ratios)
    let max_x = (sw_u - 1) as i32;
    let max_y = (sh as usize - 1) as i32;
    for dy in 0..th_u {
        let sy_f = sy0 as f32 + (dy as f32 + 0.5) * y_ratio - 0.5;
        let y0 = (sy_f.floor() as i32).clamp(0, max_y) as usize;
        let y1 = (y0 + 1).min(sh as usize - 1);
        let fy = (sy_f - y0 as f32).clamp(0.0, 1.0);
        let iy = (fy * 256.0) as u32;
        let wy0 = 256 - iy;
        let row0 = &src[y0 * sw_u * 4..];
        let row1 = &src[y1 * sw_u * 4..];
        let row_out = &mut rgb[dy * tw_u * 3..(dy + 1) * tw_u * 3];

        for dx in 0..tw_u {
            let sx_f = sx0 as f32 + (dx as f32 + 0.5) * x_ratio - 0.5;
            let x0 = (sx_f.floor() as i32).clamp(0, max_x) as usize;
            let x1 = (x0 + 1).min(sw_u - 1);
            let fx = (sx_f - x0 as f32).clamp(0.0, 1.0);
            let ix = (fx * 256.0) as u32;
            let wx0 = 256 - ix;
            let w00 = wx0 * wy0;
            let w10 = ix * wy0;
            let w01 = wx0 * iy;
            let w11 = ix * iy;
            let p00 = x0 * 4;
            let p10 = x1 * 4;
            let o = dx * 3;
            for c in 0..3 {
                let src_c = 2 - c; // BGRA -> RGB
                let v = row0[p00 + src_c] as u32 * w00
                    + row0[p10 + src_c] as u32 * w10
                    + row1[p00 + src_c] as u32 * w01
                    + row1[p10 + src_c] as u32 * w11;
                row_out[o + c] = (v >> 16) as u8;
            }
        }
    }
}

pub enum StreamTick {
    /// New JPEG-encoded frame ready to publish.
    Frame {
        jpeg: Vec<u8>,
        width: u32,
        height: u32,
        path: &'static str,
    },
    /// Screen unchanged during wait window — skip resize+encode completely!
    Unchanged,
    /// DXGI unavailable/failed; caller should use GDI fallback for this tick.
    Fallback,
}

/// Captures a fresh frame on demand (for `screen.screenshot`, `screen.frame_region`, `returnFrame`).
/// Reuses `rgb_buf` and `jpeg_buf` inside `DxgiInner` across frames (no per-frame scratch alloc!).
/// Returns `Ok((jpeg, w, h, "dxgi"))` on success, or `Err(())` when caller should fall back to GDI.
pub fn capture_jpeg(
    max_width: u32,
    quality: u8,
    region: Option<(f64, f64, f64, f64)>,
) -> Result<(Vec<u8>, u32, u32, &'static str), ()> {
    let mut guard = state().lock().map_err(|_| ())?;
    match guard.acquire(25) {
        AcquireResult::NewFrame | AcquireResult::NoChange => {
            let sw = guard.width;
            let sh = guard.height;
            if sw == 0 || sh == 0 || guard.cached_bgra.is_empty() {
                return Err(());
            }
            let (sx, sy, cw, ch, tw, th) = if let Some((rx, ry, rw, rh)) = region {
                let sx = ((rx * sw as f64) as u32).min(sw.saturating_sub(1));
                let sy = ((ry * sh as f64) as u32).min(sh.saturating_sub(1));
                let cw = ((rw * sw as f64) as u32).clamp(8, sw - sx);
                let ch = ((rh * sh as f64) as u32).clamp(8, sh - sy);
                let tw = max_width.min(cw * 2).max(160);
                let th = ((ch as f64 * tw as f64 / cw as f64) as u32).max(1);
                (sx, sy, cw, ch, tw, th)
            } else {
                let tw = sw.min(max_width.max(160));
                let th = ((sh as f64 * tw as f64 / sw as f64) as u32).max(1);
                (0, 0, sw, sh, tw, th)
            };
            let DxgiInner {
                ref cached_bgra,
                ref mut rgb_buf,
                ref mut jpeg_buf,
                ..
            } = *guard;
            resize_bgra_to_rgb_into(cached_bgra, sw, sh, sx, sy, cw, ch, tw, th, rgb_buf);
            jpeg_buf.clear();
            let q = quality.clamp(20, 92);
            let encoder = jpeg_encoder::Encoder::new(&mut *jpeg_buf, q);
            encoder
                .encode(rgb_buf, tw as u16, th as u16, jpeg_encoder::ColorType::Rgb)
                .map_err(|_| ())?;
            Ok((jpeg_buf.clone(), tw, th, "dxgi"))
        }
        AcquireResult::Failed => Err(()),
    }
}

/// Efficient event-driven tick for the background screen-sharing thread.
/// Reuses `rgb_buf` and `jpeg_buf` across frames; returns `Unchanged` with zero resize/encode when idle.
pub fn capture_stream_tick(
    max_width: u32,
    quality: u8,
    timeout_ms: u32,
    force_encode: bool,
) -> StreamTick {
    let mut guard = match state().lock() {
        Ok(g) => g,
        Err(_) => return StreamTick::Fallback,
    };
    let res = guard.acquire(timeout_ms);
    match res {
        AcquireResult::NoChange if !force_encode => StreamTick::Unchanged,
        AcquireResult::NewFrame | AcquireResult::NoChange => {
            let sw = guard.width;
            let sh = guard.height;
            if sw == 0 || sh == 0 || guard.cached_bgra.is_empty() {
                return StreamTick::Fallback;
            }
            let tw = sw.min(max_width.max(160));
            let th = ((sh as f64 * tw as f64 / sw as f64) as u32).max(1);
            let DxgiInner {
                ref cached_bgra,
                ref mut rgb_buf,
                ref mut jpeg_buf,
                ..
            } = *guard;
            resize_bgra_to_rgb_into(cached_bgra, sw, sh, 0, 0, sw, sh, tw, th, rgb_buf);
            jpeg_buf.clear();
            let q = quality.clamp(20, 92);
            let encoder = jpeg_encoder::Encoder::new(&mut *jpeg_buf, q);
            match encoder.encode(rgb_buf, tw as u16, th as u16, jpeg_encoder::ColorType::Rgb) {
                Ok(()) => StreamTick::Frame {
                    jpeg: jpeg_buf.clone(),
                    width: tw,
                    height: th,
                    path: "dxgi",
                },
                Err(_) => StreamTick::Fallback,
            }
        }
        AcquireResult::Failed => StreamTick::Fallback,
    }
}

/// Resets DXGI duplication & cached buffer (e.g. when sharing stops/pauses).
pub fn reset() {
    if let Ok(mut guard) = state().lock() {
        guard.release_all();
        guard.cached_bgra.clear();
        guard.rgb_buf.clear();
        guard.jpeg_buf.clear();
        guard.retry_after = None;
    }
}
