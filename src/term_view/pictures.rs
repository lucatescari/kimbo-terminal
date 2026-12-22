//! Inline and Kitty images: decoded off the UI thread, placed on their
//! rows.

use super::overlay::OverlayPaint;
use super::row_cache::rgb_to_rgba;
use super::TerminalView;
use crate::engine::{EngineEvent, RenderRow, RowId};
use crate::images::paint::PlacedImage;
use crate::images::{self, Refusal};
use crate::look::cell_font::CellMetrics;
use gpui::prelude::*;
use gpui::{AsyncApp, Bounds, Pixels, Point, WeakEntity};

/// A fallback line as the engine is fed it: plain text, then CR LF.
/// The cell size inline images are laid out in, in logical pixels.
pub(super) fn image_cell(metrics: &CellMetrics) -> (f32, f32) {
    let cell = metrics.cell_size();
    (f32::from(cell.width), f32::from(cell.height))
}

pub(super) fn fallback_bytes(line: &str) -> Vec<u8> {
    let mut out: Vec<u8> = line
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .into_bytes();
    out.extend_from_slice(b"\r\n");
    out
}

impl TerminalView {
    /// The inline images this pane keeps (anchor row, column, cells),
    /// oldest first; an image whose row left the buffer is not listed.
    pub fn images(&self) -> Vec<(RowId, u16, (u16, u16))> {
        if self.images.is_empty() {
            return Vec::new();
        }
        let engine = self.pane.engine();
        let alt = engine.alt_screen();
        let mut list = self.images.list();
        // The other screen's rows do not resolve; they are not gone.
        list.retain(|(id, _, _)| alt || engine.row_y(*id).is_some());
        list
    }

    /// Where inline images were drawn in the last frame.
    pub fn drawn_images(&self) -> Vec<Bounds<Pixels>> {
        self.drawn_images.clone()
    }

    /// Decoded image bytes the pane keeps (and reserves for decodes in
    /// flight).
    pub fn image_bytes(&self) -> usize {
        self.images.bytes() + self.kitty.bytes()
    }

