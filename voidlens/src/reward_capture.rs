use crate::overlay_window::WindowRect;
use image::{DynamicImage, RgbaImage};
use x11rb::{
    connection::Connection,
    protocol::xproto::{AtomEnum, ConnectionExt, ImageFormat, MapState},
    rust_connection::RustConnection,
};

pub struct CapturedFrame {
    pub rect: WindowRect,
    pub image: DynamicImage,
    #[cfg(test)]
    #[allow(dead_code)]
    pub rect_origin: RectOrigin,
    #[cfg(test)]
    #[allow(dead_code)]
    pub frame_backend: FrameBackend,
}
#[cfg(test)]
pub enum RectOrigin {
    X11,
}
#[cfg(test)]
pub enum FrameBackend {
    X11,
}

pub struct GameCapture;
fn locate(conn: &RustConnection, root: u32) -> Option<(u32, WindowRect)> {
    let clients = conn
        .intern_atom(false, b"_NET_CLIENT_LIST")
        .ok()?
        .reply()
        .ok()?
        .atom;
    let list = conn
        .get_property(false, root, clients, AtomEnum::WINDOW, 0, u32::MAX)
        .ok()?
        .reply()
        .ok()?;
    list.value32()?
        .filter_map(|id| {
            let class = conn
                .get_property(false, id, AtomEnum::WM_CLASS, AtomEnum::STRING, 0, 256)
                .ok()?
                .reply()
                .ok()?;
            if !class.value.split(|&b| b == 0).any(|s| {
                s.eq_ignore_ascii_case(b"steam_app_230410")
                    || s.eq_ignore_ascii_case(b"warframe.x64.exe")
            }) {
                return None;
            }
            if conn.get_window_attributes(id).ok()?.reply().ok()?.map_state != MapState::VIEWABLE {
                return None;
            }
            let geo = conn.get_geometry(id).ok()?.reply().ok()?;
            if geo.width < 640 || geo.height < 360 {
                return None;
            }
            let pos = conn
                .translate_coordinates(id, root, 0, 0)
                .ok()?
                .reply()
                .ok()?;
            Some((
                id,
                WindowRect {
                    x: pos.dst_x.into(),
                    y: pos.dst_y.into(),
                    width: geo.width.into(),
                    height: geo.height.into(),
                },
            ))
        })
        .max_by_key(|(_, r)| r.width * r.height)
}
pub fn game_rect() -> Option<WindowRect> {
    let (conn, screen) = x11rb::connect(None).ok()?;
    locate(&conn, conn.setup().roots[screen].root).map(|(_, r)| r)
}
impl GameCapture {
    pub fn new() -> Self {
        Self
    }
    pub fn capture_candidates(&mut self) -> Result<Vec<CapturedFrame>, &'static str> {
        let (conn, screen) =
            x11rb::connect(None).map_err(|_| tr!("X11 no disponible", "X11 not available"))?;
        let (id, rect) = locate(&conn, conn.setup().roots[screen].root)
            .ok_or(tr!("Warframe no está visible", "Warframe is not visible"))?;
        let frame = conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                id,
                0,
                0,
                rect.width as u16,
                rect.height as u16,
                u32::MAX,
            )
            .map_err(|_| {
                tr!(
                    "No se pudo solicitar la captura",
                    "Could not request the capture"
                )
            })?
            .reply()
            .map_err(|_| tr!("No se pudo capturar Warframe", "Could not capture Warframe"))?;
        if !matches!(frame.depth, 24 | 32)
            || frame.data.len() != rect.width as usize * rect.height as usize * 4
        {
            return Err(tr!(
                "Formato de color no compatible",
                "Unsupported color format"
            ));
        }
        let mut pixels = frame.data;
        for pixel in pixels.chunks_exact_mut(4) {
            pixel.swap(0, 2);
            pixel[3] = 255;
        }
        let image = DynamicImage::ImageRgba8(
            RgbaImage::from_raw(rect.width, rect.height, pixels)
                .ok_or(tr!("Captura incompleta", "Incomplete capture"))?,
        );
        Ok(vec![CapturedFrame {
            rect,
            image,
            #[cfg(test)]
            rect_origin: RectOrigin::X11,
            #[cfg(test)]
            frame_backend: FrameBackend::X11,
        }])
    }
}
