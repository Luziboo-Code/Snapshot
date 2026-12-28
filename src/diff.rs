use image::RgbaImage;
use std::collections::HashMap;

pub const DEFAULT_CHANGE_TOLERANCE: u8 = 12;
pub const MIN_ADDED_CONTENT_PCT: f32 = 0.05;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ImageRegion {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl ImageRegion {
    pub fn intersect(&self, frame_width: u32, frame_height: u32) -> Option<Self> {
        if self.width == 0
            || self.height == 0
            || frame_width == 0
            || frame_height == 0
            || self.x >= frame_width
            || self.y >= frame_height
        {
            return None;
        }
        let width = (frame_width - self.x).min(self.width);
        let height = (frame_height - self.y).min(self.height);
        (width > 0 && height > 0).then_some(Self {
            x: self.x,
            y: self.y,
            width,
            height,
        })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct FrameSignature {
    pub width: u32,
    pub height: u32,
    pub cols: u32,
    pub rows: u32,
    cells: Vec<[u8; 3]>,
}

impl FrameSignature {
    pub fn from_image(image: &RgbaImage) -> Self {
        Self::from_image_region(image, None)
    }

    pub fn from_image_region(image: &RgbaImage, region: Option<ImageRegion>) -> Self {
        let (frame_width, frame_height) = image.dimensions();
        let (offset_x, offset_y, width, height) =
            match region.and_then(|region| region.intersect(frame_width, frame_height)) {
                Some(region) => (region.x, region.y, region.width, region.height),
                None => (0, 0, frame_width, frame_height),
            };
        let cols = width.clamp(1, 96);
        let rows = height.clamp(1, 96);
        let raw = image.as_raw();
        let mut cells = Vec::with_capacity((cols * rows) as usize);

        for cy in 0..rows {
            let y0 = offset_y + cy * height / rows;
            let y1 = (offset_y + (cy + 1) * height / rows)
                .max(y0 + 1)
                .min(offset_y + height);
            for cx in 0..cols {
                let x0 = offset_x + cx * width / cols;
                let x1 = (offset_x + (cx + 1) * width / cols)
                    .max(x0 + 1)
                    .min(offset_x + width);
                let mut sum = [0u64; 3];
                let mut count = 0u64;
                for y in y0..y1 {
                    let row_start = (y * frame_width + x0) as usize * 4;
                    let row_end = (y * frame_width + x1) as usize * 4;
                    for px in raw[row_start..row_end].chunks_exact(4) {
                        sum[0] += px[0] as u64;
                        sum[1] += px[1] as u64;
                        sum[2] += px[2] as u64;
                        count += 1;
                    }
                }
                let max = count.max(1);
                cells.push([
                    (sum[0] / max) as u8,
                    (sum[1] / max) as u8,
                    (sum[2] / max) as u8,
                ]);
            }
        }

        Self {
            width,
            height,
            cols,
            rows,
            cells,
        }
    }

    pub fn change_ratio(&self, other: &Self, tolerance: u8) -> f32 {
        if self.width != other.width || self.height != other.height {
            return 100.0;
        }
        let total = self.cells.len().min(other.cells.len());
        if total == 0 {
            return 0.0;
        }
        let tol = tolerance as i16;
        let mut changed = 0usize;
        for (a, b) in self.cells.iter().zip(other.cells.iter()) {
            if cell_diff(*a, *b) > tol {
                changed += 1;
            }
        }
        changed as f32 * 100.0 / total as f32
    }

    pub fn added_content_ratio(&self, later: &Self, tolerance: u8) -> Option<f32> {
        if self.width != later.width || self.height != later.height {
            return None;
        }
        let total = self.cells.len().min(later.cells.len());
        if total == 0 {
            return None;
        }
        let background = self.dominant_background();
        let tol = tolerance as i16;
        let mut added = 0usize;
        for (index, (earlier, candidate)) in self
            .cells
            .iter()
            .zip(later.cells.iter())
            .take(total)
            .enumerate()
        {
            if cell_diff(*earlier, *candidate) <= tol {
                continue;
            }
            if self.cell_is_background_like(index, background, tol) {
                added += 1;
            } else {
                return None;
            }
        }
        (added > 0).then_some(added as f32 * 100.0 / total as f32)
    }

    fn dominant_background(&self) -> [u8; 3] {
        let mut buckets: HashMap<(u8, u8, u8), (u32, [u64; 3])> = HashMap::new();
        for cell in &self.cells {
            let key = (cell[0] >> 4, cell[1] >> 4, cell[2] >> 4);
            let entry = buckets.entry(key).or_insert((0, [0; 3]));
            entry.0 += 1;
            entry.1[0] += u64::from(cell[0]);
            entry.1[1] += u64::from(cell[1]);
            entry.1[2] += u64::from(cell[2]);
        }
        let (_, (count, sum)) = buckets
            .into_iter()
            .max_by_key(|(_, (count, _))| *count)
            .unwrap_or(((0, 0, 0), (0, [0; 3])));
        if count == 0 {
            return [0, 0, 0];
        }
        [
            (sum[0] / u64::from(count)) as u8,
            (sum[1] / u64::from(count)) as u8,
            (sum[2] / u64::from(count)) as u8,
        ]
    }

    fn cell_is_background_like(&self, index: usize, background: [u8; 3], tol: i16) -> bool {
        let cell = self.cells[index];
        if cell_diff(cell, background) <= tol {
            return true;
        }
        let cols = self.cols as usize;
        let rows = self.rows as usize;
        if cols < 2 || rows < 2 || index >= self.cells.len() {
            return false;
        }
        let x = index % cols;
        let y = index / cols;
        let mut sum = [0u32; 3];
        let mut count = 0u32;
        let mut add_neighbor = |nx: usize, ny: usize| {
            let neighbor = self.cells[ny * cols + nx];
            sum[0] += u32::from(neighbor[0]);
            sum[1] += u32::from(neighbor[1]);
            sum[2] += u32::from(neighbor[2]);
            count += 1;
        };
        if x > 0 {
            add_neighbor(x - 1, y);
        }
        if x + 1 < cols {
            add_neighbor(x + 1, y);
        }
        if y > 0 {
            add_neighbor(x, y - 1);
        }
        if y + 1 < rows {
            add_neighbor(x, y + 1);
        }
        if count < 2 {
            return false;
        }
        let average = [
            (sum[0] / count) as u8,
            (sum[1] / count) as u8,
            (sum[2] / count) as u8,
        ];
        cell_diff(cell, average) <= tol
    }
}

fn cell_diff(a: [u8; 3], b: [u8; 3]) -> i16 {
    let dr = (i16::from(a[0]) - i16::from(b[0])).abs();
    let dg = (i16::from(a[1]) - i16::from(b[1])).abs();
    let db = (i16::from(a[2]) - i16::from(b[2])).abs();
    dr.max(dg).max(db)
}

pub fn frame_sharpness(image: &RgbaImage, region: Option<ImageRegion>) -> f32 {
    let (frame_width, frame_height) = image.dimensions();
    let (offset_x, offset_y, width, height) =
        match region.and_then(|region| region.intersect(frame_width, frame_height)) {
            Some(region) => (region.x, region.y, region.width, region.height),
            None => (0, 0, frame_width, frame_height),
        };
    if width < 3 || height < 3 {
        return 0.0;
    }
    let stride: u32 = if u64::from(width) * u64::from(height) > 1_200_000 {
        2
    } else {
        1
    };
    if width <= stride * 2 || height <= stride * 2 {
        return 0.0;
    }
    let raw = image.as_raw();
    let gray = |x: u32, y: u32| -> i32 {
        let idx = ((y * frame_width + x) * 4) as usize;
        (i32::from(raw[idx]) * 77 + i32::from(raw[idx + 1]) * 150 + i32::from(raw[idx + 2]) * 29)
            >> 8
    };
    let x_end = offset_x + width - 1;
    let y_end = offset_y + height - 1;
    let mut sum = 0u64;
    let mut count = 0u64;
    let mut y = offset_y + stride;
    while y < y_end {
        let mut x = offset_x + stride;
        while x < x_end {
            let center = gray(x, y);
            let laplacian = 4 * center
                - gray(x - stride, y)
                - gray(x + stride, y)
                - gray(x, y - stride)
                - gray(x, y + stride);
            sum += laplacian.unsigned_abs() as u64;
            count += 1;
            x += stride;
        }
        y += stride;
    }
    if count == 0 {
        0.0
    } else {
        sum as f32 / count as f32
    }
}

pub fn is_significantly_sharper(previous: f32, candidate: f32) -> bool {
    candidate.is_finite() && previous.is_finite() && candidate > previous * 1.10 + 0.35
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};

    fn solid(width: u32, height: u32, color: [u8; 3]) -> RgbaImage {
        RgbaImage::from_pixel(width, height, Rgba([color[0], color[1], color[2], 255]))
    }

    #[test]
    fn identical_frames_have_zero_change() {
        let a = solid(320, 200, [40, 80, 120]);
        let sig_a = FrameSignature::from_image(&a);
        let sig_b = FrameSignature::from_image(&a);
        assert_eq!(sig_a.change_ratio(&sig_b, 12), 0.0);
    }

    #[test]
    fn completely_different_frames_have_full_change() {
        let a = solid(320, 200, [0, 0, 0]);
        let b = solid(320, 200, [255, 255, 255]);
        let ratio =
            FrameSignature::from_image(&a).change_ratio(&FrameSignature::from_image(&b), 12);
        assert!((ratio - 100.0).abs() < 0.01, "ratio was {ratio}");
    }

    #[test]
    fn a_localized_change_is_detected_but_small() {
        let mut b = solid(320, 200, [30, 30, 30]);
        let a = b.clone();
        for y in 60..100 {
            for x in 120..200 {
                b.put_pixel(x, y, Rgba([250, 250, 250, 255]));
            }
        }
        let sig_a = FrameSignature::from_image(&a);
        let sig_b = FrameSignature::from_image(&b);
        let ratio = sig_a.change_ratio(&sig_b, 12);
        assert!(ratio > 1.0, "ratio was {ratio}");
        assert!(ratio < 20.0, "ratio was {ratio}");
        assert_eq!(sig_a.change_ratio(&sig_a, 12), 0.0);
    }

    #[test]
    fn tiny_noise_below_tolerance_is_ignored() {
        let a = solid(200, 100, [100, 100, 100]);
        let b = solid(200, 100, [108, 104, 96]);
        let ratio =
            FrameSignature::from_image(&a).change_ratio(&FrameSignature::from_image(&b), 12);
        assert_eq!(ratio, 0.0);
    }

    #[test]
    fn dimension_change_counts_as_full_change() {
        let a = FrameSignature::from_image(&solid(100, 100, [0, 0, 0]));
        let b = FrameSignature::from_image(&solid(120, 100, [0, 0, 0]));
        assert_eq!(a.change_ratio(&b, 12), 100.0);
    }

    #[test]
    fn region_changes_outside_monitored_area_are_ignored() {
        let a = solid(200, 200, [30, 30, 30]);
        let mut b = a.clone();
        for y in 0..50 {
            for x in 0..50 {
                b.put_pixel(x, y, Rgba([250, 250, 250, 255]));
            }
        }
        let region = Some(ImageRegion {
            x: 100,
            y: 100,
            width: 80,
            height: 80,
        });
        let sig_a = FrameSignature::from_image_region(&a, region);
        let sig_b = FrameSignature::from_image_region(&b, region);
        assert_eq!(sig_a.change_ratio(&sig_b, 12), 0.0);

        for y in 120..160 {
            for x in 120..160 {
                b.put_pixel(x, y, Rgba([250, 250, 250, 255]));
            }
        }
        let sig_c = FrameSignature::from_image_region(&b, region);
        assert!(sig_a.change_ratio(&sig_c, 12) > 5.0);
    }

    #[test]
    fn monitored_region_is_clamped_to_frame() {
        let region = ImageRegion {
            x: 150,
            y: 140,
            width: 200,
            height: 200,
        };
        assert_eq!(
            region.intersect(200, 200),
            Some(ImageRegion {
                x: 150,
                y: 140,
                width: 50,
                height: 60,
            })
        );
        assert_eq!(
            ImageRegion {
                x: 200,
                y: 0,
                width: 10,
                height: 10,
            }
            .intersect(200, 200),
            None
        );
        assert_eq!(
            ImageRegion {
                x: 0,
                y: 0,
                width: 0,
                height: 10,
            }
            .intersect(200, 200),
            None
        );
    }

    #[test]
    fn added_content_is_detected_when_previous_content_is_preserved() {
        let background = solid(320, 200, [245, 245, 245]);
        let mut earlier = background.clone();
        for y in 60..100 {
            for x in 30..70 {
                earlier.put_pixel(x, y, Rgba([30, 30, 30, 255]));
            }
        }
        let mut later = earlier.clone();
        for y in 110..150 {
            for x in 180..260 {
                later.put_pixel(x, y, Rgba([20, 60, 200, 255]));
            }
        }
        let earlier_sig = FrameSignature::from_image(&earlier);
        let later_sig = FrameSignature::from_image(&later);
        let added = earlier_sig
            .added_content_ratio(&later_sig, 12)
            .expect("later frame adds content");
        assert!(added > 1.0, "added was {added}");
        assert!(later_sig.added_content_ratio(&earlier_sig, 12).is_none());
        assert!(earlier_sig.added_content_ratio(&earlier_sig, 12).is_none());
    }

    #[test]
    fn changed_or_removed_previous_content_is_not_more_complete() {
        let background = solid(320, 200, [245, 245, 245]);
        let mut original = background.clone();
        for y in 60..90 {
            for x in 20..60 {
                original.put_pixel(x, y, Rgba([30, 30, 30, 255]));
            }
        }
        for y in 110..140 {
            for x in 20..60 {
                original.put_pixel(x, y, Rgba([30, 30, 30, 255]));
            }
        }
        let original_sig = FrameSignature::from_image(&original);

        let mut moved = background.clone();
        for y in 60..90 {
            for x in 80..120 {
                moved.put_pixel(x, y, Rgba([30, 30, 30, 255]));
            }
        }
        assert!(
            original_sig
                .added_content_ratio(&FrameSignature::from_image(&moved), 12)
                .is_none()
        );

        let mut removed = original.clone();
        for y in 110..140 {
            for x in 20..60 {
                removed.put_pixel(x, y, Rgba([245, 245, 245, 255]));
            }
        }
        assert!(
            original_sig
                .added_content_ratio(&FrameSignature::from_image(&removed), 12)
                .is_none()
        );

        let mut recolored = original.clone();
        for y in 110..140 {
            for x in 20..60 {
                recolored.put_pixel(x, y, Rgba([200, 20, 20, 255]));
            }
        }
        assert!(
            original_sig
                .added_content_ratio(&FrameSignature::from_image(&recolored), 12)
                .is_none()
        );
    }

    #[test]
    fn added_content_works_on_gradient_background() {
        let mut earlier = RgbaImage::new(320, 200);
        for y in 0..200 {
            for x in 0..320 {
                let shade = (x * 255 / 319) as u8;
                earlier.put_pixel(x, y, Rgba([shade, shade, shade, 255]));
            }
        }
        let mut later = earlier.clone();
        for y in 40..80 {
            for x in 40..80 {
                later.put_pixel(x, y, Rgba([250, 20, 20, 255]));
            }
        }
        let earlier_sig = FrameSignature::from_image(&earlier);
        let later_sig = FrameSignature::from_image(&later);
        assert!(earlier_sig.added_content_ratio(&later_sig, 12).is_some());
    }

    #[test]
    fn sharpness_prefers_clear_edges_over_blurred_ones() {
        let mut sharp = RgbaImage::from_pixel(160, 160, Rgba([255, 255, 255, 255]));
        for y in 0..160 {
            for x in 0..160 {
                if ((x / 8) + (y / 8)) % 2 == 0 {
                    sharp.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let blurred = image::imageops::blur(&sharp, 2.5);
        let sharp_score = frame_sharpness(&sharp, None);
        let blurred_score = frame_sharpness(&blurred, None);
        assert!(
            sharp_score > blurred_score * 1.25,
            "sharp={sharp_score} blurred={blurred_score}"
        );
        assert!(is_significantly_sharper(blurred_score, sharp_score));
        assert!(!is_significantly_sharper(sharp_score, blurred_score));
    }

    #[test]
    fn sharpness_uses_only_monitored_region() {
        let mut sharp = RgbaImage::from_pixel(160, 160, Rgba([255, 255, 255, 255]));
        for y in 0..160 {
            for x in 0..160 {
                if ((x / 8) + (y / 8)) % 2 == 0 {
                    sharp.put_pixel(x, y, Rgba([0, 0, 0, 255]));
                }
            }
        }
        let blurred = image::imageops::blur(&sharp, 2.5);
        let region = Some(ImageRegion {
            x: 80,
            y: 80,
            width: 60,
            height: 60,
        });
        assert!(frame_sharpness(&sharp, region) > frame_sharpness(&blurred, region) * 1.2);
    }
}
