//! Self-capture of the GPUI Metal window via CoreGraphics for automated visual test runs.

use anyhow::{Context, Result, bail};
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
    if let Some(parent) = path.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    image::save_buffer(path, &rgba, w as u32, h as u32, image::ColorType::Rgba8)?;
    Ok(())
}
