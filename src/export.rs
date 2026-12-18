use crate::config::{ImageFormatKind, VideoFormatKind};
use anyhow::{Context, Result, bail};
use image::codecs::bmp::BmpEncoder;
use image::codecs::jpeg::JpegEncoder;
use image::codecs::png::PngEncoder;
use image::codecs::webp::WebPEncoder;
use image::{ExtendedColorType, ImageEncoder, RgbaImage};
use std::fs::{self, File};
use std::io::BufWriter;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};

pub fn export_image(
    image: &RgbaImage,
    path: &Path,
    format: ImageFormatKind,
    quality: u8,
) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)
            .with_context(|| format!("创建输出目录失败: {}", parent.display()))?;
    }
    let file =
        File::create(path).with_context(|| format!("创建图片文件失败: {}", path.display()))?;
    let mut writer = BufWriter::new(file);
    let (width, height) = image.dimensions();

    match format {
        ImageFormatKind::Png => {
            PngEncoder::new(writer)
                .write_image(image.as_raw(), width, height, ExtendedColorType::Rgba8)
                .with_context(|| format!("写入 PNG 失败: {}", path.display()))?;
        }
        ImageFormatKind::Jpeg => {
            let rgb = image_to_rgb(image);
            JpegEncoder::new_with_quality(writer, quality.clamp(1, 100))
                .write_image(rgb.as_raw(), width, height, ExtendedColorType::Rgb8)
                .with_context(|| format!("写入 JPEG 失败: {}", path.display()))?;
        }
        ImageFormatKind::Webp => {
            WebPEncoder::new_lossless(writer)
                .write_image(image.as_raw(), width, height, ExtendedColorType::Rgba8)
                .with_context(|| format!("写入 WebP 失败: {}", path.display()))?;
        }
        ImageFormatKind::Bmp => {
            let rgb = image_to_rgb(image);
            BmpEncoder::new(&mut writer)
                .write_image(rgb.as_raw(), width, height, ExtendedColorType::Rgb8)
                .with_context(|| format!("写入 BMP 失败: {}", path.display()))?;
        }
    }
    Ok(())
}

fn image_to_rgb(image: &RgbaImage) -> image::RgbImage {
    let mut rgb = image::RgbImage::new(image.width(), image.height());
    for (src, dst) in image.pixels().zip(rgb.pixels_mut()) {
        let alpha = src[3] as u16;
        if alpha == 255 || alpha == 0 {
            dst.0 = [src[0], src[1], src[2]];
        } else {
            let blend = |c: u8| ((c as u16 * alpha + 255 * (255 - alpha)) / 255) as u8;
            dst.0 = [blend(src[0]), blend(src[1]), blend(src[2])];
        }
    }
    rgb
}

pub fn prewarm_embedded_ffmpeg() {
    std::thread::spawn(|| {
        if let Err(err) = crate::ffmpeg_bundle::ensure_extracted() {
            log::warn!("prepare embedded ffmpeg failed: {err:#}");
        }
    });
}

pub fn resolve_ffmpeg(configured: &str) -> Result<PathBuf> {
    let configured = configured.trim().trim_matches('"');
    if !configured.is_empty() {
        let path = PathBuf::from(configured);
        if path.is_file() {
            return Ok(path);
        }
        bail!("找不到指定的 FFmpeg：{configured}");
    }

    if let Some(env_path) = std::env::var_os("FFMPEG_PATH") {
        let path = PathBuf::from(env_path);
        if path.is_file() {
            return Ok(path);
        }
    }

    let embedded_error = match crate::ffmpeg_bundle::ensure_extracted() {
        Ok(path) if path.is_file() => return Ok(path),
        Ok(_) => Some("解压后未找到 ffmpeg.exe".to_string()),
        Err(err) => Some(format!("{err:#}")),
    };

    let exe_name = if cfg!(windows) {
        "ffmpeg.exe"
    } else {
        "ffmpeg"
    };
    if let Ok(exe) = std::env::current_exe()
        && let Some(dir) = exe.parent()
    {
        for candidate in [
            dir.join(exe_name),
            dir.join("ffmpeg").join(exe_name),
            dir.join("ffmpeg").join("bin").join(exe_name),
            dir.join("tools").join("ffmpeg").join("bin").join(exe_name),
            dir.join("resources").join("ffmpeg").join(exe_name),
        ] {
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(exe_name);
            if candidate.is_file() {
                return Ok(candidate);
            }
        }
    }

    match embedded_error {
        Some(detail) => bail!(
            "内置 FFmpeg 不可用（{detail}），且未找到外部 FFmpeg。请检查本地应用数据目录写入权限，或在界面指定 ffmpeg.exe 路径"
        ),
        None => bail!(
            "找不到 FFmpeg。请安装 FFmpeg 并加入 PATH，或在「输出与工具」中填写 ffmpeg.exe 的完整路径"
        ),
    }
}

