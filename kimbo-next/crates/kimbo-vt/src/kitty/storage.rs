// Ported from Ghostty (MIT), src/terminal/kitty/graphics_storage.zig at
// 573c4a2.

//! One screen's images and placements (Ghostty's `ImageStorage`).

use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use super::command::{Display, Quiet, Response};
use super::{Format, KittyGraphics, KittyImage, KittyLocation, KittyPlacement, STORAGE_LIMIT};

/// Generations count up across every terminal (Ghostty's process-wide
/// `nextGeneration`), so a renderer never sees one twice.
static GENERATION: AtomicU64 = AtomicU64::new(1);

pub(crate) fn next_generation() -> u64 {
    GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// A chunked transmission (`m=1`) in progress.
#[derive(Debug)]
pub(crate) struct Loading {
    pub id: u32,
    pub number: u32,
    /// The id was picked by the terminal (no `i=` and no `I=`): no reply.
    pub implicit_id: bool,
    pub width: u32,
    pub height: u32,
    pub format: Format,
    pub data: Vec<u8>,
    /// `a=T`: the placement to make once the last chunk arrives.
    pub display: Option<Display>,
    pub quiet: Quiet,
    /// The reply, with the first chunk's ids.
    pub response: Response,
}

impl Loading {
    pub(crate) fn memory_bytes(&self) -> usize {
        self.data.capacity()
    }
}

#[derive(Clone, Copy, Debug)]
struct Stored {
    /// For a placement with no program id: the storage's own, so one image
    /// can have many. 0 for a program id.
    internal: u32,
    p: KittyPlacement,
}

/// An image too big for the storage, even after evicting the rest.
#[derive(Debug)]
pub(crate) struct OutOfMemory;

#[derive(Debug)]
pub(crate) struct ImageStorage {
    images: BTreeMap<u32, Arc<KittyImage>>,
    /// Oldest first.
    placements: Vec<Stored>,
    pub loading: Option<Box<Loading>>,
    next_image_id: u32,
    next_internal: u32,
    total_bytes: usize,
    limit: usize,
    /// Changes on every change of images or placements.
    pub generation: u64,
}

impl Default for ImageStorage {
    fn default() -> Self {
        ImageStorage {
            images: BTreeMap::new(),
            placements: Vec::new(),
            loading: None,
            // Ghostty's (and kitty's) first implicit id.
            next_image_id: 2_147_483_647,
            next_internal: 1,
            total_bytes: 0,
            limit: STORAGE_LIMIT,
            generation: 0,
        }
    }
}

impl ImageStorage {
    pub(crate) fn mark(&mut self) {
        self.generation = next_generation();
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.images.is_empty() && self.placements.is_empty() && self.loading.is_none()
    }

    /// Bytes of image data held, a load in progress included.
    pub(crate) fn memory_bytes(&self) -> usize {
        self.total_bytes + self.loading.as_ref().map_or(0, |l| l.memory_bytes())
    }

    #[cfg(test)]
    pub(crate) fn set_limit(&mut self, limit: usize) {
        self.limit = limit;
    }

    /// A free image id (Ghostty's `nextImageId`): from 1 for an image sent
    /// with a number, from the last implicit id on for one sent with
    /// neither id nor number.
    pub(crate) fn next_image_id(&mut self, implicit: bool) -> u32 {
        let mut id = if implicit { self.next_image_id } else { 1 };
        for _ in 0..self.images.len() + 2 {
            if id != 0 && !self.images.contains_key(&id) {
                break;
            }
            id = id.wrapping_add(1);
        }
        if id == 0 {
            id = 1;
        }
        if implicit {
            self.next_image_id = id.wrapping_add(1);
        }
        id
    }

    pub(crate) fn image(&self, id: u32) -> Option<&Arc<KittyImage>> {
        self.images.get(&id)
    }

    /// The newest image sent with number `n`.
    pub(crate) fn image_by_number(&self, n: u32) -> Option<&Arc<KittyImage>> {
        self.images
            .values()
            .filter(|img| img.number == n)
            .max_by_key(|img| img.generation)
    }

    fn placement_count(&self, id: u32) -> usize {
        self.placements
            .iter()
            .filter(|s| s.p.image_id == id)
            .count()
    }

    /// Stores an image, replacing one with the same id (and dropping that
    /// one's placements). Over the byte limit, other images are evicted:
    /// those with no placement first, then the oldest.
    pub(crate) fn add_image(
        &mut self,
        mut img: KittyImage,
    ) -> Result<Arc<KittyImage>, OutOfMemory> {
        let new_len = img.data.len();
        if new_len > self.limit {
            return Err(OutOfMemory);
        }
        let old_len = self.images.get(&img.id).map_or(0, |i| i.data.len());
        let total = self.total_bytes - old_len + new_len;
        if total > self.limit && !self.evict_except(total - self.limit, img.id) {
            return Err(OutOfMemory);
        }
        if let Some(old) = self.images.remove(&img.id) {
            self.placements.retain(|s| s.p.image_id != img.id);
            self.total_bytes -= old.data.len();
        }
        img.generation = next_generation();
        let img = Arc::new(img);
        self.images.insert(img.id, img.clone());
        self.total_bytes += new_len;
        self.mark();
        Ok(img)
    }

    /// Frees at least `req` bytes, never image `keep`. Returns whether it
    /// could.
    fn evict_except(&mut self, req: usize, keep: u32) -> bool {
        let mut freed = 0;
        while freed < req {
            let victim = self
                .images
                .values()
                .filter(|img| img.id != keep)
                .min_by_key(|img| (self.placement_count(img.id) > 0, img.generation, img.id))
                .map(|img| img.id);
            let Some(id) = victim else {
                return false;
            };
            if let Some(img) = self.images.remove(&id) {
                freed += img.data.len();
                self.total_bytes -= img.data.len();
            }
            self.placements.retain(|s| s.p.image_id != id);
            self.mark();
        }
        true
    }

    /// Adds a placement of an image that exists. A program placement id
    /// replaces the image's placement with that id; with none, the image
    /// gets one more placement.
    pub(crate) fn add_placement(&mut self, p: KittyPlacement) {
        debug_assert!(self.images.contains_key(&p.image_id));
        if p.placement_id > 0 {
            if let Some(s) = self.placements.iter_mut().find(|s| {
                s.internal == 0 && s.p.image_id == p.image_id && s.p.placement_id == p.placement_id
            }) {
                s.p = p;
                self.mark();
                return;
            }
            self.placements.push(Stored { internal: 0, p });
        } else {
            let internal = self.next_internal;
            self.next_internal = self.next_internal.wrapping_add(1).max(1);
            self.placements.push(Stored { internal, p });
        }
        self.mark();
    }

    /// Removes the placements `remove` selects. With `free`, an image one
    /// of them showed is freed when it has no placement left. Returns
    /// whether anything changed.
    pub(crate) fn remove_placements(
        &mut self,
        free: bool,
        mut remove: impl FnMut(&KittyPlacement, &KittyImage) -> bool,
    ) -> bool {
        let mut touched = Vec::new();
        let images = &self.images;
        self.placements.retain(|s| {
            let Some(img) = images.get(&s.p.image_id) else {
                return false;
            };
            if remove(&s.p, img) {
                touched.push(s.p.image_id);
                false
            } else {
                true
            }
        });
        let changed = !touched.is_empty();
        if free {
            touched.dedup();
            for id in touched {
                self.delete_if_unused(id);
            }
        }
        if changed {
            self.mark();
        }
        changed
    }

    /// `a=d,d=i` (and `I`): the image's placements, or only placement
    /// `placement_id` of it. An uppercase delete frees the image after,
    /// when that left it with none (and the placement id matched).
    pub(crate) fn delete_by_id(&mut self, image_id: u32, placement_id: u32, free: bool) {
        let before = self.placements.len();
        self.placements.retain(|s| {
            !(s.p.image_id == image_id
                && (placement_id == 0 || (s.internal == 0 && s.p.placement_id == placement_id)))
        });
        let matched = placement_id == 0 || self.placements.len() != before;
        if self.placements.len() != before {
            self.mark();
        }
        if free && matched {
            self.delete_if_unused(image_id);
        }
    }

    /// Frees image `id` if no placement shows it.
    pub(crate) fn delete_if_unused(&mut self, id: u32) {
        if self.placement_count(id) > 0 {
            return;
        }
        if let Some(img) = self.images.remove(&id) {
            self.total_bytes -= img.data.len();
            self.mark();
        }
    }

    /// Frees every image with no placement.
    pub(crate) fn delete_all_unused(&mut self) {
        let ids: Vec<u32> = self.images.keys().copied().collect();
        for id in ids {
            self.delete_if_unused(id);
        }
    }

    /// `a=d,d=I,i=<id>`, for an image a transmission with its id replaces.
    pub(crate) fn delete_image(&mut self, id: u32) {
        self.delete_by_id(id, 0, true);
    }

    /// Ids of every image, for `d=r` range deletes.
    pub(crate) fn image_ids(&self) -> Vec<u32> {
        self.images.keys().copied().collect()
    }

    /// Everything goes (RIS).
    pub(crate) fn clear(&mut self) {
        if self.is_empty() {
            return;
        }
        *self = ImageStorage {
            next_image_id: self.next_image_id,
            next_internal: self.next_internal,
            limit: self.limit,
            ..ImageStorage::default()
        };
        self.mark();
    }

    pub(crate) fn snapshot(&self) -> KittyGraphics {
        KittyGraphics {
            generation: self.generation,
            images: self.images.values().cloned().collect(),
            placements: self.placements.iter().map(|s| s.p).collect(),
        }
    }

    /// Pin placements, for the geometry the deletes and the clears test.
    pub(crate) fn has_pins(&self) -> bool {
        self.placements
            .iter()
            .any(|s| matches!(s.p.location, KittyLocation::Pin { .. }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn image(id: u32, bytes: usize) -> KittyImage {
        KittyImage {
            id,
            number: 0,
            width: 1,
            height: 1,
            format: Format::Png,
            data: vec![0; bytes].into(),
            generation: 0,
        }
    }

    fn virtual_at(image_id: u32, placement_id: u32) -> KittyPlacement {
        KittyPlacement {
            image_id,
            placement_id,
            location: KittyLocation::Virtual,
            x_offset: 0,
            y_offset: 0,
            source_x: 0,
            source_y: 0,
            source_width: 0,
            source_height: 0,
            columns: 0,
            rows: 0,
            z: 0,
        }
    }

    // Ghostty: graphics_storage.zig "storage: add image over limit evicts
    // unused first".
    #[test]
    fn eviction_takes_unused_images_first_then_the_oldest() {
        let mut s = ImageStorage::default();
        s.set_limit(100);
        s.add_image(image(1, 40)).unwrap();
        s.add_image(image(2, 40)).unwrap();
        s.add_placement(virtual_at(1, 0));
        // 3 needs 40 more: image 2 has no placement, so it goes, not 1.
        s.add_image(image(3, 40)).unwrap();
        assert!(s.image(1).is_some());
        assert!(s.image(2).is_none());
        assert_eq!(s.memory_bytes(), 80);
        // Every other image is placed now: the oldest goes.
        s.add_placement(virtual_at(3, 0));
        s.add_image(image(4, 40)).unwrap();
        assert!(s.image(1).is_none(), "the oldest went");
        assert!(s.snapshot().placements.iter().all(|p| p.image_id != 1));
        // Bigger than the whole limit: refused, nothing evicted.
        assert!(s.add_image(image(5, 101)).is_err());
        assert!(s.image(3).is_some() && s.image(4).is_some());
    }

    // Ghostty: "kittygfx retransmit same id removes existing placements".
    #[test]
    fn replacing_an_image_drops_its_placements_and_changes_its_generation() {
        let mut s = ImageStorage::default();
        let first = s.add_image(image(1, 4)).unwrap().generation;
        s.add_placement(virtual_at(1, 0));
        let second = s.add_image(image(1, 4)).unwrap().generation;
        assert_ne!(first, second);
        assert!(s.snapshot().placements.is_empty());
        assert_eq!(s.memory_bytes(), 4);
    }

    // Ghostty: "kittygfx uppercase id delete preserves image when placement
    // does not match".
    #[test]
    fn delete_by_id_with_a_placement_id() {
        let mut s = ImageStorage::default();
        s.add_image(image(1, 4)).unwrap();
        s.add_placement(virtual_at(1, 5));
        s.delete_by_id(1, 9, true);
        assert!(s.image(1).is_some(), "no placement 9: the image stays");
        s.delete_by_id(1, 5, false);
        assert!(s.snapshot().placements.is_empty());
        assert!(s.image(1).is_some(), "lowercase keeps the image");
        s.delete_by_id(1, 0, true);
        assert!(s.image(1).is_none());
        assert_eq!(s.memory_bytes(), 0);
    }

    // Ghostty: "storage: placeholderTarget lookup".
    #[test]
    fn placeholder_target_prefers_program_ids() {
        let mut s = ImageStorage::default();
        s.add_image(image(1, 4)).unwrap();
        s.add_placement(virtual_at(1, 0));
        s.add_placement(virtual_at(1, 7));
        s.add_placement(virtual_at(1, 5));
        let g = s.snapshot();
        assert_eq!(g.placeholder_target(1, 7).unwrap().placement_id, 7);
        assert_eq!(g.placeholder_target(1, 0).unwrap().placement_id, 5);
        assert!(g.placeholder_target(1, 6).is_none());
        assert!(g.placeholder_target(2, 0).is_none());
    }

    // Ghostty: "kittygfx number-based transmission assigns smallest free
    // id" and implicit ids from 2147483647.
    #[test]
    fn next_image_ids() {
        let mut s = ImageStorage::default();
        s.add_image(image(1, 1)).unwrap();
        assert_eq!(s.next_image_id(false), 2);
        assert_eq!(s.next_image_id(true), 2_147_483_647);
        assert_eq!(s.next_image_id(true), 2_147_483_648);
    }
}
