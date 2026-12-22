// Ported from Ghostty (MIT), src/terminal/kitty/graphics_exec.zig and
// graphics_image.zig at 573c4a2.

//! Running kitty graphics commands against the terminal (Ghostty's
//! `execute`): the APC capture, transmit, display, delete and query, and
//! the replies. See [`crate::kitty`] for what is supported.

use std::io::{Read, Seek, SeekFrom};

use crate::kitty::command::{
    self, Action, Command, Delete, DeleteWhat, Display, Medium, Quiet, Response, Transmission,
};
use crate::kitty::storage::Loading;
use crate::kitty::{
    Format, KittyGraphics, KittyImage, KittyLocation, KittyPlacement, MAX_APC_BYTES, MAX_DIMENSION,
    MAX_IMAGE_BYTES,
};

use super::{Core, Terminal};

/// The APC being received.
#[derive(Debug, Default)]
pub(crate) enum Apc {
    #[default]
    Idle,
    /// Started; the first byte says which protocol.
    Start,
    /// A kitty graphics command (`G`), its bytes after the `G`.
    Kitty(Vec<u8>),
    /// Another protocol, or a command over [`MAX_APC_BYTES`]: dropped.
    Skip,
}

impl Apc {
    pub(crate) fn memory_bytes(&self) -> usize {
        match self {
            Apc::Kitty(buf) => buf.capacity(),
            _ => 0,
        }
    }
}

/// Why an image did not load; the text is Ghostty's reply.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum LoadError {
    OutOfMemory,
    InvalidData,
    FilePathTooLong,
    TemporaryFileNotInTempDir,
    TemporaryFileNotNamedCorrectly,
    UnsupportedFormat,
    UnsupportedMedium,
    DecompressionUnsupported,
    DimensionsRequired,
    DimensionsTooLarge,
}

impl LoadError {
    fn message(self) -> &'static str {
        match self {
            LoadError::OutOfMemory => "ENOMEM: out of memory",
            LoadError::InvalidData => "EINVAL: invalid data",
            LoadError::FilePathTooLong => "EINVAL: file path too long",
            LoadError::TemporaryFileNotInTempDir => "EINVAL: temporary file not in temp dir",
            LoadError::TemporaryFileNotNamedCorrectly => {
                "EINVAL: temporary file not named correctly"
            }
            LoadError::UnsupportedFormat => "EINVAL: unsupported format",
            LoadError::UnsupportedMedium => "EINVAL: unsupported medium",
            LoadError::DecompressionUnsupported => "EINVAL: decompression failed",
            LoadError::DimensionsRequired => "EINVAL: dimensions required",
            LoadError::DimensionsTooLarge => "EINVAL: dimensions too large",
        }
    }
}

/// The longest file path a command may name (kitty's and Claude Code's
/// 3072 bytes, under every platform's limit).
const MAX_PATH_BYTES: usize = 3072;

/// Directories a temporary file (`t=t`) may be in, besides the system's
/// temporary directory (Ghostty's `builtin_temp_dirs`).
const TEMP_DIRS: [&str; 3] = ["/tmp", "/dev/shm", "/private/tmp"];

impl Terminal {
    /// The kitty graphics of the active screen: its images and placements.
    /// Cheap (the image data is shared); read it again when
    /// [`Terminal::kitty_generation`] changes.
    pub fn kitty_graphics(&self) -> KittyGraphics {
        self.core.screen.kitty.snapshot()
    }

    /// Changes whenever the active screen's images or placements do, and
    /// when the screens switch to one with other graphics: generations
    /// come from one counter for every screen and terminal, so no two
    /// states share one. 0 for a screen that never had any.
    pub fn kitty_generation(&self) -> u64 {
        self.core.screen.kitty.generation
    }
}

impl Core {
    pub(crate) fn apc_begin(&mut self) {
        self.apc = Apc::Start;
    }