pub fn build_video_encode_args(
    format: VideoFormatKind,
    fps: u32,
    crf: u8,
    width: u32,
    height: u32,
    output_path: &Path,
) -> Vec<String> {
    let even_scale = "scale=trunc(iw/2)*2:trunc(ih/2)*2";
    let mut args: Vec<String> = vec![
        "-y".into(),
        "-hide_banner".into(),
        "-loglevel".into(),
        "error".into(),
        "-f".into(),
        "rawvideo".into(),
        "-pixel_format".into(),
        "rgba".into(),
        "-video_size".into(),
        format!("{width}x{height}"),
        "-framerate".into(),
        fps.max(1).to_string(),
        "-i".into(),
        "pipe:0".into(),
        "-an".into(),
    ];

    match format {
        VideoFormatKind::Mp4H264 => {
            args.extend([
                "-vf".into(),
                even_scale.into(),
                "-c:v".into(),
                "libx264".into(),
                "-preset".into(),
                "veryfast".into(),
                "-crf".into(),
                crf.to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-movflags".into(),
                "+faststart".into(),
            ]);
        }
        VideoFormatKind::Mp4H265 => {
            args.extend([
                "-vf".into(),
                even_scale.into(),
                "-c:v".into(),
                "libx265".into(),
                "-preset".into(),
                "fast".into(),
                "-crf".into(),
                crf.to_string(),
                "-pix_fmt".into(),
                "yuv420p".into(),
                "-tag:v".into(),
                "hvc1".into(),
                "-movflags".into(),
                "+faststart".into(),
                "-x265-params".into(),
                "log-level=error".into(),
            ]);
        }
        VideoFormatKind::WebmVp9 => {
            args.extend([
                "-vf".into(),
                even_scale.into(),
                "-c:v".into(),
                "libvpx-vp9".into(),
                "-b:v".into(),
                "0".into(),
                "-crf".into(),
                crf.min(63).to_string(),
                "-deadline".into(),
                "good".into(),
                "-cpu-used".into(),
                "2".into(),
                "-row-mt".into(),
                "1".into(),
                "-pix_fmt".into(),
                "yuv420p".into(),
            ]);
        }
        VideoFormatKind::Gif => {
            let graph = format!(
                "{even_scale}:flags=lanczos,split[s0][s1];[s0]palettegen=stats_mode=diff[p];[s1][p]paletteuse=dither=bayer:bayer_scale=4"
            );
            args.extend(["-vf".into(), graph, "-loop".into(), "0".into()]);
        }
    }

    args.push(output_path.to_string_lossy().into_owned());
    args
}

