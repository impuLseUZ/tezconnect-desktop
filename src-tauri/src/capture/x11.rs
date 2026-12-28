//! Screen capture on X11: the root window's pixels through shared memory (MIT-SHM), with
//! the pointer drawn in (XFixes). XDamage tells when something was drawn; some drivers
//! draw past it, so the picture is also compared now and then.

use std::fmt::Display;
use std::thread::sleep;
use std::time::{Duration, Instant};

use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::damage::{ConnectionExt as _, Damage, ReportLevel};
use x11rb::protocol::randr::{ConnectionExt as _, NotifyMask};
use x11rb::protocol::xfixes::{ConnectionExt as _, CursorNotifyMask, GetCursorImageReply};
use x11rb::protocol::xproto::{ConnectionExt as _, ImageOrder, Window};
use x11rb::rust_connection::RustConnection;

use self::buffer::Buffer;
use super::i420::{I420, Pixels};
use super::{CaptureEnd, MonitorInfo};
use crate::error::{AppError, AppResult};
use crate::linux::{X11Context, connect};

/// Without news from XDamage the picture is compared this often.
const COMPARE_EVERY: Duration = Duration::from_millis(250);
const ALL_PLANES: u32 = !0;

/// The monitors of this desktop, in RandR's order.
pub fn monitors() -> AppResult<Vec<MonitorInfo>> {
    let (conn, screen) = connect()?;
    conn.randr_query_version(1, 5).x11("RandR")?.reply().x11("RandR")?;
    list(&conn, conn.setup().roots[screen].root)
}

fn list(conn: &RustConnection, root: Window) -> AppResult<Vec<MonitorInfo>> {
    let reply = conn.randr_get_monitors(root, true).x11("monitors")?.reply().x11("monitors")?;
    let mut found = Vec::new();
    for m in reply.monitors {
        let name = conn.get_atom_name(m.name).x11("monitor name")?.reply().x11("monitor name")?;
        found.push(MonitorInfo {
            id: String::from_utf8_lossy(&name.name).into_owned(),
            name: format!("Display {}", found.len() + 1),
            x: m.x.into(),
            y: m.y.into(),
            width: m.width.into(),
            height: m.height.into(),
            is_primary: m.primary,
            scale: 1.0,
        });
    }
    Ok(found)
}

/// Captures one monitor until dropped.
pub struct X11Capture {
    conn: RustConnection,
    root: Window,
    monitor: MonitorInfo,
    damage: Damage,
    /// The latest pixels and the ones before, without the pointer.
    buffers: [Buffer; 2],
    latest: usize,
    cursor: Option<GetCursorImageReply>,
    pointer: (i16, i16),
    interval: Duration,
    due: Instant,
    compared: Instant,
    /// Something was drawn that XDamage did not report: compare every time.
    distrust_damage: bool,
    first: bool,
}

impl X11Capture {
    pub fn start(monitor: &MonitorInfo, fps: u32) -> AppResult<Self> {
        let (conn, screen) = connect()?;
        conn.randr_query_version(1, 5).x11("RandR")?.reply().x11("RandR")?;
        conn.xfixes_query_version(5, 0).x11("XFixes")?.reply().x11("XFixes")?;
        conn.damage_query_version(1, 1).x11("Damage")?.reply().x11("Damage")?;
        let setup = conn.setup();
        let root = setup.roots[screen].root;
        let depth = setup.roots[screen].root_depth;
        let bits = setup.pixmap_formats.iter().find(|f| f.depth == depth).map(|f| f.bits_per_pixel);
        if !matches!(depth, 24 | 32) || bits != Some(32) || setup.image_byte_order != ImageOrder::LSB_FIRST {
            return Err(AppError::Platform(format!("screens with {depth}-bit colour cannot be shared")));
        }
        let damage = conn.generate_id().x11("Damage")?;
        conn.damage_create(damage, root, ReportLevel::NON_EMPTY).x11("Damage")?.check().x11("Damage")?;
        conn.xfixes_select_cursor_input(root, CursorNotifyMask::DISPLAY_CURSOR).x11("pointer")?;
        let changes = NotifyMask::SCREEN_CHANGE | NotifyMask::CRTC_CHANGE | NotifyMask::OUTPUT_CHANGE;
        conn.randr_select_input(root, changes).x11("RandR")?;
        let size = monitor.width as usize * monitor.height as usize * 4;
        let buffers = [Buffer::new(&conn, size), Buffer::new(&conn, size)];
        if !buffers.iter().all(Buffer::is_shared) {
            tracing::warn!("no shared memory with the X server; capture is slower");
        }
        let now = Instant::now();
        Ok(Self {
            conn,
            root,
            monitor: monitor.clone(),
            damage,
            buffers,
            latest: 0,
            cursor: None,
            pointer: (0, 0),
            interval: Duration::from_secs(1) / fps.max(1),
            due: now,
            compared: now,
            distrust_damage: false,
            first: true,
        })
    }

