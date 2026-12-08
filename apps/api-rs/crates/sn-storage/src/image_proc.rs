//! 读取图片尺寸和 EXIF，并依照输出预算生成派生图。解码、旋转、缩放与编码都在阻塞线程池内执行。

use crate::{Error, MAX_OBJECT_BYTES, Result};
use bytes::Bytes;
use exif::{In, Tag, Value};
use image::{
    DynamicImage, ImageEncoder, ImageFormat, ImageReader, Limits, imageops::FilterType,
    metadata::Orientation,
};
use serde::{Deserialize, Serialize};
use std::io::Cursor;
use tokio::sync::Semaphore;
use utoipa::ToSchema;

const MAX_SIDE: u32 = 16_384;
const MAX_PIXELS: u64 = 16_777_216;
const MAX_BATCH_PIXELS: u64 = 32_000_000;
static IMAGE_WORKERS: Semaphore = Semaphore::const_new(2);

/// 带方向符号的十进制度经纬度，用于序列化 EXIF 的位置数据。
#[derive(Clone, Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct Gps {
    pub lat: f64,
    pub lng: f64,
}
/// 从图片中取得的可选拍摄信息，缺失的标签无需补默认值。
#[derive(Clone, Serialize, ToSchema, Default)]
#[serde(rename_all = "camelCase")]
pub struct ExifInfo {
    pub make: Option<String>,
    pub model: Option<String>,
    pub software: Option<String>,
    pub date_time: Option<String>,
    pub date_time_original: Option<String>,
    pub gps: Option<Gps>,
}
/// 检查原图得到的格式、像素尺寸与可选 EXIF，供资源入库。
#[derive(Serialize, ToSchema)]
#[serde(rename_all = "camelCase")]
pub struct ImageInfo {
    pub width: u32,
    pub height: u32,
    pub format: String,
    pub exif: Option<ExifInfo>,
}