    pub(crate) fn apc_bytes(&mut self, mut bytes: &[u8]) {
        if bytes.is_empty() {
            return;
        }
        if matches!(self.apc, Apc::Start) {
            self.apc = if bytes[0] == b'G' {
                Apc::Kitty(Vec::new())
            } else {
                Apc::Skip
            };
            bytes = &bytes[1..];
        }
        if let Apc::Kitty(buf) = &mut self.apc {
            if buf.len() + bytes.len() > MAX_APC_BYTES {
                self.apc = Apc::Skip;
            } else {
                buf.extend_from_slice(bytes);
            }
        }
    }

    pub(crate) fn apc_finish(&mut self) {
        if let Apc::Kitty(buf) = std::mem::take(&mut self.apc) {
            self.kitty_command(&buf);
        }
    }

    pub(crate) fn apc_cancel(&mut self) {
        self.apc = Apc::Idle;
    }

    fn kitty_command(&mut self, bytes: &[u8]) {
        // A command that does not parse gets no reply (Ghostty logs it).
        let Ok(cmd) = command::parse(bytes) else {
            return;
        };
        if let Some(resp) = self.kitty_execute(&cmd) {
            resp.encode(&mut self.pty_out);
        }
    }

    /// Ghostty's `execute`: the reply to send, if any.
    fn kitty_execute(&mut self, cmd: &Command) -> Option<Response> {
        let mut quiet = cmd.quiet;
        let (id, number, placement) = cmd.identifiers();
        if id > 0 && number > 0 {
            let mut resp = Response::new(id, number, placement);
            resp.message = "EINVAL: image ID and number are mutually exclusive".into();
            return (quiet != Quiet::Failures).then_some(resp);
        }
        let resp = match &cmd.action {
            Action::Query(t) => self.kitty_query(t, &cmd.data),
            Action::Display(d) => self.kitty_display(d),
            Action::Delete(d) => {
                // Every delete abandons a chunked load in progress.
                self.kitty_abandon_load();
                self.kitty_delete(d);
                Response::default()
            }
            Action::Transmit(t) | Action::TransmitDisplay(t, _) => {
                // Only direct data continues a chunked load.
                if self.screen.kitty.loading.is_some() && t.medium != Some(Medium::Direct) {
                    self.kitty_abandon_load();
                }
                // A chunk without q= keeps the first chunk's; one with it
                // sets it for the rest.
                if let Some(loading) = self.screen.kitty.loading.as_mut() {
                    match cmd.quiet {
                        Quiet::No => quiet = loading.quiet,
                        q => loading.quiet = q,
                    }
                }
                self.kitty_transmit(cmd, t)
            }
            Action::Animation {
                image_id,
                image_number,
                placement_id,
            } => {
                let mut resp = Response::new(*image_id, *image_number, *placement_id);
                resp.message = "EINVAL: animation is not supported".into();
                resp
            }
        };
        match quiet {
            Quiet::No => (!resp.empty()).then_some(resp),
            Quiet::Ok => (!resp.ok()).then_some(resp),
            Quiet::Failures => None,
        }
    }

    /// `a=q`: a full load, answered and thrown away.
    fn kitty_query(&mut self, t: &Transmission, data: &[u8]) -> Response {
        if t.image_id == 0 {
            // No id: no reply can name it.
            return Response {
                message: "EINVAL: image ID required".into(),
                ..Response::default()
            };
        }
        let mut resp = Response::new(t.image_id, t.image_number, t.placement_id);
        let loaded = self
            .kitty_load_start(t, data, None, Quiet::No)
            .and_then(complete);
        if let Err(e) = loaded {
            resp.message = e.message().into();
        }
        resp
    }