    /// Waits for the next frame's time; true when the screen changed and `picture` now
    /// shows it.
    pub fn next(&mut self, picture: &mut I420) -> Result<bool, CaptureEnd> {
        let now = Instant::now();
        sleep(self.due.saturating_duration_since(now));
        self.due = (self.due + self.interval).max(now);

        let (mut damaged, mut pointer_changed) = self.events()?;
        damaged |= self.first;
        pointer_changed |= self.first;
        let compare = !damaged && (self.distrust_damage || self.compared.elapsed() >= COMPARE_EVERY);
        let mut changed = damaged;
        if damaged || compare {
            // Cleared before the pixels are read: what is drawn after that is news again.
            self.conn.damage_subtract(self.damage, x11rb::NONE, x11rb::NONE).map_err(failed)?;
            let next = 1 - self.latest;
            let at = (self.monitor.x as i16, self.monitor.y as i16);
            let size = (self.monitor.width as u16, self.monitor.height as u16);
            if let Err(e) = self.buffers[next].grab(&self.conn, self.root, at, size) {
                // The usual cause: the screen shrank and the area is outside of it.
                self.check_monitor()?;
                return Err(failed(e));
            }
            self.compared = Instant::now();
            if compare {
                changed = self.buffers[0].pixels() != self.buffers[1].pixels();
                if changed && !self.distrust_damage {
                    let (reported, moved) = self.events()?;
                    pointer_changed |= moved;
                    if !reported {
                        tracing::info!("drawing is not reported by XDamage here; comparing pictures instead");
                        self.distrust_damage = true;
                    }
                }
            }
            if changed {
                self.latest = next;
            }
        }

        let p = self.conn.query_pointer(self.root).map_err(failed)?.reply().map_err(failed)?;
        let moved = std::mem::replace(&mut self.pointer, (p.root_x, p.root_y)) != self.pointer;
        if !(changed || pointer_changed || moved) {
            return Ok(false);
        }
        if pointer_changed {
            // The pointer is a detail: go on without it when it cannot be read.
            self.cursor = self.conn.xfixes_get_cursor_image().ok().and_then(|c| c.reply().ok());
        }
        self.first = false;
        self.draw(picture);
        Ok(true)
    }

    /// Reads what the X server reported: whether something was drawn, and whether the
    /// pointer looks different.
    fn events(&mut self) -> Result<(bool, bool), CaptureEnd> {
        let (mut damaged, mut pointer, mut layout) = (false, false, false);
        while let Some(event) = self.conn.poll_for_event().map_err(failed)? {
            match event {
                Event::DamageNotify(_) => damaged = true,
                Event::XfixesCursorNotify(_) => pointer = true,
                Event::RandrNotify(_) | Event::RandrScreenChangeNotify(_) => layout = true,
                _ => {}
            }
        }
        if layout {
            self.check_monitor()?;
        }
        Ok((damaged, pointer))
    }

    /// Ends the capture when the monitor is gone or not where it was.
    fn check_monitor(&self) -> Result<(), CaptureEnd> {
        let monitors = list(&self.conn, self.root).map_err(failed)?;
        let place = |m: &MonitorInfo| (m.x, m.y, m.width, m.height);
        match monitors.iter().find(|m| m.id == self.monitor.id) {
            None => Err(CaptureEnd::MonitorDisconnected),
            Some(m) if place(m) != place(&self.monitor) => Err(CaptureEnd::Changed),
            Some(_) => Ok(()),
        }
    }

    /// Converts the latest pixels with the pointer on top, then takes the pointer off
    /// again: the next comparison is with the bare screen.
    fn draw(&mut self, picture: &mut I420) {
        let (width, height) = (self.monitor.width as usize, self.monitor.height as usize);
        let origin = (self.monitor.x, self.monitor.y);
        let data = self.buffers[self.latest].pixels_mut();
        let covered = match &self.cursor {
            Some(cursor) => blend(cursor, self.pointer, origin, data, width, height),
            None => Vec::new(),
        };
        picture.fill(&Pixels { data, stride: width * 4, width, height, red_first: false });
        for (at, pixel) in covered {
            data[at..at + 4].copy_from_slice(&pixel);
        }
    }
}

