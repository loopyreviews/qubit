//! Self-capture of the GPUI window for glass effects and visual tests: CoreGraphics on macOS,
//! `PrintWindow` on Windows.

use anyhow::Result;
use gpui::Window;
use std::path::Path;

/// Capture this GPUI window to a PNG file.
pub fn capture_window(window: &Window, path: &Path) -> Result<()> {
    imp::capture_window(window, path)
}

#[cfg_attr(not(any(target_os = "macos", windows)), allow(dead_code))]
fn save_rgba(path: &Path, rgba: &[u8], w: u32, h: u32) -> Result<()> {
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    image::save_buffer(path, rgba, w, h, image::ColorType::Rgba8)?;
    Ok(())
}

#[cfg(target_os = "macos")]
mod imp {
    use anyhow::{Context, Result, anyhow, bail};
    use core_graphics::display::{
        CGPoint, CGRect, CGSize, kCGWindowImageBoundsIgnoreFraming, kCGWindowImageBestResolution,
        kCGWindowListOptionIncludingWindow,
    };
    use core_graphics::window::create_image;
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::ffi::{CStr, c_void};
    use std::path::Path;

    #[link(name = "objc")]
    unsafe extern "C" {
        fn sel_registerName(name: *const std::ffi::c_char) -> *const c_void;
        fn objc_msgSend();
    }

    fn sel(name: &CStr) -> *const c_void {
        unsafe { sel_registerName(name.as_ptr()) }
    }

    fn ns_view(window: &Window) -> Option<*mut c_void> {
        let handle = HasWindowHandle::window_handle(window).ok()?;
        match handle.as_raw() {
            RawWindowHandle::AppKit(h) => Some(h.ns_view.as_ptr()),
            _ => None,
        }
    }

    /// The macOS WindowServer window number for this GPUI window.
    pub fn window_id(window: &Window) -> Option<u32> {
        let view = ns_view(window)?;
        unsafe {
            let get_window: unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let get_number: unsafe extern "C" fn(*mut c_void, *const c_void) -> isize =
                std::mem::transmute(objc_msgSend as unsafe extern "C" fn());
            let ns_window = get_window(view, sel(c"window"));
            if ns_window.is_null() {
                return None;
            }
            u32::try_from(get_number(ns_window, sel(c"windowNumber"))).ok()
        }
    }

    /// Capture the GPUI window directly to a PNG file.
    pub fn capture(window_id: u32, path: &Path) -> Result<()> {
        let null = CGRect::new(
            &CGPoint::new(f64::INFINITY, f64::INFINITY),
            &CGSize::new(0.0, 0.0),
        );
        let image = create_image(
            null,
            kCGWindowListOptionIncludingWindow,
            window_id,
            kCGWindowImageBoundsIgnoreFraming | kCGWindowImageBestResolution,
        )
        .context("WindowServer returned no image for window")?;

        let (w, h, stride) = (image.width(), image.height(), image.bytes_per_row());
        if image.bits_per_pixel() != 32 || w == 0 || h == 0 {
            bail!("unexpected window image format: {}bpp {w}x{h}", image.bits_per_pixel());
        }
        let data = image.data();
        let bytes = data.bytes();
        let mut rgba = Vec::with_capacity(w * h * 4);
        for row in 0..h {
            let row_bytes = &bytes[row * stride..row * stride + w * 4];
            for px in row_bytes.chunks_exact(4) {
                rgba.extend_from_slice(&[px[2], px[1], px[0], 255]);
            }
        }
        super::save_rgba(path, &rgba, w as u32, h as u32)
    }

    pub fn capture_window(window: &Window, path: &Path) -> Result<()> {
        let id = window_id(window).ok_or_else(|| anyhow!("could not resolve NSWindow id"))?;
        capture(id, path)
    }
}