    /// Starts a load (Ghostty's `LoadingImage.init`).
    fn kitty_load_start(
        &self,
        t: &Transmission,
        data: &[u8],
        display: Option<Display>,
        quiet: Quiet,
    ) -> Result<Loading, LoadError> {
        let format = t.format.ok_or(LoadError::UnsupportedFormat)?;
        let mut loading = Loading {
            id: t.image_id,
            number: t.image_number,
            implicit_id: false,
            width: t.width,
            height: t.height,
            format,
            data: Vec::new(),
            display,
            quiet,
            response: Response::new(t.image_id, t.image_number, t.placement_id),
        };
        if t.zlib {
            return Err(LoadError::DecompressionUnsupported);
        }
        match t.medium {
            Some(Medium::Direct) => add_data(&mut loading, data)?,
            Some(medium @ (Medium::File | Medium::TemporaryFile)) if self.kitty_files => {
                loading.data = read_file(medium, t, data)?;
            }
            _ => return Err(LoadError::UnsupportedMedium),
        }
        Ok(loading)
    }

    /// Drops a chunked load in progress; the image it was replacing goes
    /// too (Ghostty's `abandonLoad`).
    fn kitty_abandon_load(&mut self) {
        if let Some(loading) = self.screen.kitty.loading.take() {
            if let Some(id) = replaced_id(&loading) {
                self.screen.kitty.delete_image(id);
            }
        }
    }

    /// `a=t` and `a=T` (Ghostty's `transmit` and `loadAndAddImage`).
    fn kitty_transmit(&mut self, cmd: &Command, t: &Transmission) -> Response {
        let display = match &cmd.action {
            Action::TransmitDisplay(_, d) => Some(*d),
            _ => None,
        };
        let loading = if let Some(mut loading) = self.screen.kitty.loading.take() {
            // A continuation chunk; it ends the way the load started.
            let mut resp = loading.response.clone();
            if let Err(e) = add_data(&mut loading, &cmd.data) {
                // The load stays in progress; the image it replaces goes.
                if let Some(id) = replaced_id(&loading) {
                    self.screen.kitty.delete_image(id);
                }
                self.screen.kitty.loading = Some(loading);
                resp.message = e.message().into();
                return resp;
            }
            if t.more_chunks {
                self.screen.kitty.loading = Some(loading);
                return Response::default();
            }
            loading
        } else {
            let mut loading = match self.kitty_load_start(t, &cmd.data, display, cmd.quiet) {
                Ok(loading) => loading,
                Err(e) => {
                    if t.image_id > 0 {
                        self.screen.kitty.delete_image(t.image_id);
                    }
                    let mut resp = Response::new(t.image_id, t.image_number, t.placement_id);
                    resp.message = e.message().into();
                    return resp;
                }
            };
            if loading.id == 0 {
                if loading.number > 0 {
                    loading.id = self.screen.kitty.next_image_id(false);
                } else {
                    loading.id = self.screen.kitty.next_image_id(true);
                    loading.implicit_id = true;
                }
            }
            if t.more_chunks {
                self.screen.kitty.loading = Some(Box::new(loading));
                return Response::default();
            }
            Box::new(loading)
        };
        let mut resp = loading.response.clone();
        let replaced = replaced_id(&loading);
        let (implicit, display) = (loading.implicit_id, loading.display);
        let img = match complete(*loading) {
            Ok(img) => img,
            Err(e) => {
                if let Some(id) = replaced {
                    self.screen.kitty.delete_image(id);
                }
                resp.message = e.message().into();
                return resp;
            }
        };
        if let Some(id) = replaced {
            self.screen.kitty.delete_image(id);
        }
        let id = img.id;
        if self.screen.kitty.add_image(img).is_err() {
            resp.message = LoadError::OutOfMemory.message().into();
            return resp;
        }
        if let Some(mut d) = display {
            d.image_id = id;
            d.image_number = 0;
            let mut shown = self.kitty_display(&d);
            // The reply names the image as the program did.
            shown.image_number = resp.image_number;
            resp = shown;
        }
        if implicit {
            return Response::default();
        }
        resp.id = id;
        resp
    }

