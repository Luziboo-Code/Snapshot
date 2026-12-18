use image::RgbaImage;

pub const DEFAULT_CHANGE_TOLERANCE: u8 = 12;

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
            let dr = (a[0] as i16 - b[0] as i16).abs();
            let dg = (a[1] as i16 - b[1] as i16).abs();
            let db = (a[2] as i16 - b[2] as i16).abs();
            if dr > tol || dg > tol || db > tol {
                changed += 1;
            }
        }
        changed as f32 * 100.0 / total as f32
    }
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