pub fn spawn_video_encoder(
    ffmpeg: &Path,
    format: VideoFormatKind,
    fps: u32,
    crf: u8,
    width: u32,
    height: u32,
    output_path: &Path,
) -> Result<Child> {
    let args = build_video_encode_args(format, fps, crf, width, height, output_path);
    let mut command = Command::new(ffmpeg);
    command
        .args(&args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    command
        .spawn()
        .with_context(|| format!("启动 FFmpeg 失败: {}", ffmpeg.display()))
}

pub fn unique_dir(parent: &Path, base: &str) -> PathBuf {
    let first = parent.join(base);
    if !first.exists() {
        return first;
    }
    for n in 2..10_000 {
        let candidate = parent.join(format!("{base}_{n}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{base}_{}", std::process::id()))
}

pub fn unique_file(parent: &Path, stem: &str, extension: &str) -> PathBuf {
    let first = parent.join(format!("{stem}.{extension}"));
    if !first.exists() {
        return first;
    }
    for n in 2..10_000 {
        let candidate = parent.join(format!("{stem}_{n}.{extension}"));
        if !candidate.exists() {
            return candidate;
        }
    }
    parent.join(format!("{stem}_{}.{extension}", std::process::id()))
}

pub fn reveal_in_explorer(path: &Path) -> Result<()> {
    if !path.exists() {
        bail!("路径不存在：{}", path.display());
    }
    #[cfg(target_os = "windows")]
    {
        let arg = if path.is_file() {
            format!("/select,{}", path.display())
        } else {
            path.display().to_string()
        };
        Command::new("explorer.exe")
            .arg(arg)
            .spawn()
            .context("打开资源管理器失败")?;
        return Ok(());
    }
    #[cfg(not(target_os = "windows"))]
    {
        let dir = if path.is_dir() {
            path
        } else {
            path.parent().unwrap_or(path)
        };
        Command::new("xdg-open")
            .arg(dir)
            .spawn()
            .context("打开文件管理器失败")?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vsa_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn exports_every_image_format_and_can_be_decoded() {
        let dir = temp_dir("images");
        let mut image = RgbaImage::new(64, 48);
        for (x, y, px) in image.enumerate_pixels_mut() {
            *px = image::Rgba([(x * 4) as u8, (y * 5) as u8, 140, 255]);
        }
        for format in ImageFormatKind::ALL {
            let path = dir.join(format!("sample.{}", format.extension()));
            export_image(&image, &path, format, 90).unwrap();
            assert!(
                path.metadata().unwrap().len() > 32,
                "{format:?} file too small"
            );
            let decoded = image::open(&path).unwrap();
            assert_eq!(decoded.width(), 64);
            assert_eq!(decoded.height(), 48);
        }
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn gif_export_keeps_extension() {
        assert_eq!(VideoFormatKind::Gif.extension(), "gif");
        assert_eq!(VideoFormatKind::Mp4H265.extension(), "mp4");
        assert_eq!(VideoFormatKind::WebmVp9.extension(), "webm");
    }

    #[test]
    fn video_args_contain_codec_and_output() {
        let out = Path::new("C:/tmp/out.mp4");
        let args = build_video_encode_args(VideoFormatKind::Mp4H264, 15, 23, 1280, 720, out);
        let joined = args.join(" ");
        assert!(joined.contains("-video_size 1280x720"));
        assert!(joined.contains("-framerate 15"));
        assert!(joined.contains("-c:v libx264"));
        assert!(joined.contains("-crf 23"));
        assert!(joined.ends_with("out.mp4"));

        let args = build_video_encode_args(
            VideoFormatKind::WebmVp9,
            10,
            28,
            640,
            480,
            Path::new("x.webm"),
        );
        let joined = args.join(" ");
        assert!(joined.contains("libvpx-vp9"));
        assert!(joined.contains("-b:v 0"));

        let args =
            build_video_encode_args(VideoFormatKind::Gif, 10, 23, 640, 480, Path::new("x.gif"));
        let joined = args.join(" ");
        assert!(joined.contains("palettegen"));
        assert!(joined.contains("paletteuse"));
    }

    #[test]
    fn unique_names_do_not_collide() {
        let dir = temp_dir("unique");
        let a = unique_dir(&dir, "session");
        assert_eq!(a.file_name().unwrap(), "session");
        fs::create_dir_all(&a).unwrap();
        let b = unique_dir(&dir, "session");
        assert_eq!(b.file_name().unwrap(), "session_2");
        let f1 = unique_file(&dir, "shot", "png");
        assert_eq!(f1.file_name().unwrap(), "shot.png");
        fs::write(&f1, b"x").unwrap();
        let f2 = unique_file(&dir, "shot", "png");
        assert_eq!(f2.file_name().unwrap(), "shot_2.png");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "requires FFmpeg on PATH; run with -- --ignored"]
    fn ffmpeg_encodes_a_short_video_from_raw_frames() {
        let dir = temp_dir("video");
        let out = dir.join("clip.mp4");
        let ffmpeg = resolve_ffmpeg("").unwrap();
        let mut child =
            spawn_video_encoder(&ffmpeg, VideoFormatKind::Mp4H264, 10, 23, 64, 48, &out).unwrap();
        {
            use std::io::Write;
            let stdin = child.stdin.as_mut().unwrap();
            for i in 0..10u8 {
                let frame = RgbaImage::from_pixel(64, 48, image::Rgba([i * 20, 80, 200, 255]));
                stdin.write_all(frame.as_raw()).unwrap();
            }
        }
        drop(child.stdin.take());
        let output = child.wait_with_output().unwrap();
        assert!(
            output.status.success(),
            "ffmpeg stderr: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(out.metadata().unwrap().len() > 500);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "requires FFmpeg with libx265/libvpx-vp9; run with -- --ignored"]
    fn ffmpeg_encodes_every_video_format() {
        let dir = temp_dir("video_all_formats");
        let ffmpeg = resolve_ffmpeg("").unwrap();
        for format in VideoFormatKind::ALL {
            let out = dir.join(format!(
                "clip_{}.{}",
                format.short_label().replace(' ', "_"),
                format.extension()
            ));
            let (width, height) = (96u32, 64u32);
            let mut child =
                spawn_video_encoder(&ffmpeg, format, 8, 28, width, height, &out).unwrap();
            {
                use std::io::Write;
                let stdin = child.stdin.as_mut().unwrap();
                for i in 0..8u8 {
                    let frame = RgbaImage::from_pixel(
                        width,
                        height,
                        image::Rgba([i.wrapping_mul(30), 100, 180, 255]),
                    );
                    stdin.write_all(frame.as_raw()).unwrap();
                }
            }
            drop(child.stdin.take());
            let output = child.wait_with_output().unwrap();
            assert!(
                output.status.success(),
                "{format:?} ffmpeg failed: {}",
                String::from_utf8_lossy(&output.stderr)
            );
            let size = out.metadata().unwrap().len();
            assert!(size > 150, "{format:?} output too small: {size} bytes");
        }
        let _ = fs::remove_dir_all(&dir);
    }
}