    /// `a=p`, and the display half of `a=T` (Ghostty's `display`).
    fn kitty_display(&mut self, d: &Display) -> Response {
        if d.image_id == 0 && d.image_number == 0 {
            return Response {
                message: "EINVAL: image ID or number required".into(),
                ..Response::default()
            };
        }
        let mut resp = Response::new(d.image_id, d.image_number, d.placement_id);
        if d.virtual_placement && d.parent_id > 0 {
            resp.message = "EINVAL: virtual placement cannot refer to a parent".into();
            return resp;
        }
        if d.parent_id > 0 {
            resp.message = "EINVAL: relative placements are not supported".into();
            return resp;
        }
        let img = if d.image_id != 0 {
            self.screen.kitty.image(d.image_id)
        } else {
            self.screen.kitty.image_by_number(d.image_number)
        };
        let Some(img) = img.cloned() else {
            resp.message = "ENOENT: image not found".into();
            return resp;
        };
        resp.id = img.id;
        let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
        let location = if d.virtual_placement {
            KittyLocation::Virtual
        } else {
            KittyLocation::Pin {
                row: self.active_row(y).meta().id,
                col: x,
            }
        };
        let cell = self.reports.cell_px;
        let mut p = KittyPlacement {
            image_id: img.id,
            placement_id: d.placement_id,
            location,
            x_offset: d.x_offset,
            y_offset: d.y_offset,
            source_x: d.x,
            source_y: d.y,
            source_width: d.width,
            source_height: d.height,
            columns: d.columns,
            rows: d.rows,
            z: d.z,
        };
        let (ox, oy) = p.cell_offset(cell);
        if cell.0 > 0 {
            p.x_offset = ox;
        }
        if cell.1 > 0 {
            p.y_offset = oy;
        }
        self.kitty_reap();
        self.screen.kitty.add_placement(p);

        if location != KittyLocation::Virtual && !d.cursor_stays {
            // The cursor moves to the cell after the image on its last
            // row, wrapping once at the right edge; at most a screen of
            // scrolling past the bottom of the region.
            let (cols, rows) = p.grid_size(&img, cell);
            let target_x = usize::from(x) + cols as usize;
            let wraps = target_x >= usize::from(self.cols());
            let requested = (rows as usize).saturating_sub(1) + usize::from(wraps);
            let region = self.region;
            let cursor = &self.screen.cursor;
            let before_scroll = if cursor.y >= region.top
                && cursor.y <= region.bottom
                && cursor.x >= region.left
                && cursor.x <= region.right
            {
                usize::from(region.bottom - cursor.y)
            } else {
                0
            };
            let moves = requested.min(before_scroll + usize::from(self.rows()));
            for _ in 0..moves {
                self.index();
            }
            self.screen.cursor.pending_wrap = false;
            self.screen.cursor.x = if wraps {
                0
            } else {
                u16::try_from(target_x).unwrap_or(u16::MAX)
            };
        }
        resp
    }

    /// Placements whose row left the scrollback go (Ghostty reaps these
    /// garbage placements whenever a placement is added; here when enough
    /// were added, see `ImageStorage::reap_due`).
    fn kitty_reap(&mut self) {
        if !self.screen.kitty.reap_due() {
            return;
        }
        let pages = &self.screen.pages;
        self.screen
            .kitty
            .remove_placements(false, |p, _| match p.location {
                KittyLocation::Pin { row, .. } => pages.find_row(row).is_none(),
                KittyLocation::Virtual => false,
            });
    }

    /// A pin placement's cells: `(top, bottom)` as page list rows and
    /// `(left, right)` columns, all inclusive. `None` for a virtual one or
    /// one whose row is gone.
    fn kitty_rect(
        &self,
        p: &KittyPlacement,
        img: &KittyImage,
    ) -> Option<((usize, usize), (u32, u32))> {
        let KittyLocation::Pin { row, col } = p.location else {
            return None;
        };
        let top = self.screen.pages.find_row(row)?;
        let (cols, rows) = p.grid_size(img, self.reports.cell_px);
        let bottom = top + (rows.max(1) as usize) - 1;
        let left = u32::from(col);
        Some(((top, bottom), (left, left + cols.max(1) - 1)))
    }