#[cfg(windows)]
mod imp {
    use anyhow::{Result, anyhow, bail};
    use gpui::Window;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use std::path::Path;
    use windows::Win32::Foundation::{HWND, RECT};
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleBitmap, CreateCompatibleDC,
        DIB_RGB_COLORS, DeleteDC, DeleteObject, GetDC, GetDIBits, ReleaseDC, SelectObject,
    };
    use windows::Win32::Storage::Xps::{PRINT_WINDOW_FLAGS, PrintWindow};
    use windows::Win32::UI::WindowsAndMessaging::GetClientRect;

    /// `PW_RENDERFULLCONTENT`: includes DirectX/DirectComposition content.
    const PW_RENDERFULLCONTENT: u32 = 2;

    pub fn capture_window(window: &Window, path: &Path) -> Result<()> {
        let handle = HasWindowHandle::window_handle(window).map_err(|e| anyhow!("{e}"))?;
        let RawWindowHandle::Win32(h) = handle.as_raw() else { bail!("not a Win32 window") };
        let hwnd = HWND(h.hwnd.get() as *mut _);
        // SAFETY: plain GDI calls on our own window; every object made here is released below.
        unsafe {
            let mut rc = RECT::default();
            GetClientRect(hwnd, &mut rc)?;
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            if w <= 0 || h <= 0 {
                bail!("window has no area");
            }
            let screen = GetDC(Some(hwnd));
            let mem = CreateCompatibleDC(Some(screen));
            let bmp = CreateCompatibleBitmap(screen, w, h);
            let old = SelectObject(mem, bmp.into());
            let ok = PrintWindow(hwnd, mem, PRINT_WINDOW_FLAGS(PW_RENDERFULLCONTENT | 1)).as_bool();
            let mut info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bgra = vec![0u8; (w * h * 4) as usize];
            let rows = GetDIBits(mem, bmp, 0, h as u32, Some(bgra.as_mut_ptr().cast()), &mut info, DIB_RGB_COLORS);
            SelectObject(mem, old);
            let _ = DeleteObject(bmp.into());
            let _ = DeleteDC(mem);
            ReleaseDC(Some(hwnd), screen);
            if !ok || rows == 0 {
                bail!("PrintWindow captured nothing");
            }
            let rgba: Vec<u8> = bgra.chunks_exact(4).flat_map(|p| [p[2], p[1], p[0], 255]).collect();
            super::save_rgba(path, &rgba, w as u32, h as u32)
        }
    }
}

#[cfg(not(any(target_os = "macos", windows)))]
mod imp {
    pub fn capture_window(_: &gpui::Window, _: &std::path::Path) -> anyhow::Result<()> {
        anyhow::bail!("window capture isn't supported on this platform")
    }
}

/// Sample only the menu rectangle of our own window, in memory. A small, low-pass
/// tile gives the glass its surroundings' colour without keeping the original pixels.
#[cfg(target_os = "macos")]
pub fn frosted_tile(
    bounds: gpui::Bounds<gpui::Pixels>,
    window: &Window,
    cx: &gpui::App,
) -> Option<std::sync::Arc<gpui::RenderImage>> {
    use core_graphics::display::{CGDisplay, CGPoint, CGRect, CGSize};
    use core_graphics::window::{create_image, kCGWindowImageNominalResolution, kCGWindowListOptionIncludingWindow};
    use image::{Frame, RgbaImage, imageops};

    let display_id = u32::try_from(u64::from(window.display(cx)?.id())).ok()?;
    let origin = CGDisplay::new(display_id).bounds().origin;
    let point = window.bounds().origin + bounds.origin;
    let rect = CGRect::new(
        &CGPoint::new(origin.x + f32::from(point.x) as f64, origin.y + f32::from(point.y) as f64),
        &CGSize::new(f32::from(bounds.size.width) as f64, f32::from(bounds.size.height) as f64),
    );
    let image = create_image(rect, kCGWindowListOptionIncludingWindow, imp::window_id(window)?, kCGWindowImageNominalResolution)?;
    let (w, h) = (image.width(), image.height());
    if image.bits_per_pixel() != 32 || w < 8 || h < 8 || image.bytes_per_row() < w * 4 {
        return None;
    }
    // CoreGraphics and GPUI both use BGRA. Keep that channel order through the blur.
    let data = image.data();
    let bytes = data.bytes().chunks_exact(image.bytes_per_row()).flat_map(|row| row[..w * 4].iter().copied()).collect();
    let pixels = RgbaImage::from_raw(w as u32, h as u32, bytes)?;
    let small = imageops::thumbnail(&pixels, (w / 8) as u32, (h / 8) as u32);
    let blurred = imageops::blur(&small, 3.0);
    Some(std::sync::Arc::new(gpui::RenderImage::new([Frame::new(blurred)])))
}