fn failed(e: impl Display) -> CaptureEnd {
    CaptureEnd::Failed(format!("X11 capture: {e}"))
}

/// Draws the pointer (premultiplied ARGB) at `pointer`; returns the pixels it covered.
fn blend(
    cursor: &GetCursorImageReply,
    pointer: (i16, i16),
    origin: (i32, i32),
    data: &mut [u8],
    width: usize,
    height: usize,
) -> Vec<(usize, [u8; 4])> {
    let left = i32::from(pointer.0) - i32::from(cursor.xhot) - origin.0;
    let top = i32::from(pointer.1) - i32::from(cursor.yhot) - origin.1;
    let mut covered = Vec::new();
    for (n, argb) in cursor.cursor_image.iter().enumerate() {
        let (column, row) = (n % usize::from(cursor.width.max(1)), n / usize::from(cursor.width.max(1)));
        let (x, y) = (left + column as i32, top + row as i32);
        let alpha = argb >> 24;
        if alpha == 0 || x < 0 || y < 0 || x as usize >= width || y as usize >= height {
            continue;
        }
        let at = (y as usize * width + x as usize) * 4;
        let mut old = [0; 4];
        old.copy_from_slice(&data[at..at + 4]);
        covered.push((at, old));
        for (c, over) in argb.to_le_bytes().into_iter().take(3).enumerate() {
            let under = u32::from(old[c]) * (255 - alpha) / 255;
            data[at + c] = (u32::from(over) + under).min(255) as u8;
        }
    }
    covered
}

mod buffer {
    //! Memory the X server puts the pixels into.

    use std::os::fd::{AsRawFd, OwnedFd};

    use x11rb::protocol::shm::{ConnectionExt as _, Seg};
    use x11rb::protocol::xproto::ImageFormat;

    use super::*;

    pub enum Buffer {
        Shared(Shared),
        Plain(Vec<u8>),
    }

    /// Memory shared with the X server (MIT-SHM 1.2). The server lets go of its side with
    /// the connection.
    pub struct Shared {
        segment: Seg,
        start: *mut u8,
        len: usize,
    }

    // SAFETY: the mapping belongs to this value alone.
    unsafe impl Send for Shared {}

    impl Buffer {
        pub fn new(conn: &RustConnection, len: usize) -> Self {
            match Shared::new(conn, len) {
                Ok(shared) => Buffer::Shared(shared),
                Err(e) => {
                    tracing::debug!("MIT-SHM: {e}");
                    Buffer::Plain(vec![0; len])
                }
            }
        }

        pub fn is_shared(&self) -> bool {
            matches!(self, Buffer::Shared(_))
        }

        pub fn pixels(&self) -> &[u8] {
            match self {
                // SAFETY: mapped for `len` bytes until dropped. The server writes only
                // while `grab`, which needs `&mut self`, waits for it.
                Buffer::Shared(s) => unsafe { std::slice::from_raw_parts(s.start, s.len) },
                Buffer::Plain(data) => data,
            }
        }

        pub fn pixels_mut(&mut self) -> &mut [u8] {
            match self {
                // SAFETY: as above, and borrowed exclusively.
                Buffer::Shared(s) => unsafe { std::slice::from_raw_parts_mut(s.start, s.len) },
                Buffer::Plain(data) => data,
            }
        }

        pub fn grab(
            &mut self,
            conn: &RustConnection,
            root: Window,
            (x, y): (i16, i16),
            (width, height): (u16, u16),
        ) -> AppResult<()> {
            match self {
                Buffer::Shared(s) => {
                    let format = ImageFormat::Z_PIXMAP.into();
                    conn.shm_get_image(root, x, y, width, height, ALL_PLANES, format, s.segment, 0)
                        .x11("screen")?
                        .reply()
                        .x11("screen")?;
                }
                Buffer::Plain(data) => {
                    let image = conn
                        .get_image(ImageFormat::Z_PIXMAP, root, x, y, width, height, ALL_PLANES)
                        .x11("screen")?
                        .reply()
                        .x11("screen")?;
                    if image.data.len() != data.len() {
                        return Err(AppError::Platform("the X server sent a picture of another size".into()));
                    }
                    *data = image.data;
                }
            }
            Ok(())
        }
    }