    /// Removes the pin placements over the active cell `(x, y)`, those
    /// `filter` keeps.
    fn kitty_delete_at(
        &mut self,
        x: u32,
        y: u16,
        free: bool,
        filter: impl Fn(&KittyPlacement) -> bool,
    ) {
        let target = self.screen.pages.scrollback_rows() + usize::from(y);
        let picked = self.kitty_pins(|core, p, img| {
            core.kitty_rect(p, img).is_some_and(|((t, b), (l, r))| {
                t <= target && target <= b && l <= x && x <= r && filter(p)
            })
        });
        self.kitty_remove(&picked, free);
    }

    /// For every placement, whether it is a pin that `select` picks.
    fn kitty_pins(
        &self,
        select: impl Fn(&Core, &KittyPlacement, &KittyImage) -> bool,
    ) -> Vec<bool> {
        let kitty = &self.screen.kitty;
        kitty
            .placements()
            .map(|p| {
                p.location != KittyLocation::Virtual
                    && kitty
                        .image(p.image_id)
                        .is_some_and(|img| select(self, p, img))
            })
            .collect()
    }

    /// Removes the placements `picked` marks (from [`Core::kitty_pins`]).
    fn kitty_remove(&mut self, picked: &[bool], free: bool) {
        if !picked.contains(&true) {
            return;
        }
        let mut it = picked.iter();
        self.screen
            .kitty
            .remove_placements(free, |_, _| it.next().is_some_and(|picked| *picked));
    }

    /// `a=d` (Ghostty's `ImageStorage.delete`).
    fn kitty_delete(&mut self, d: &Delete) {
        let free = d.free;
        match d.what {
            DeleteWhat::All => self.kitty_delete_visible(free),
            DeleteWhat::Id {
                image_id,
                placement_id,
            } => self.screen.kitty.delete_by_id(image_id, placement_id, free),
            DeleteWhat::Newest {
                image_number,
                placement_id,
            } => {
                if let Some(id) = self
                    .screen
                    .kitty
                    .image_by_number(image_number)
                    .map(|i| i.id)
                {
                    self.screen.kitty.delete_by_id(id, placement_id, free);
                }
            }
            DeleteWhat::Cursor => {
                let (x, y) = (self.screen.cursor.x, self.screen.cursor.y);
                self.kitty_delete_at(u32::from(x), y, free, |_| true);
            }
            DeleteWhat::Cell { x, y } | DeleteWhat::CellZ { x, y, .. } => {
                let z = match d.what {
                    DeleteWhat::CellZ { z, .. } => Some(z),
                    _ => None,
                };
                if x == 0 || y == 0 || y > u32::from(self.rows()) {
                    return;
                }
                let y = (y - 1) as u16;
                self.kitty_delete_at(x - 1, y, free, |p| z.is_none_or(|z| p.z == z));
            }
            DeleteWhat::Column(x) => {
                if x == 0 {
                    return;
                }
                let x = x - 1;
                let picked = self.kitty_pins(|core, p, img| {
                    core.kitty_rect(p, img)
                        .is_some_and(|(_, (l, r))| l <= x && x <= r)
                });
                self.kitty_remove(&picked, free);
            }
            DeleteWhat::Row(y) => {
                if y == 0 || y > u32::from(self.rows()) {
                    return;
                }
                let target = self.screen.pages.scrollback_rows() + (y - 1) as usize;
                let picked = self.kitty_pins(|core, p, img| {
                    core.kitty_rect(p, img)
                        .is_some_and(|((t, b), _)| t <= target && target <= b)
                });
                self.kitty_remove(&picked, free);
            }
            DeleteWhat::Z(z) => {
                // Virtual placements are never deleted by z.
                self.screen.kitty.remove_placements(free, |p, _| {
                    p.location != KittyLocation::Virtual && p.z == z
                });
            }
            DeleteWhat::Range { first, last } => {
                if last == 0 || first > last {
                    return;
                }
                let in_range = |id: u32| first <= id && id <= last;
                self.screen
                    .kitty
                    .remove_placements(false, |p, _| in_range(p.image_id));
                if free {
                    for id in self.screen.kitty.image_ids() {
                        if in_range(id) {
                            self.screen.kitty.delete_if_unused(id);
                        }
                    }
                }
            }
            DeleteWhat::Ignored => {}
        }
    }

