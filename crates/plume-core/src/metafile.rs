//! Windows 原生 GDI+ 矢量图元（WMF / EMF）光栅化为 PNG 辅助模块（零外部 Crate 依赖）。
//!
//! 用于将 `.docx` / `.xlsx` 中常见的旧版 Windows 图元图片（`.wmf` / `.emf`）在加载期无损光栅化为带透明通道的高清 PNG，
//! 供 GPUI 直接通过 GPU 纹理渲染。

/// 判断字节流是否为 Windows WMF（Aldus 可放置/标准图元）或 EMF（增强图元）矢量格式。
pub fn is_metafile_bytes(bytes: &[u8]) -> bool {
    if bytes.len() < 18 {
        return false;
    }
    // Aldus Placeable WMF 魔数 0x9AC6CDD7（小端 D7 CD C6 9A）
    if bytes.starts_with(&[0xD7, 0xCD, 0xC6, 0x9A]) {
        return true;
    }
    // 增强图元 EMF：前 4 字节记录类型为 EMR_HEADER (1)，且偏移 40 处 4 字节签名为 " EMF" (0x464D4520)
    if bytes.len() >= 44 && bytes[0..4] == [0x01, 0x00, 0x00, 0x00] && &bytes[40..44] == b" EMF" {
        return true;
    }
    // 标准非可放置 WMF：Type (1 或 2), HeaderSize (9), Version (0x0300 或 0x0100)
    let typ = u16::from_le_bytes([bytes[0], bytes[1]]);
    let hdr_words = u16::from_le_bytes([bytes[2], bytes[3]]);
    let ver = u16::from_le_bytes([bytes[4], bytes[5]]);
    (typ == 1 || typ == 2) && hdr_words == 9 && (ver == 0x0300 || ver == 0x0100)
}

/// 将 WMF / EMF 矢量图元字节流通过 Windows 原生 `gdiplus.dll` 渲染为高清透明 PNG 字节流。
///
/// 非 Windows 平台或解码失败时返回 `None`。
#[cfg(windows)]
pub fn rasterize_metafile_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if !is_metafile_bytes(bytes) {
        return None;
    }
    win_gdiplus::convert_metafile_to_png(bytes)
}

#[cfg(not(windows))]
pub fn rasterize_metafile_to_png(_bytes: &[u8]) -> Option<Vec<u8>> {
    None
}

#[cfg(windows)]
mod win_gdiplus {
    use std::ffi::c_void;
    use std::ptr::{null, null_mut};
    use std::sync::OnceLock;

    type GpStatus = i32;
    type HResult = i32;
    type HGlobal = *mut c_void;

    #[repr(C)]
    struct Guid {
        data1: u32,
        data2: u16,
        data3: u16,
        data4: [u8; 8],
    }

    #[repr(C)]
    struct GdiplusStartupInput {
        gdiplus_version: u32,
        debug_event_callback: *const c_void,
        suppress_background_thread: i32,
        suppress_external_codecs: i32,
    }

    #[repr(C)]
    struct IStreamVtbl {
        query_interface: *const c_void,
        add_ref: *const c_void,
        release: unsafe extern "system" fn(*mut c_void) -> u32,
    }

    #[repr(C)]
    struct IStreamObj {
        vtbl: *const IStreamVtbl,
    }

    // PNG 编码器固定 CLSID: {557CF406-1A04-11D3-9A73-0000F81EF32E}
    const CLSID_PNG: Guid = Guid {
        data1: 0x557CF406,
        data2: 0x1A04,
        data3: 0x11D3,
        data4: [0x9A, 0x73, 0x00, 0x00, 0xF8, 0x1E, 0xF3, 0x2E],
    };