/// 将指定 EXIF 标签转换为展示文本，缺失时保留空值。
fn text(exif: &exif::Exif, tag: Tag) -> Option<String> {
    let Value::Ascii(values) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    let value = values.first()?;
    Some(
        String::from_utf8_lossy(&value[..value.len().min(1024)])
            .trim_end_matches('\0')
            .trim()
            .to_owned(),
    )
}
/// 将 EXIF 度分秒和方位转换为十进制度，拒绝无效的坐标分量。
fn coordinate(
    exif: &exif::Exif,
    tag: Tag,
    reference: Tag,
    positive: &str,
    negative: &str,
    max: f64,
) -> Option<f64> {
    let Value::Rational(values) = &exif.get_field(tag, In::PRIMARY)?.value else {
        return None;
    };
    let [deg, min, sec] = values.as_slice() else {
        return None;
    };
    if [deg, min, sec].iter().any(|v| v.denom == 0) || min.to_f64() >= 60. || sec.to_f64() >= 60. {
        return None;
    }
    let value = deg.to_f64() + min.to_f64() / 60. + sec.to_f64() / 3600.;
    if value > max {
        return None;
    }
    match text(exif, reference)?.as_str() {
        v if v == positive => Some(value),
        v if v == negative => Some(-value),
        _ => None,
    }
}
/// 从原始容器读取相机信息与方向标记，EXIF 无法解析时允许继续处理图片。
fn metadata(bytes: &[u8]) -> (Option<ExifInfo>, Option<Orientation>) {
    let Ok(exif) = exif::Reader::new().read_from_container(&mut Cursor::new(bytes)) else {
        return (None, None);
    };
    let orientation = exif
        .get_field(Tag::Orientation, In::PRIMARY)
        .and_then(|f| f.value.get_uint(0))
        .and_then(|v| u8::try_from(v).ok())
        .and_then(Orientation::from_exif);
    let lat = coordinate(&exif, Tag::GPSLatitude, Tag::GPSLatitudeRef, "N", "S", 90.);
    let lng = coordinate(
        &exif,
        Tag::GPSLongitude,
        Tag::GPSLongitudeRef,
        "E",
        "W",
        180.,
    );
    (
        Some(ExifInfo {
            make: text(&exif, Tag::Make),
            model: text(&exif, Tag::Model),
            software: text(&exif, Tag::Software),
            date_time: text(&exif, Tag::DateTime),
            date_time_original: text(&exif, Tag::DateTimeOriginal),
            gps: lat.zip(lng).map(|(lat, lng)| Gps { lat, lng }),
        }),
        orientation,
    )
}
/// 为已经识别的格式配置解码限制，供检查和派生共用。
fn reader(bytes: &[u8], format: ImageFormat) -> ImageReader<Cursor<&[u8]>> {
    let mut reader = ImageReader::with_format(Cursor::new(bytes), format);
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_SIDE);
    limits.max_image_height = Some(MAX_SIDE);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    reader
}
/// 校验单边长度和总像素数，限制解码后的内存需求。
fn bounds(w: u32, h: u32) -> Result<()> {
    if w == 0 || h == 0 {
        return Err(Error::Invalid("图片宽高必须大于零"));
    }
    if w > MAX_SIDE || h > MAX_SIDE || u64::from(w) * u64::from(h) > MAX_PIXELS {
        return Err(Error::Limit);
    }
    Ok(())
}
/// 读取并校验图片尺寸，为解码与派生预算提供依据。
fn dimensions(bytes: &[u8]) -> Result<Option<(ImageFormat, u32, u32)>> {
    if bytes.len() > MAX_OBJECT_BYTES {
        return Err(Error::Limit);
    }
    let Ok(
        format @ (ImageFormat::Png
        | ImageFormat::Jpeg
        | ImageFormat::WebP
        | ImageFormat::Gif
        | ImageFormat::Bmp
        | ImageFormat::Ico
        | ImageFormat::Tiff),
    ) = image::guess_format(bytes)
    else {
        return Ok(None);
    };
    match reader(bytes, format).into_dimensions() {
        Ok((w, h)) => {
            bounds(w, h)?;
            Ok(Some((format, w, h)))
        }
        Err(image::ImageError::Limits(_)) => Err(Error::Limit),
        Err(_) => Ok(None),
    }
}
/// 在阻塞线程中检查输入。调用方根据可选结果区分图片与普通文件。
pub async fn inspect_image(bytes: Bytes) -> Result<Option<ImageInfo>> {
    let permit = IMAGE_WORKERS.acquire().await.map_err(|_| Error::Worker)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let Some((format, width, height)) = dimensions(&bytes)? else {
            return Ok(None);
        };
        Ok(Some(ImageInfo {
            width,
            height,
            format: format
                .to_mime_type()
                .trim_start_matches("image/")
                .to_owned(),
            exif: metadata(&bytes).0,
        }))
    })
    .await
    .map_err(|_| Error::Worker)?
}

