//! The icon of a standalone app's window. baseview has no way to set one, so
//! this asks each system itself.

use baseview::WindowContext;

/// An app icon: straight (not premultiplied) RGBA, four bytes a pixel, rows
/// from the top. Make it square and at least 256 pixels a side: systems
/// scale it down.
#[derive(Clone, PartialEq, Eq)]
pub struct WindowIcon {
    pub rgba: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

impl std::fmt::Debug for WindowIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WindowIcon")
            .field("width", &self.width)
            .field("height", &self.height)
            .finish_non_exhaustive()
    }
}

impl WindowIcon {
    /// Whether `rgba` holds as many pixels as the size says.
    fn is_valid(&self) -> bool {
        self.width > 0
            && self.height > 0
            && u128::from(self.width) * u128::from(self.height) * 4 == self.rgba.len() as u128
    }

    /// Shows it as the app's icon. A window without one still works, so this
    /// only logs what goes wrong.
    pub(crate) fn apply(&self, window: &WindowContext) {
        if !self.is_valid() {
            log::warn!(
                "app icon ignored: {} bytes isn't {} × {} RGBA pixels",
                self.rgba.len(),
                self.width,
                self.height
            );
            return;
        }
        if let Err(e) = platform::set(self, window) {
            log::warn!("couldn't set the app icon: {e}");
        }
    }

    /// It scaled to `size` pixels square, each pixel the average of the area
    /// it covers (weighted by alpha, so edges don't darken).
    #[cfg(any(target_os = "windows", target_os = "linux", test))]
    fn scaled(&self, size: u32) -> Vec<u8> {
        let mut out = Vec::with_capacity((size * size * 4) as usize);
        let span = |i: u32, from: u32| {
            let a = u64::from(i) * u64::from(from) / u64::from(size);
            let b = (u64::from(i) + 1) * u64::from(from) / u64::from(size);
            a as usize..(b.max(a + 1) as usize)
        };
        for y in 0..size {
            for x in 0..size {
                let (mut sum, mut alpha, mut count) = ([0u64; 3], 0u64, 0u64);
                for sy in span(y, self.height) {
                    for sx in span(x, self.width) {
                        let at = (sy * self.width as usize + sx) * 4;
                        let p = &self.rgba[at..at + 4];
                        let a = u64::from(p[3]);
                        for (s, &c) in sum.iter_mut().zip(p) {
                            *s += u64::from(c) * a;
                        }
                        alpha += a;
                        count += 1;
                    }
                }
                out.extend(sum.map(|s| (s / alpha.max(1)) as u8));
                out.push((alpha / count) as u8);
            }
        }
        out
    }
}

#[cfg(target_os = "macos")]
mod platform {
    // AppKit calls and filling the bitmap it allocates
    #![allow(unsafe_code)]

    use super::WindowIcon;
    use baseview::WindowContext;
    use objc2::{AnyThread, MainThreadMarker};
    use objc2_app_kit::{NSApplication, NSBitmapImageRep, NSDeviceRGBColorSpace, NSImage};
    use objc2_foundation::NSSize;

    /// Sets the Dock icon: a Mac window has none of its own.
    pub(super) fn set(icon: &WindowIcon, _: &WindowContext) -> Result<(), String> {
        let mtm = MainThreadMarker::new().ok_or("not on the main thread")?;
        let (width, height) = (icon.width as usize, icon.height as usize);
        // SAFETY: a null `planes` asks AppKit to allocate the pixels itself,
        // and the other arguments describe plain 8-bit RGBA.
        let bitmap = unsafe {
            NSBitmapImageRep::initWithBitmapDataPlanes_pixelsWide_pixelsHigh_bitsPerSample_samplesPerPixel_hasAlpha_isPlanar_colorSpaceName_bytesPerRow_bitsPerPixel(
                NSBitmapImageRep::alloc(),
                std::ptr::null_mut(),
                width as isize,
                height as isize,
                8,
                4,
                true,
                false,
                NSDeviceRGBColorSpace,
                (width * 4) as isize,
                32,
            )
        }
        .ok_or("no bitmap")?;
        let pixels = bitmap.bitmapData();
        if pixels.is_null() {
            return Err("no memory for the bitmap".into());
        }
        // SAFETY: the bitmap has `height` rows of `width * 4` bytes, as asked
        // for above, and nothing else refers to them yet.
        let pixels = unsafe { std::slice::from_raw_parts_mut(pixels, width * height * 4) };
        for (to, from) in pixels.chunks_exact_mut(4).zip(icon.rgba.chunks_exact(4)) {
            // AppKit wants the colours premultiplied
            let a = u16::from(from[3]);
            for i in 0..3 {
                to[i] = ((u16::from(from[i]) * a + 127) / 255) as u8;
            }
            to[3] = from[3];
        }
        let image = NSImage::initWithSize(
            NSImage::alloc(),
            NSSize::new(f64::from(icon.width), f64::from(icon.height)),
        );
        image.addRepresentation(&bitmap);
        // SAFETY: a valid image, on the main thread.
        unsafe { NSApplication::sharedApplication(mtm).setApplicationIconImage(Some(&image)) };
        Ok(())
    }
}