    /// `d=a` and `d=A`: the pin placements on the screen (virtual ones
    /// are never selected).
    fn kitty_delete_visible(&mut self, free: bool) {
        let first = self.screen.pages.scrollback_rows();
        let picked = self.kitty_pins(|core, p, img| {
            core.kitty_rect(p, img)
                .is_some_and(|((_, bottom), _)| bottom >= first)
        });
        self.kitty_remove(&picked, free);
    }

    /// ED 2 and ED 22: the placements on the screen go, and every image
    /// left without a placement (Ghostty's `clearScreen`). Costs nothing
    /// without images.
    pub(crate) fn kitty_clear_screen(&mut self) {
        if self.screen.kitty.is_empty() {
            return;
        }
        self.kitty_delete_visible(true);
        self.screen.kitty.delete_all_unused();
    }
}

/// The image a load replaces: one sent with an explicit `i=` (Ghostty's
/// `replacedImageId`).
fn replaced_id(loading: &Loading) -> Option<u32> {
    (loading.number == 0 && !loading.implicit_id && loading.id > 0).then_some(loading.id)
}

fn add_data(loading: &mut Loading, data: &[u8]) -> Result<(), LoadError> {
    if loading.data.len() + data.len() > MAX_IMAGE_BYTES {
        return Err(LoadError::InvalidData);
    }
    loading.data.extend_from_slice(data);
    Ok(())
}

/// The size a PNG's header gives, if `data` starts as a PNG.
fn png_size(data: &[u8]) -> Option<(u32, u32)> {
    const SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
    if data.len() < 24 || !data.starts_with(SIGNATURE) || &data[12..16] != b"IHDR" {
        return None;
    }
    let be = |b: &[u8]| u32::from_be_bytes([b[0], b[1], b[2], b[3]]);
    Some((be(&data[16..20]), be(&data[20..24])))
}

/// Ends a load (Ghostty's `LoadingImage.complete`): checks the size and
/// the data. A PNG is checked by its header only; the app decodes it.
fn complete(loading: Loading) -> Result<KittyImage, LoadError> {
    let (width, height) = match loading.format {
        Format::Png => png_size(&loading.data).ok_or(LoadError::InvalidData)?,
        _ => (loading.width, loading.height),
    };
    if width == 0 || height == 0 {
        return Err(LoadError::DimensionsRequired);
    }
    if width > MAX_DIMENSION || height > MAX_DIMENSION {
        return Err(LoadError::DimensionsTooLarge);
    }
    if let Some(bpp) = loading.format.bpp() {
        let expected = width as usize * height as usize * bpp;
        if loading.data.len() != expected {
            return Err(LoadError::InvalidData);
        }
    }
    Ok(KittyImage {
        id: loading.id,
        number: loading.number,
        width,
        height,
        format: loading.format,
        data: loading.data.into(),
        generation: 0,
    })
}

fn is_path_in_dir(dir: &str, path: &str) -> bool {
    !dir.is_empty()
        && path.starts_with(dir)
        && (path.len() == dir.len() || dir.ends_with('/') || path.as_bytes()[dir.len()] == b'/')
}

