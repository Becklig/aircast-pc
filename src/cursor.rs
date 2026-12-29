//! Incrustation du curseur de la souris dans les images capturées.
//!
//! Sous Wayland (KDE, portail xdg-desktop-portal, ext-image-copy-capture),
//! le compositeur dessine lui-même le curseur lorsque la capture le demande :
//! ce module ne fait alors rien. Sous X11 et sous Windows, où la capture brute
//! ne contient pas le pointeur, on l'incruste ici après la capture.

#[cfg(all(target_os = "linux", not(target_env = "ohos")))]
mod platform {
    use x11rb::connection::Connection;
    use x11rb::protocol::xfixes::ConnectionExt as XFixesExt;
    use x11rb::protocol::xproto::ConnectionExt as XprotoExt;
    use x11rb::rust_connection::RustConnection;

    pub struct Overlay {
        connection: Option<(RustConnection, usize)>,
    }

    fn x11_session() -> bool {
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            return false;
        }
        let session_x11 = std::env::var("XDG_SESSION_TYPE")
            .map(|value| value.eq_ignore_ascii_case("x11"))
            .unwrap_or(true);
        session_x11 && std::env::var_os("DISPLAY").is_some()
    }

    impl Overlay {
        pub fn new() -> Self {
            let connection = if x11_session() {
                x11rb::connect(None).ok()
            } else {
                None
            };
            Self { connection }
        }

        pub fn composite(
            &mut self,
            rgba: &mut [u8],
            width: u32,
            height: u32,
            origin: (i32, i32),
        ) {
            let Some((connection, screen_num)) = self.connection.as_mut() else {
                return;
            };
            let Some(root) = connection.setup().roots.get(*screen_num).map(|s| s.root) else {
                return;
            };
            let Ok(pointer_cookie) = connection.query_pointer(root) else {
                return;
            };
            let Ok(pointer) = pointer_cookie.reply() else {
                return;
            };
            let Ok(cursor_cookie) = connection.xfixes_get_cursor_image() else {
                return;
            };
            let Ok(cursor) = cursor_cookie.reply() else {
                return;
            };
            if cursor.width == 0 || cursor.height == 0 {
                return;
            }
            let cursor_x = pointer.root_x as i32 - cursor.x as i32 - origin.0;
            let cursor_y = pointer.root_y as i32 - cursor.y as i32 - origin.1;
            // XFixes renvoie des pixels ARGB prémultipliés (0xAARRGGBB).
            blend_premultiplied(
                rgba,
                width,
                height,
                cursor_x,
                cursor_y,
                &cursor.cursor_image,
                cursor.width as u32,
                cursor.height as u32,
            );
        }
    }

    #[cfg(test)]
    mod tests {
        use super::blend_premultiplied;

        #[test]
        fn blends_premultiplied_pixels_and_clips_edges() {
            let mut dst = vec![10u8, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255, 10, 20, 30, 255];
            // Curseur 2x1 rouge opaque à moitié (alpha 128 prémultiplié :
            // rouge = 128), positionné à x = -1 puis x = 1.
            let src = [0x80_80_00_00u32, 0x80_80_00_00u32];
            blend_premultiplied(&mut dst, 2, 2, -1, 0, &src, 2, 1);
            // (0,0) reçoit le second pixel du curseur.
            assert_eq!(&dst[0..4], &[133, 10, 15, 255]);
            assert_eq!(&dst[4..8], &[10, 20, 30, 255]);
            // Le pixel hors cadre à gauche est ignoré.
            assert_eq!(&dst[8..12], &[10, 20, 30, 255]);
        }
    }

    fn blend_premultiplied(
        dst: &mut [u8],
        dst_width: u32,
        dst_height: u32,
        start_x: i32,
        start_y: i32,
        src_argb: &[u32],
        src_width: u32,
        src_height: u32,
    ) {
        for sy in 0..src_height as i32 {
            let y = start_y + sy;
            if y < 0 || y >= dst_height as i32 {
                continue;
            }
            for sx in 0..src_width as i32 {
                let x = start_x + sx;
                if x < 0 || x >= dst_width as i32 {
                    continue;
                }
                let pixel = src_argb[(sy as u32 * src_width + sx as u32) as usize];
                let a = ((pixel >> 24) & 0xFF) as u32;
                if a == 0 {
                    continue;
                }
                let sr = ((pixel >> 16) & 0xFF) as u32;
                let sg = ((pixel >> 8) & 0xFF) as u32;
                let sb = (pixel & 0xFF) as u32;
                let index = ((y as u32 * dst_width + x as u32) * 4) as usize;
                let inv = 255 - a;
                dst[index] = (sr + (dst[index] as u32 * inv + 127) / 255).min(255) as u8;
                dst[index + 1] =
                    (sg + (dst[index + 1] as u32 * inv + 127) / 255).min(255) as u8;
                dst[index + 2] =
                    (sb + (dst[index + 2] as u32 * inv + 127) / 255).min(255) as u8;
                dst[index + 3] = 255;
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod platform {
    use std::ffi::c_void;
    use std::mem::size_of;
    use windows::Win32::Graphics::Gdi::{
        BI_RGB, BITMAP, BITMAPINFO, BITMAPINFOHEADER, DIB_RGB_COLORS, DeleteObject, GetDC,
        GetDIBits, GetObjectW, ReleaseDC, HBITMAP, HGDIOBJ,
    };
    use windows::Win32::UI::WindowsAndMessaging::{
        CURSOR_SHOWING, CURSORINFO, GetCursorInfo, GetIconInfo, HICON, ICONINFO,
    };

    struct CursorImage {
        handle: usize,
        width: u32,
        height: u32,
        hotspot_x: i32,
        hotspot_y: i32,
        /// Pixels RGBA non prémultipliés.
        pixels: Vec<u8>,
    }

    pub struct Overlay {
        cached: Option<CursorImage>,
    }

    impl Overlay {
        pub fn new() -> Self {
            Self { cached: None }
        }

        pub fn composite(
            &mut self,
            rgba: &mut [u8],
            width: u32,
            height: u32,
            origin: (i32, i32),
        ) {
            let mut info = CURSORINFO {
                cbSize: size_of::<CURSORINFO>() as u32,
                ..Default::default()
            };
            if unsafe { GetCursorInfo(&mut info) }.is_err() {
                return;
            }
            if info.flags.0 & CURSOR_SHOWING.0 == 0 || info.hCursor.is_invalid() {
                return;
            }
            let handle = info.hCursor.0 as usize;
            let needs_refresh = self
                .cached
                .as_ref()
                .is_none_or(|image| image.handle != handle);
            if needs_refresh {
                self.cached = load_cursor(info.hCursor);
            }
            let Some(cursor) = self.cached.as_ref() else {
                return;
            };
            let x = info.ptScreenPos.x - cursor.hotspot_x - origin.0;
            let y = info.ptScreenPos.y - cursor.hotspot_y - origin.1;
            blend_straight(
                rgba,
                width,
                height,
                x,
                y,
                &cursor.pixels,
                cursor.width,
                cursor.height,
            );
        }
    }

    fn load_cursor(cursor: windows::Win32::UI::WindowsAndMessaging::HCURSOR) -> Option<CursorImage> {
        let mut icon = ICONINFO::default();
        unsafe { GetIconInfo(HICON(cursor.0), &mut icon) }.ok()?;
        let result = (|| {
            if icon.hbmColor.is_invalid() {
                return None;
            }
            let mut bitmap = BITMAP::default();
            let got = unsafe {
                GetObjectW(
                    HGDIOBJ(icon.hbmColor.0),
                    size_of::<BITMAP>() as i32,
                    Some(&mut bitmap as *mut BITMAP as *mut c_void),
                )
            };
            if got == 0 || bitmap.bmWidth <= 0 || bitmap.bmHeight <= 0 {
                return None;
            }
            let width = bitmap.bmWidth as u32;
            let height = bitmap.bmHeight as u32;
            let mut bmi = BITMAPINFO::default();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width as i32,
                biHeight: -(height as i32),
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            };
            let hdc = unsafe { GetDC(None) };
            if hdc.is_invalid() {
                return None;
            }
            let mut bgra = vec![0u8; (width * height * 4) as usize];
            let lines = unsafe {
                GetDIBits(
                    hdc,
                    icon.hbmColor,
                    0,
                    height,
                    Some(bgra.as_mut_ptr() as *mut c_void),
                    &mut bmi,
                    DIB_RGB_COLORS,
                )
            };
            unsafe { ReleaseDC(None, hdc) };
            if lines <= 0 {
                return None;
            }
            // Certains curseurs monochromes exposent un masque sans canal alpha.
            if bgra.chunks_exact(4).all(|px| px[3] == 0) {
                return None;
            }
            let mut rgba = vec![0u8; bgra.len()];
            for (src, dst) in bgra.chunks_exact(4).zip(rgba.chunks_exact_mut(4)) {
                dst[0] = src[2];
                dst[1] = src[1];
                dst[2] = src[0];
                dst[3] = src[3];
            }
            Some(CursorImage {
                handle: cursor.0 as usize,
                width,
                height,
                hotspot_x: icon.xHotspot as i32,
                hotspot_y: icon.yHotspot as i32,
                pixels: rgba,
            })
        })();
        unsafe {
            delete_bitmap(icon.hbmMask);
            delete_bitmap(icon.hbmColor);
        }
        result
    }

    unsafe fn delete_bitmap(bitmap: HBITMAP) {
        if !bitmap.is_invalid() {
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
        }
    }

    fn blend_straight(
        dst: &mut [u8],
        dst_width: u32,
        dst_height: u32,
        start_x: i32,
        start_y: i32,
        src: &[u8],
        src_width: u32,
        src_height: u32,
    ) {
        for sy in 0..src_height as i32 {
            let y = start_y + sy;
            if y < 0 || y >= dst_height as i32 {
                continue;
            }
            for sx in 0..src_width as i32 {
                let x = start_x + sx;
                if x < 0 || x >= dst_width as i32 {
                    continue;
                }
                let src_index = ((sy as u32 * src_width + sx as u32) * 4) as usize;
                let a = src[src_index + 3] as u32;
                if a == 0 {
                    continue;
                }
                let dst_index = ((y as u32 * dst_width + x as u32) * 4) as usize;
                let inv = 255 - a;
                for channel in 0..3 {
                    let blended = (src[src_index + channel] as u32 * a
                        + dst[dst_index + channel] as u32 * inv
                        + 127)
                        / 255;
                    dst[dst_index + channel] = blended.min(255) as u8;
                }
                dst[dst_index + 3] = 255;
            }
        }
    }
}

#[cfg(not(any(all(target_os = "linux", not(target_env = "ohos")), target_os = "windows")))]
mod platform {
    pub struct Overlay;

    impl Overlay {
        pub fn new() -> Self {
            Self
        }

        pub fn composite(&mut self, _rgba: &mut [u8], _width: u32, _height: u32, _origin: (i32, i32)) {}
    }
}

pub struct CursorOverlay {
    inner: platform::Overlay,
}

impl CursorOverlay {
    pub fn new() -> Self {
        Self {
            inner: platform::Overlay::new(),
        }
    }

    /// Incruste le curseur s'il est visible dans la zone capturée.
    /// `origin` est le coin supérieur gauche de la capture en coordonnées écran.
    pub fn composite(&mut self, rgba: &mut [u8], width: u32, height: u32, origin: (i32, i32)) {
        self.inner.composite(rgba, width, height, origin);
    }
}