    const GMEM_MOVEABLE: u32 = 0x0002;
    const PIXEL_FORMAT_32BPP_ARGB: i32 = 0x0026_200A;
    const SMOOTHING_MODE_ANTIALIAS: i32 = 4;
    const INTERPOLATION_HIGH_QUALITY_BICUBIC: i32 = 7;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> HGlobal;
        fn GlobalLock(hmem: HGlobal) -> *mut u8;
        fn GlobalUnlock(hmem: HGlobal) -> i32;
        fn GlobalSize(hmem: HGlobal) -> usize;
        fn GlobalFree(hmem: HGlobal) -> HGlobal;
    }

    #[link(name = "ole32")]
    unsafe extern "system" {
        fn CreateStreamOnHGlobal(
            hglobal: HGlobal,
            delete_on_release: i32,
            ppstm: *mut *mut c_void,
        ) -> HResult;
        fn GetHGlobalFromStream(pstm: *mut c_void, phglobal: *mut HGlobal) -> HResult;
    }

    #[link(name = "gdiplus")]
    unsafe extern "system" {
        fn GdiplusStartup(
            token: *mut usize,
            input: *const GdiplusStartupInput,
            output: *mut c_void,
        ) -> GpStatus;
        fn GdipLoadImageFromStream(stream: *mut c_void, image: *mut *mut c_void) -> GpStatus;
        fn GdipDisposeImage(image: *mut c_void) -> GpStatus;
        fn GdipGetImageWidth(image: *mut c_void, width: *mut u32) -> GpStatus;
        fn GdipGetImageHeight(image: *mut c_void, height: *mut u32) -> GpStatus;
        fn GdipCreateBitmapFromScan0(
            width: i32,
            height: i32,
            stride: i32,
            format: i32,
            scan0: *mut u8,
            bitmap: *mut *mut c_void,
        ) -> GpStatus;
        fn GdipGetImageGraphicsContext(
            image: *mut c_void,
            graphics: *mut *mut c_void,
        ) -> GpStatus;
        fn GdipDeleteGraphics(graphics: *mut c_void) -> GpStatus;
        fn GdipGraphicsClear(graphics: *mut c_void, color: u32) -> GpStatus;
        fn GdipSetSmoothingMode(graphics: *mut c_void, mode: i32) -> GpStatus;
        fn GdipSetInterpolationMode(graphics: *mut c_void, mode: i32) -> GpStatus;
        fn GdipDrawImageRectI(
            graphics: *mut c_void,
            image: *mut c_void,
            x: i32,
            y: i32,
            width: i32,
            height: i32,
        ) -> GpStatus;
        fn GdipSaveImageToStream(
            image: *mut c_void,
            stream: *mut c_void,
            clsid_encoder: *const Guid,
            encoder_params: *const c_void,
        ) -> GpStatus;
    }

    fn ensure_gdiplus_started() -> bool {
        static TOKEN: OnceLock<Option<usize>> = OnceLock::new();
        TOKEN
            .get_or_init(|| {
                let mut token = 0usize;
                let input = GdiplusStartupInput {
                    gdiplus_version: 1,
                    debug_event_callback: null(),
                    suppress_background_thread: 0,
                    suppress_external_codecs: 0,
                };
                // SAFETY: 标准进程级一次性 GDI+ 初始化
                let st = unsafe { GdiplusStartup(&mut token, &input, null_mut()) };
                (st == 0).then_some(token)
            })
            .is_some()
    }

    unsafe fn release_stream(stm: *mut c_void) {
        if !stm.is_null() {
            let obj = stm as *mut IStreamObj;
            unsafe {
                let vtbl = (*obj).vtbl;
                ((*vtbl).release)(stm);
            }
        }
    }

    pub fn convert_metafile_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
        if !ensure_gdiplus_started() || bytes.is_empty() {
            return None;
        }
        unsafe {
            // 1. 将 WMF/EMF 字节装入全局内存并创建 COM IStream
            let h_in = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
            if h_in.is_null() {
                return None;
            }
            let ptr_in = GlobalLock(h_in);
            if ptr_in.is_null() {
                GlobalFree(h_in);
                return None;
            }
            std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr_in, bytes.len());
            GlobalUnlock(h_in);

            let mut in_stm: *mut c_void = null_mut();
            if CreateStreamOnHGlobal(h_in, 1, &mut in_stm) != 0 || in_stm.is_null() {
                GlobalFree(h_in);
                return None;
            }

            // 2. 通过 GDI+ 载入图元对象并测量原始边界尺寸
            let mut src_img: *mut c_void = null_mut();
            let st_load = GdipLoadImageFromStream(in_stm, &mut src_img);
            if st_load != 0 || src_img.is_null() {
                release_stream(in_stm);
                return None;
            }

            let mut raw_w = 0u32;
            let mut raw_h = 0u32;
            let _ = GdipGetImageWidth(src_img, &mut raw_w);
            let _ = GdipGetImageHeight(src_img, &mut raw_h);
            let mut dst_w = if raw_w == 0 { 256 } else { raw_w } as f64;
            let mut dst_h = if raw_h == 0 { 256 } else { raw_h } as f64;
            // 控制光栅化分辨率在清晰且轻量的 64..=960 像素区间内，保持纵横比
            let max_dim = dst_w.max(dst_h);
            if max_dim > 960.0 {
                let s = 960.0 / max_dim;
                dst_w *= s;
                dst_h *= s;
            } else if max_dim < 180.0 && max_dim > 1.0 {
                let s = (240.0 / max_dim).min(3.0);
                dst_w *= s;
                dst_h *= s;
            }
            let out_w = (dst_w.round() as i32).clamp(16, 1024);
            let out_h = (dst_h.round() as i32).clamp(16, 1024);

            // 3. 在 32bpp ARGB 透明画布上抗锯齿绘制矢量图元
            let mut bmp: *mut c_void = null_mut();
            let st_bmp = GdipCreateBitmapFromScan0(
                out_w,
                out_h,
                0,
                PIXEL_FORMAT_32BPP_ARGB,
                null_mut(),
                &mut bmp,
            );
            if st_bmp != 0 || bmp.is_null() {
                GdipDisposeImage(src_img);
                release_stream(in_stm);
                return None;
            }

            let mut gfx: *mut c_void = null_mut();
            if GdipGetImageGraphicsContext(bmp, &mut gfx) == 0 && !gfx.is_null() {
                let _ = GdipGraphicsClear(gfx, 0x0000_0000);
                let _ = GdipSetSmoothingMode(gfx, SMOOTHING_MODE_ANTIALIAS);
                let _ = GdipSetInterpolationMode(gfx, INTERPOLATION_HIGH_QUALITY_BICUBIC);
                let _ = GdipDrawImageRectI(gfx, src_img, 0, 0, out_w, out_h);
                GdipDeleteGraphics(gfx);
            }

            // 4. 编码为内存 PNG 流并拷出字节
            let mut out_stm: *mut c_void = null_mut();
            let mut png_bytes = None;
            if CreateStreamOnHGlobal(null_mut(), 1, &mut out_stm) == 0 && !out_stm.is_null() {
                if GdipSaveImageToStream(bmp, out_stm, &CLSID_PNG, null()) == 0 {
                    let mut h_out: HGlobal = null_mut();
                    if GetHGlobalFromStream(out_stm, &mut h_out) == 0 && !h_out.is_null() {
                        let sz = GlobalSize(h_out);
                        if sz > 8 {
                            let p_out = GlobalLock(h_out);
                            if !p_out.is_null() {
                                let slice = std::slice::from_raw_parts(p_out, sz);
                                // 精确截取至 PNG IEND 块末尾，避免 GlobalAlloc 页对齐多余尾零字节
                                let trimmed = trim_png_to_iend(slice);
                                png_bytes = Some(trimmed.to_vec());
                                GlobalUnlock(h_out);
                            }
                        }
                    }
                }
                release_stream(out_stm);
            }

            GdipDisposeImage(bmp);
            GdipDisposeImage(src_img);
            release_stream(in_stm);
            png_bytes
        }
    }

    fn trim_png_to_iend(data: &[u8]) -> &[u8] {
        // 标准 PNG 结尾固定为长度 0 的 IEND 块 + 4 字节 CRC（共 12 字节）
        const IEND_CHUNK: &[u8] = &[
            0x00, 0x00, 0x00, 0x00, b'I', b'E', b'N', b'D', 0xAE, 0x42, 0x60, 0x82,
        ];
        if let Some(pos) = data.windows(IEND_CHUNK.len()).rposition(|w| w == IEND_CHUNK) {
            &data[..pos + IEND_CHUNK.len()]
        } else {
            data
        }
    }
}