/// 派生图片支持的编码格式，也决定落库扩展名和媒体类型。
#[derive(Clone, Copy, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum OutputFormat {
    #[default]
    Webp,
    Jpeg,
    Png,
}
impl OutputFormat {
    /// 返回与编码格式匹配的文件扩展名。
    pub fn extension(self) -> &'static str {
        match self {
            Self::Webp => "webp",
            Self::Jpeg => "jpeg",
            Self::Png => "png",
        }
    }
    /// 返回派生文件在存储和 HTTP 响应中使用的 MIME 类型。
    pub fn mime(self) -> &'static str {
        match self {
            Self::Webp => "image/webp",
            Self::Jpeg => "image/jpeg",
            Self::Png => "image/png",
        }
    }
}
/// 控制目标宽高如何作用于原图的纵横比。
#[derive(Clone, Copy, Default, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "lowercase")]
pub enum Fit {
    #[default]
    /// 保持纵横比，将整张原图放入目标矩形。
    Contain,
    /// 保持纵横比填满矩形，从中心裁去超出部分。
    Cover,
    /// 直接缩放为指定宽高，允许纵横比发生变化。
    Fill,
}
/// 单个派生规格，可覆盖默认尺寸、编码格式、缩放方式与质量。
#[derive(Default, Clone, Deserialize, Serialize, ToSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Variant {
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub format: Option<OutputFormat>,
    pub quality: Option<u8>,
    pub fit: Option<Fit>,
}
/// 一次派生任务的默认参数及变体集合，可只指定一边以保持原图比例。
#[derive(Deserialize, Serialize, ToSchema)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct ProcessOptions {
    pub format: OutputFormat,
    pub quality: u8,
    pub auto_rotate: bool,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fit: Fit,
    pub widths: Vec<u32>,
    pub variants: Vec<Variant>,
}
impl ProcessOptions {
    /// 在解码前拒绝过多变体、非法质量和超限的请求尺寸。
    pub fn validate(&self) -> Result<()> {
        if !self.widths.is_empty() && !self.variants.is_empty() {
            return Err(Error::Invalid("widths 和 variants 请选择一项"));
        }
        if self.widths.len().max(self.variants.len()) > 8 {
            return Err(Error::Limit);
        }
        if !(1..=100).contains(&self.quality)
            || self
                .variants
                .iter()
                .filter_map(|v| v.quality)
                .any(|q| !(1..=100).contains(&q))
        {
            return Err(Error::Invalid("quality 须在 1 至 100 之间"));
        }
        let sizes = [self.width, self.height]
            .into_iter()
            .flatten()
            .chain(self.widths.iter().copied())
            .chain(
                self.variants
                    .iter()
                    .flat_map(|v| [v.width, v.height])
                    .flatten(),
            );
        if sizes.into_iter().any(|n| n == 0 || n > MAX_SIDE) {
            return Err(Error::Invalid("输出尺寸无效"));
        }
        Ok(())
    }
}
impl Default for ProcessOptions {
    fn default() -> Self {
        Self {
            format: OutputFormat::Webp,
            quality: 80,
            auto_rotate: true,
            width: None,
            height: None,
            fit: Fit::Contain,
            widths: vec![],
            variants: vec![],
        }
    }
}
/// 编码完成的单个派生图，附带实际输出尺寸和格式以便资源服务登记。
pub struct ProcessedImage {
    pub bytes: Bytes,
    pub format: OutputFormat,
    pub width: u32,
    pub height: u32,
}
/// 按比例计算缺失的一边，保留至少一个像素。
fn scale(value: u32, target: u32, base: u32) -> u32 {
    (u64::from(value) * u64::from(target) / u64::from(base)).clamp(1, u64::from(u32::MAX)) as u32
}
/// 根据原图比例补全目标尺寸，在分配输出图像前校验像素预算。
fn size(w: u32, h: u32, width: Option<u32>, height: Option<u32>, fit: Fit) -> Result<(u32, u32)> {
    if [width, height]
        .into_iter()
        .flatten()
        .any(|v| v == 0 || v > MAX_SIDE)
    {
        return Err(Error::Invalid("输出尺寸无效"));
    }
    let pair = match (width, height) {
        (None, None) => (w, h),
        (Some(x), None) => (x, scale(h, x, w)),
        (None, Some(y)) => (scale(w, y, h), y),
        (Some(x), Some(y)) if matches!(fit, Fit::Contain) => {
            if u64::from(w) * u64::from(y) > u64::from(h) * u64::from(x) {
                (x, scale(h, x, w))
            } else {
                (scale(w, y, h), y)
            }
        }
        (Some(x), Some(y)) => (x, y),
    };
    bounds(pair.0, pair.1)?;
    Ok(pair)
}
/// 根据适配方式对已解码图像缩放或裁剪。
fn resize(source: &DynamicImage, w: u32, h: u32, fit: Fit) -> DynamicImage {
    let (sw, sh) = (source.width(), source.height());
    if matches!(fit, Fit::Cover) {
        let cw = scale(sh, w, h).min(sw);
        let ch = scale(sw, h, w).min(sh);
        return source
            .crop_imm((sw - cw) / 2, (sh - ch) / 2, cw, ch)
            .resize_exact(w, h, FilterType::Lanczos3);
    }
    source.resize_exact(w, h, FilterType::Lanczos3)
}
/// 使用指定编码器写出派生图。PNG 将质量参数映射为压缩级别。
fn encode(image: DynamicImage, format: OutputFormat, quality: u8) -> Result<Bytes> {
    use image::codecs::{
        jpeg::JpegEncoder,
        png::{CompressionType, FilterType as PngFilter, PngEncoder},
    };
    let mut out = Vec::new();
    let (w, h) = (image.width(), image.height());
    match format {
        OutputFormat::Jpeg => JpegEncoder::new_with_quality(&mut out, quality)
            .encode(&image.into_rgb8(), w, h, image::ExtendedColorType::Rgb8)
            .map_err(|_| Error::Invalid("JPEG 编码失败"))?,
        OutputFormat::Png => PngEncoder::new_with_quality(
            &mut out,
            CompressionType::Level(1 + ((u16::from(quality) - 1) * 8 / 99) as u8),
            PngFilter::Adaptive,
        )
        .write_image(&image.into_rgba8(), w, h, image::ExtendedColorType::Rgba8)
        .map_err(|_| Error::Invalid("PNG 编码失败"))?,
        OutputFormat::Webp => {
            let pixels = webp_rust::ImageBuffer {
                width: w as usize,
                height: h as usize,
                rgba: image.into_rgba8().into_raw(),
            };
            let config = webp_rust::LossyEncodingConfig {
                quality: f32::from(quality),
                ..Default::default()
            };
            out = webp_rust::encode_lossy_with_config(&pixels, &config, None)
                .map_err(|_| Error::Invalid("WebP 编码失败"))?;
        }
    }
    if out.len() > MAX_OBJECT_BYTES {
        return Err(Error::Limit);
    }
    Ok(out.into())
}
/// 验证请求后解码一次，按 EXIF 方向和各变体参数生成输出，并限制整批处理量。
pub async fn process_image(bytes: Bytes, options: ProcessOptions) -> Result<Vec<ProcessedImage>> {
    options.validate()?;
    let permit = IMAGE_WORKERS.acquire().await.map_err(|_| Error::Worker)?;
    tokio::task::spawn_blocking(move || {
        let _permit = permit;
        let (format, _, _) = dimensions(&bytes)?.ok_or(Error::Invalid("无法识别图片"))?;
        // 许可随阻塞任务持有，调用方取消等待也不会提前释放解码并发额度。
        let mut source = reader(&bytes, format)
            .decode()
            .map_err(|_| Error::Invalid("无法解码图片"))?;
        if options.auto_rotate
            && let Some(orientation) = metadata(&bytes).1
        {
            source.apply_orientation(orientation);
        }
        let mut variants = options.variants;
        variants.extend(options.widths.into_iter().map(|width| Variant {
            width: Some(width),
            ..Default::default()
        }));
        if variants.is_empty() {
            variants.push(Variant::default());
        }
        let mut total_pixels = 0;
        let mut total_bytes = 0;
        let mut results = Vec::new();
        for variant in variants {
            let quality = variant.quality.unwrap_or(options.quality);
            let format = variant.format.unwrap_or(options.format);
            let fit = variant.fit.unwrap_or(options.fit);
            let (w, h) = size(
                source.width(),
                source.height(),
                variant.width.or(options.width),
                variant.height.or(options.height),
                fit,
            )?;
            total_pixels += u64::from(w) * u64::from(h);
            // 两次单轴重采样之间的中间图也受像素预算限制。
            let intermediate = (u64::from(source.width()) * u64::from(h))
                .max(u64::from(source.height()) * u64::from(w));
            if total_pixels > MAX_BATCH_PIXELS || intermediate > MAX_BATCH_PIXELS {
                return Err(Error::Limit);
            }
            let data = encode(resize(&source, w, h, fit), format, quality)?;
            total_bytes += data.len();
            if total_bytes > MAX_OBJECT_BYTES {
                return Err(Error::Limit);
            }
            results.push(ProcessedImage {
                bytes: data,
                format,
                width: w,
                height: h,
            });
        }
        Ok(results)
    })
    .await
    .map_err(|_| Error::Worker)?
}
