use anyhow::{Context, Result, bail};
use flate2::Compression;
use flate2::write::ZlibEncoder;
use image::{ColorType, ImageFormat};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

const PAGE_SHORT: f32 = 595.28;
const PAGE_LONG: f32 = 841.89;
const PAGE_MARGIN: f32 = 24.0;

struct PdfImage {
    width: u32,
    height: u32,
    color_space: &'static str,
    filter: &'static str,
    data: Vec<u8>,
}

fn load_pdf_image(path: &Path) -> Result<PdfImage> {
    let bytes = fs::read(path).with_context(|| format!("读取图片失败：{}", path.display()))?;
    let decoded = image::load_from_memory(&bytes)
        .with_context(|| format!("解析图片失败：{}", path.display()))?;
    let width = decoded.width();
    let height = decoded.height();
    if width == 0 || height == 0 {
        bail!("图片尺寸无效：{}", path.display());
    }
    let extension = path
        .extension()
        .and_then(|ext| ext.to_str())
        .map(|ext| ext.to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(extension.as_str(), "jpg" | "jpeg")
        && let Some(guess) = image::guess_format(&bytes).ok()
        && guess == ImageFormat::Jpeg
    {
        match decoded.color() {
            ColorType::Rgb8 => {
                return Ok(PdfImage {
                    width,
                    height,
                    color_space: "DeviceRGB",
                    filter: "DCTDecode",
                    data: bytes,
                });
            }
            ColorType::L8 => {
                return Ok(PdfImage {
                    width,
                    height,
                    color_space: "DeviceGray",
                    filter: "DCTDecode",
                    data: bytes,
                });
            }
            _ => {}
        }
    }

    let rgba = decoded.to_rgba8();
    let mut rgb = Vec::with_capacity(width as usize * height as usize * 3);
    for pixel in rgba.pixels() {
        let alpha = u32::from(pixel[3]);
        for channel in 0..3 {
            let value = (u32::from(pixel[channel]) * alpha + 255 * (255 - alpha)) / 255;
            rgb.push(value as u8);
        }
    }
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::new(4));
    encoder.write_all(&rgb).context("压缩 PDF 图片数据失败")?;
    let data = encoder.finish().context("完成 PDF 图片压缩失败")?;
    Ok(PdfImage {
        width,
        height,
        color_space: "DeviceRGB",
        filter: "FlateDecode",
        data,
    })
}

fn write_object(output: &mut Vec<u8>, offsets: &mut [usize], id: u32, body: &[u8]) {
    offsets[id as usize] = output.len();
    output.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
    output.extend_from_slice(body);
    if !body.ends_with(b"\n") {
        output.push(b'\n');
    }
    output.extend_from_slice(b"endobj\n");
}

fn write_stream_object(output: &mut Vec<u8>, id: u32, dictionary: &str, data: &[u8]) {
    output.extend_from_slice(format!("{id} 0 obj\n").as_bytes());
    output.extend_from_slice(dictionary.as_bytes());
    output.extend_from_slice(b"\nstream\n");
    output.extend_from_slice(data);
    output.extend_from_slice(b"\nendstream\nendobj\n");
}