#[cfg(target_os = "windows")]
mod platform {
    // Win32 calls
    #![allow(unsafe_code)]

    use super::WindowIcon;
    use baseview::WindowContext;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateIcon, GetSystemMetrics, ICON_BIG, ICON_SMALL, SM_CXICON, SM_CXSMICON, SendMessageW,
        WM_SETICON,
    };

    pub(super) fn set(icon: &WindowIcon, window: &WindowContext) -> Result<(), String> {
        let platform = window.platform_handle();
        let handle = platform.window_handle().map_err(|e| e.to_string())?;
        let RawWindowHandle::Win32(handle) = handle.as_raw() else {
            return Err("not a Win32 window".into());
        };
        for (kind, metric) in [(ICON_BIG, SM_CXICON), (ICON_SMALL, SM_CXSMICON)] {
            // SAFETY: only reads a system setting.
            let size = unsafe { GetSystemMetrics(metric) }.clamp(16, 256);
            let mut bgra = icon.scaled(size as u32);
            bgra.chunks_exact_mut(4).for_each(|p| p.swap(0, 2));
            // The mask is for icons without alpha: 1 bit a pixel, in rows of
            // whole 16-bit words.
            let mask = vec![0u8; (size as usize).div_ceil(16) * 2 * size as usize];
            // SAFETY: both buffers hold `size` rows, and are copied. The icon
            // is never destroyed: the window needs it as long as the app runs.
            unsafe {
                let hicon = CreateIcon(
                    std::ptr::null_mut(),
                    size,
                    size,
                    1,
                    32,
                    mask.as_ptr(),
                    bgra.as_ptr(),
                );
                if hicon.is_null() {
                    return Err(std::io::Error::last_os_error().to_string());
                }
                SendMessageW(
                    handle.hwnd.get() as _,
                    WM_SETICON,
                    kind as usize,
                    hicon as isize,
                );
            }
        }
        Ok(())
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::WindowIcon;
    use baseview::WindowContext;
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use x11rb::connection::Connection;
    use x11rb::protocol::xproto::{AtomEnum, ConnectionExt as _, PropMode};
    use x11rb::wrapper::ConnectionExt as _;

    /// Sets `_NET_WM_ICON`. baseview keeps its X11 connection to itself, but
    /// any client may set a window's properties.
    pub(super) fn set(icon: &WindowIcon, window: &WindowContext) -> Result<(), String> {
        let platform = window.platform_handle();
        let handle = platform.window_handle().map_err(|e| e.to_string())?;
        let id = match handle.as_raw() {
            RawWindowHandle::Xcb(h) => h.window.get(),
            RawWindowHandle::Xlib(h) => h.window as u32,
            _ => return Err("not an X11 window".into()),
        };
        set_property(icon, id).map_err(|e| e.to_string())
    }

    fn set_property(icon: &WindowIcon, window: u32) -> Result<(), Box<dyn std::error::Error>> {
        // width, height, then ARGB pixels, for each size: window managers
        // take the nearest to what they need
        let mut data: Vec<u32> = Vec::new();
        for size in [16, 32, 48, 128] {
            data.extend([size, size]);
            data.extend(
                icon.scaled(size)
                    .chunks_exact(4)
                    .map(|p| u32::from_be_bytes([p[3], p[0], p[1], p[2]])),
            );
        }
        let (connection, _) = x11rb::connect(None)?;
        let atom = connection
            .intern_atom(false, b"_NET_WM_ICON")?
            .reply()?
            .atom;
        connection
            .change_property32(PropMode::REPLACE, window, atom, AtomEnum::CARDINAL, &data)?
            .check()?;
        connection.flush()?;
        Ok(())
    }
}

#[cfg(not(any(target_os = "macos", target_os = "windows", target_os = "linux")))]
mod platform {
    pub(super) fn set(_: &super::WindowIcon, _: &baseview::WindowContext) -> Result<(), String> {
        Err("not supported on this system".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_size_must_match_the_pixels() {
        let icon = |len, width, height| WindowIcon {
            rgba: vec![0; len],
            width,
            height,
        };
        assert!(icon(64, 4, 4).is_valid());
        assert!(!icon(63, 4, 4).is_valid());
        assert!(!icon(0, 0, 0).is_valid());
        assert!(!icon(64, u32::MAX, u32::MAX).is_valid());
    }

    #[test]
    fn scaling_averages_colour_by_alpha() {
        // left half opaque red, right half transparent green
        let row = [[255u8, 0, 0, 255], [0, 255, 0, 0]].concat();
        let icon = WindowIcon {
            rgba: [row.clone(), row].concat(),
            width: 2,
            height: 2,
        };
        // the hidden green doesn't show
        assert_eq!(icon.scaled(1), [255, 0, 0, 127]);
        assert_eq!(icon.scaled(2)[..8], [255, 0, 0, 255, 0, 0, 0, 0]);
        let big = icon.scaled(4);
        assert_eq!(big.len(), 64);
        assert_eq!(big[..4], [255, 0, 0, 255]);
        assert_eq!(big[12..16], [0, 0, 0, 0]);
    }
}