/// `O_NONBLOCK` from `<fcntl.h>`.
#[cfg(target_vendor = "apple")]
const O_NONBLOCK: i32 = 0x0004;
#[cfg(all(unix, not(target_vendor = "apple")))]
const O_NONBLOCK: i32 = 0o4000;

/// Reads `t=f` and `t=t` data (Ghostty's `readFile`): a regular file,
/// not under `/proc`, `/sys` or `/dev` (but `/dev/shm`), `S` bytes from
/// offset `O` (all of it with no `S`), at most [`MAX_IMAGE_BYTES`]. A
/// temporary file must be in a temporary directory and have
/// `tty-graphics-protocol` in its name; it is deleted after.
#[cfg(unix)]
fn read_file(medium: Medium, t: &Transmission, path: &[u8]) -> Result<Vec<u8>, LoadError> {
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    if path.is_empty() || path.contains(&0) {
        return Err(LoadError::InvalidData);
    }
    if path.len() > MAX_PATH_BYTES {
        return Err(LoadError::FilePathTooLong);
    }
    let path = std::path::Path::new(std::ffi::OsStr::from_bytes(path));
    // Open first; the checks below are on the file that was opened. The open
    // does not wait: a FIFO without a writer and some devices would block.
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(path)
        .map_err(|_| LoadError::InvalidData)?;
    let meta = file.metadata().map_err(|_| LoadError::InvalidData)?;
    if !meta.is_file() {
        return Err(LoadError::InvalidData);
    }
    let real = std::fs::canonicalize(path).map_err(|_| LoadError::InvalidData)?;
    // The name must still lead to the file that was opened.
    let same =
        std::fs::metadata(&real).is_ok_and(|m| m.dev() == meta.dev() && m.ino() == meta.ino());
    let real = real.to_str().ok_or(LoadError::InvalidData)?;
    if !same
        || real.starts_with("/proc/")
        || real.starts_with("/sys/")
        || (real.starts_with("/dev/") && !real.starts_with("/dev/shm/"))
    {
        return Err(LoadError::InvalidData);
    }
    let mut delete = false;
    if medium == Medium::TemporaryFile {
        let system = std::env::temp_dir();
        let system_real = std::fs::canonicalize(&system).ok();
        let in_temp = TEMP_DIRS.iter().any(|d| is_path_in_dir(d, real))
            || system
                .to_str()
                .is_some_and(|d| is_path_in_dir(d.trim_end_matches('/'), real))
            || system_real
                .as_deref()
                .and_then(|d| d.to_str())
                .is_some_and(|d| is_path_in_dir(d, real));
        if !in_temp {
            return Err(LoadError::TemporaryFileNotInTempDir);
        }
        if !real.contains("tty-graphics-protocol") {
            return Err(LoadError::TemporaryFileNotNamedCorrectly);
        }
        delete = true;
    }
    let result = (|| {
        if t.offset > 0 {
            file.seek(SeekFrom::Start(u64::from(t.offset)))
                .map_err(|_| LoadError::InvalidData)?;
        }
        let mut data = Vec::new();
        if t.size > 0 {
            let size = t.size as usize;
            if size > MAX_IMAGE_BYTES {
                return Err(LoadError::InvalidData);
            }
            data.resize(size, 0);
            file.read_exact(&mut data)
                .map_err(|_| LoadError::InvalidData)?;
        } else {
            let limit = MAX_IMAGE_BYTES as u64 + 1;
            (&mut file)
                .take(limit)
                .read_to_end(&mut data)
                .map_err(|_| LoadError::InvalidData)?;
            if data.len() > MAX_IMAGE_BYTES {
                return Err(LoadError::InvalidData);
            }
        }
        Ok(data)
    })();
    if delete {
        std::fs::remove_file(real).ok();
    }
    result
}

#[cfg(not(unix))]
fn read_file(_: Medium, _: &Transmission, _: &[u8]) -> Result<Vec<u8>, LoadError> {
    Err(LoadError::UnsupportedMedium)
}