pub fn images_to_pdf(image_paths: &[PathBuf], output_path: &Path) -> Result<usize> {
    if image_paths.is_empty() {
        bail!("没有可整合的图片");
    }
    let images: Vec<PdfImage> = image_paths
        .iter()
        .map(|path| load_pdf_image(path))
        .collect::<Result<Vec<_>>>()?;
    let page_count = images.len();
    let mut next_id: u32 = 3;
    let mut pages = Vec::with_capacity(page_count);
    for image in &images {
        let image_id = next_id;
        let content_id = next_id + 1;
        let page_id = next_id + 2;
        next_id += 3;
        pages.push((page_id, image_id, content_id, image));
    }
    let total_objects = next_id - 1;

    let mut output = Vec::new();
    output.extend_from_slice(b"%PDF-1.4\n%\xE2\xE3\xCF\xD3\n");
    let mut offsets = vec![0usize; total_objects as usize + 1];

    let kids: Vec<String> = pages
        .iter()
        .map(|(page_id, _, _, _)| format!("{page_id} 0 R"))
        .collect();
    write_object(
        &mut output,
        &mut offsets,
        1,
        b"<< /Type /Catalog /Pages 2 0 R >>",
    );
    write_object(
        &mut output,
        &mut offsets,
        2,
        format!(
            "<< /Type /Pages /Kids [{}] /Count {page_count} >>",
            kids.join(" ")
        )
        .as_bytes(),
    );

    for (page_id, image_id, content_id, image) in &pages {
        offsets[*image_id as usize] = output.len();
        let image_dict = format!(
            "<< /Type /XObject /Subtype /Image /Width {} /Height {} /ColorSpace /{} /BitsPerComponent 8 /Filter /{} /Length {} >>",
            image.width,
            image.height,
            image.color_space,
            image.filter,
            image.data.len()
        );
        write_stream_object(&mut output, *image_id, &image_dict, &image.data);

        let landscape = image.width > image.height;
        let (page_width, page_height) = if landscape {
            (PAGE_LONG, PAGE_SHORT)
        } else {
            (PAGE_SHORT, PAGE_LONG)
        };
        let image_w = image.width as f32;
        let image_h = image.height as f32;
        let max_w = (page_width - PAGE_MARGIN * 2.0).max(1.0);
        let max_h = (page_height - PAGE_MARGIN * 2.0).max(1.0);
        let scale = (max_w / image_w).min(max_h / image_h);
        let draw_w = image_w * scale;
        let draw_h = image_h * scale;
        let draw_x = (page_width - draw_w) / 2.0;
        let draw_y = (page_height - draw_h) / 2.0;
        let content =
            format!("q\n{draw_w:.3} 0 0 {draw_h:.3} {draw_x:.3} {draw_y:.3} cm\n/Im0 Do\nQ\n");
        offsets[*content_id as usize] = output.len();
        write_stream_object(
            &mut output,
            *content_id,
            &format!("<< /Length {} >>", content.len()),
            content.as_bytes(),
        );
        write_object(
            &mut output,
            &mut offsets,
            *page_id,
            format!(
                "<< /Type /Page /Parent 2 0 R /MediaBox [0 0 {page_width:.2} {page_height:.2}] /Resources << /XObject << /Im0 {image_id} 0 R >> >> /Contents {content_id} 0 R >>"
            )
            .as_bytes(),
        );
    }

    let xref_offset = output.len();
    output.extend_from_slice(b"xref\n");
    output.extend_from_slice(format!("0 {}\n", total_objects + 1).as_bytes());
    output.extend_from_slice(b"0000000000 65535 f \n");
    for id in 1..=total_objects {
        output.extend_from_slice(format!("{:010} 00000 n \n", offsets[id as usize]).as_bytes());
    }
    output.extend_from_slice(
        format!(
            "trailer\n<< /Size {} /Root 1 0 R >>\nstartxref\n{xref_offset}\n%%EOF\n",
            total_objects + 1
        )
        .as_bytes(),
    );

    if let Some(parent) = output_path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建 PDF 输出目录失败：{}", parent.display()))?;
    }
    fs::write(output_path, output)
        .with_context(|| format!("写入 PDF 失败：{}", output_path.display()))?;
    Ok(page_count)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{Rgba, RgbaImage};
    use std::time::{SystemTime, UNIX_EPOCH};

    fn temp_dir(name: &str) -> PathBuf {
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        std::env::temp_dir().join(format!("vsa_pdf_{name}_{}_{stamp}", std::process::id()))
    }

    #[test]
    fn merges_png_and_jpeg_images_into_multipage_pdf() {
        let dir = temp_dir("merge");
        fs::create_dir_all(&dir).unwrap();
        let png1 = dir.join("a.png");
        let png2 = dir.join("b.png");
        let jpg = dir.join("c.jpg");
        RgbaImage::from_pixel(120, 80, Rgba([30, 120, 200, 255]))
            .save(&png1)
            .unwrap();
        let mut tall = RgbaImage::from_pixel(80, 140, Rgba([250, 250, 250, 0]));
        tall.put_pixel(10, 10, Rgba([10, 20, 30, 255]));
        tall.save(&png2).unwrap();
        image::RgbImage::from_pixel(200, 100, image::Rgb([200, 60, 40]))
            .save(&jpg)
            .unwrap();

        let pdf_path = dir.join("snapshots.pdf");
        let pages = images_to_pdf(&[png1, png2, jpg], &pdf_path).unwrap();
        assert_eq!(pages, 3);
        let bytes = fs::read(&pdf_path).unwrap();
        assert!(bytes.starts_with(b"%PDF-1.4"));
        assert!(bytes.ends_with(b"%%EOF\n"));
        let text = String::from_utf8_lossy(&bytes);
        assert!(text.contains("/Type /Pages /Kids ["));
        assert!(text.contains("/Count 3"));
        assert_eq!(text.matches("/Type /Page ").count(), 3);
        assert!(text.contains("/Filter /FlateDecode"));
        assert!(text.contains("/Filter /DCTDecode"));
        assert!(text.contains("/MediaBox [0 0 595.28 841.89]"));
        assert!(text.contains("/MediaBox [0 0 841.89 595.28]"));
        assert!(text.contains("xref"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn rejects_empty_image_list() {
        let dir = temp_dir("empty");
        fs::create_dir_all(&dir).unwrap();
        assert!(images_to_pdf(&[], &dir.join("x.pdf")).is_err());
        let _ = fs::remove_dir_all(&dir);
    }
}