    impl Shared {
        fn new(conn: &RustConnection, len: usize) -> AppResult<Self> {
            let version = conn.shm_query_version().x11("SHM")?.reply().x11("SHM")?;
            if (version.major_version, version.minor_version) < (1, 2) {
                return Err(AppError::Platform("too old".into()));
            }
            let segment = conn.generate_id().x11("SHM")?;
            let size = u32::try_from(len).x11("SHM size")?;
            let reply = conn.shm_create_segment(segment, size, false).x11("SHM")?.reply().x11("SHM")?;
            let fd: OwnedFd = reply.shm_fd;
            // SAFETY: a new shared mapping of a file descriptor we own, chosen by the
            // kernel; it stays valid after the descriptor is closed.
            let start = unsafe {
                mmap(std::ptr::null_mut(), len, PROT_READ | PROT_WRITE, MAP_SHARED, fd.as_raw_fd(), 0)
            };
            if start as isize == -1 {
                return Err(std::io::Error::last_os_error().into());
            }
            Ok(Self { segment, start: start.cast(), len })
        }
    }

    impl Drop for Shared {
        fn drop(&mut self) {
            // SAFETY: mapped in `new` with this length and not used after this.
            unsafe { munmap(self.start.cast(), self.len) };
        }
    }

    // From the C library, which std links anyway; the values are Linux's own.
    const PROT_READ: i32 = 1;
    const PROT_WRITE: i32 = 2;
    const MAP_SHARED: i32 = 1;

    unsafe extern "C" {
        fn mmap(
            address: *mut std::ffi::c_void,
            length: usize,
            protection: i32,
            flags: i32,
            fd: i32,
            offset: i64,
        ) -> *mut std::ffi::c_void;
        fn munmap(address: *mut std::ffi::c_void, length: usize) -> i32;
    }
}

/// These need an X server (CI runs them under Xvfb) and are skipped without one.
#[cfg(test)]
mod tests {
    use x11rb::protocol::xproto::{ChangeWindowAttributesAux, CreateWindowAux, WindowClass};
    use x11rb::wrapper::ConnectionExt as _;

    use super::*;

    fn luma_at(picture: &I420, x: usize, y: usize) -> u8 {
        picture.data[y * picture.width + x]
    }

    #[test]
    fn shows_windows_and_the_pointer_and_rests_while_nothing_changes() {
        if !crate::linux::on_x11() {
            return;
        }
        let monitor = monitors().unwrap().remove(0);
        let (conn, screen) = connect().unwrap();
        let root = conn.setup().roots[screen].root;
        let window = conn.generate_id().unwrap();
        let colours = CreateWindowAux::new().background_pixel(0x00ff_ffff).override_redirect(1);
        conn.create_window(0, window, root, 40, 60, 200, 100, 0, WindowClass::INPUT_OUTPUT, 0, &colours).unwrap();
        conn.map_window(window).unwrap();
        conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, 500, 500).unwrap();
        conn.sync().unwrap();

        let mut capture = X11Capture::start(&monitor, 60).unwrap();
        assert!(capture.buffers.iter().all(Buffer::is_shared));
        let mut picture = I420::new(monitor.width as usize & !1, monitor.height as usize & !1);
        assert!(capture.next(&mut picture).unwrap());
        assert_eq!(luma_at(&picture, 140, 110), 235);

        // Whatever else was going on settles, then nothing is reported.
        let mut quiet = 0;
        for _ in 0..120 {
            quiet = if capture.next(&mut picture).unwrap() { 0 } else { quiet + 1 };
        }
        assert!(quiet >= 30, "{quiet}");

        conn.change_window_attributes(window, &ChangeWindowAttributesAux::new().background_pixel(0)).unwrap();
        conn.clear_area(false, window, 0, 0, 0, 0).unwrap();
        conn.sync().unwrap();
        let shown = (0..30).any(|_| capture.next(&mut picture).unwrap() && luma_at(&picture, 140, 110) == 16);
        assert!(shown && !capture.distrust_damage);

        // The pointer is part of the picture, but not of what is compared.
        let before = picture.clone();
        conn.warp_pointer(x11rb::NONE, root, 0, 0, 0, 0, 140, 110).unwrap();
        conn.sync().unwrap();
        assert!((0..30).any(|_| capture.next(&mut picture).unwrap()));
        assert!(capture.cursor.as_ref().is_some_and(|c| c.cursor_image.iter().any(|p| p >> 24 != 0)));
        assert_ne!(before, picture);
        let at = (110 * monitor.width as usize + 140) * 4;
        assert_eq!(capture.buffers[capture.latest].pixels()[at..at + 3], [0, 0, 0]);
    }
}