    /// An inline image arrived. Its size comes from the header alone. The
    /// engine fitted it already when it knew the cell size (`fit`);
    /// otherwise an engine hold is answered here, within the frame. The
    /// full decode runs on the background executor. An image Kimbo cannot
    /// draw prints its fallback line where it was (or, with no hold to
    /// answer, at the cursor).
    pub(super) fn inline_image(
        &mut self,
        img: crate::engine::InlineImage,
        fit: Option<images::ImageFit>,
        released: &mut Vec<EngineEvent>,
        cx: &mut Context<Self>,
    ) {
        let args = images::parse_args(&img.args);
        let mut engine = self.pane.engine();
        let (px, cells) = match fit {
            Some(images::ImageFit::Refused) => return,
            Some(images::ImageFit::Placed(placed)) => (placed.px, placed.cells),
            None => {
                let (cols, rows) = engine.size();
                let cell = image_cell(&self.metrics);
                let held = engine.image_hold() == Some(img.token);
                match images::fit(&args, &img.data, img.too_large, cell, cols, rows) {
                    Ok(placed) => {
                        if held {
                            engine.advance_for_image(img.token, placed.cells.1, None);
                            engine.drain_events(released);
                        }
                        (placed.px, placed.cells)
                    }
                    Err(line) => {
                        if held {
                            engine.advance_for_image(img.token, 0, Some(&line));
                        } else {
                            engine.feed(fallback_bytes(&line).as_slice());
                        }
                        engine.drain_events(released);
                        return;
                    }
                }
            }
        };
        // Rows that left meanwhile free their images before this one counts.
        let mut dropped = if engine.alt_screen() {
            Vec::new()
        } else {
            self.images.retain(|id| engine.row_y(id).is_some())
        };
        drop(engine);

        let token = img.token;
        let preserve_aspect = args.preserve_aspect;
        let data = img.data;
        let reserve = data.len();
        let decode_args = args.clone();
        let decoding = cx
            .background_executor()
            .spawn(async move { images::decode(&data, &decode_args) });
        let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
            let result = decoding.await;
            this.update(cx, |view, cx| view.image_decoded(token, &args, result, cx))
                .ok();
        });
        dropped.extend(self.images.place(PlacedImage {
            token,
            anchor: img.anchor,
            col: img.col,
            cells,
            px,
            preserve_aspect,
            image: None,
            decoding: Some(task),
            reserve,
        }));
        for image in dropped {
            cx.drop_image(image, None);
        }
    }

    /// The decode of image `token` finished.
    pub(super) fn image_decoded(
        &mut self,
        token: u64,
        args: &images::ImageArgs,
        result: Result<images::DecodedImage, Refusal>,
        cx: &mut Context<Self>,
    ) {
        match result {
            Ok(decoded) => {
                if let Err(image) = self.images.decoded(token, decoded.rgba, decoded.px) {
                    // Dropped while it decoded.
                    cx.drop_image(image, None);
                    return;
                }
            }
            Err(refusal) => {
                // Measured, then refused (corrupt past its header): the
                // fallback line goes at the cursor.
                if self.images.take(token).is_none() {
                    return;
                }
                let mut engine = self.pane.engine();
                engine.feed(fallback_bytes(&images::fallback_line(args, refusal, None)).as_slice());
                engine.drain_events(&mut self.events);
            }
        }
        if self.visible {
            cx.notify();
        }
    }

    /// Starts the decodes of the kitty images a placement shows, that have
    /// no pixels yet and that fit the pane's budget, on the background
    /// executor. Every frame asks again, so an image that waits starts once
    /// there is room.
    pub(super) fn kitty_decode(&mut self, cx: &mut Context<Self>) {
        let wanted = self.kitty.take_wanted();
        for image in self.kitty.take_dropped() {
            cx.drop_image(image, None);
        }
        for img in wanted {
            let (id, generation) = (img.id, img.generation);
            let decoding = cx
                .background_executor()
                .spawn(async move { images::kitty::decode(&img) });
            let task = cx.spawn(async move |this: WeakEntity<Self>, cx: &mut AsyncApp| {
                let result = decoding.await;
                this.update(cx, |view, cx| {
                    if let Err(image) = view.kitty.decoded(id, generation, result) {
                        // Dropped while it decoded.
                        cx.drop_image(image, None);
                    } else if view.visible {
                        cx.notify();
                    }
                })
                .ok();
            });
            self.kitty.decoding(id, generation, task);
        }
    }

    /// The decoded images on screen for this frame, at their anchor rows'
    /// current place; none on the other screen.
    pub(super) fn image_overlay(&mut self, origin: Point<Pixels>, overlay: &mut OverlayPaint) {
        if self.images.is_empty() && self.kitty.is_empty() {
            self.drawn_images.clear();
            return;
        }
        let engine = self.pane.engine();
        let mut paints = self.images.paints(
            |id| engine.row_y(id),
            self.drawn_offset,
            self.grid.1,
            origin,
            self.cell_size(),
        );
        if !self.kitty.is_empty() {
            let rows: Vec<&RenderRow> = self.rows.iter().map(|snap| &snap.row).collect();
            let (w, h) = self.metrics.cell_px();
            paints.extend(self.kitty.paints(
                &rows,
                |id| engine.row_y(id),
                self.drawn_offset,
                origin,
                self.cell_size(),
                (u32::from(w), u32::from(h)),
            ));
        }
        drop(engine);
        self.drawn_images = paints
            .iter()
            .map(|p| p.clip.map_or(p.bounds, |c| c.intersect(&p.bounds)))
            .collect();
        let alpha = self.paint_alpha();
        if alpha < 1.0 {
            let mut veil = rgb_to_rgba(self.colors.background);
            veil.a = 1.0 - alpha;
            overlay.image_veil = Some(veil.into());
        }
        overlay.images = paints;
    }
}
