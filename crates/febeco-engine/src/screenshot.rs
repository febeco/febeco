//! Pure helpers for `screenshot_with_options`.

use std::hash::{DefaultHasher, Hash, Hasher};

use febeco_contracts::{ScreenshotFormat, ScreenshotOptions};
use serde_json::{json, Value};

use crate::avif::DirtyRect;

/// `Page.captureScreenshot` parameters, without any downscaling clip.
pub(crate) fn params(opts: &ScreenshotOptions) -> Value {
    match opts.format {
        // Chrome ignores `quality` for PNG.
        ScreenshotFormat::Png => json!({ "format": "png" }),
        ScreenshotFormat::Jpeg => json!({ "format": "jpeg", "quality": opts.quality.min(100) }),
        ScreenshotFormat::Webp => json!({ "format": "webp", "quality": opts.quality.min(100) }),
    }
}

/// `clip` that shrinks the visible viewport to at most `max_width` image pixels,
/// or `None` if it is narrow enough already. `viewport` is `cssVisualViewport`
/// of `Page.getLayoutMetrics`; `ratio` is the device pixel ratio.
pub(crate) fn downscale_clip(viewport: &Value, ratio: f64, max_width: u32) -> Option<Value> {
    let width = viewport["clientWidth"].as_f64()?;
    let height = viewport["clientHeight"].as_f64()?;
    let native = width * ratio;
    if native <= f64::from(max_width) || height <= 0.0 {
        return None;
    }
    Some(json!({
        "x": viewport["pageX"].as_f64().unwrap_or(0.0),
        "y": viewport["pageY"].as_f64().unwrap_or(0.0),
        "width": width,
        "height": height,
        "scale": f64::from(max_width) / native,
    }))
}

/// Convert a dirty rectangle in device pixels to a CDP viewport in CSS pixels.
pub fn dirty_rect_clip(rect: DirtyRect, ratio: f64) -> Value {
    let ratio = if ratio.is_finite() && ratio > 0.0 {
        ratio
    } else {
        1.0
    };
    json!({
        "x": f64::from(rect.x) / ratio,
        "y": f64::from(rect.y) / ratio,
        "width": f64::from(rect.width) / ratio,
        "height": f64::from(rect.height) / ratio,
        "scale": 1.0,
    })
}

pub(crate) fn frame_hash(bytes: &[u8]) -> u64 {
    let mut hasher = DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// Width and height from the header of a PNG, JPEG, WebP or AVIF image.
pub(crate) fn dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let be16 = |at: usize| Some(u32::from(u16::from_be_bytes(field(bytes, at)?)));
    let le16 = |at: usize| Some(u32::from(u16::from_le_bytes(field(bytes, at)?)));
    let le24 = |at: usize| {
        let [a, b, c] = field(bytes, at)?;
        Some(u32::from_le_bytes([a, b, c, 0]))
    };

    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        let width = u32::from_be_bytes(field(bytes, 16)?);
        return Some((width, u32::from_be_bytes(field(bytes, 20)?)));
    }
    if bytes.starts_with(&[0xff, 0xd8]) {
        let mut at = 2;
        while *bytes.get(at)? == 0xff {
            let marker = *bytes.get(at + 1)?;
            // Start of frame; C4, C8 and CC are other segments in that range.
            if matches!(marker, 0xc0..=0xcf) && !matches!(marker, 0xc4 | 0xc8 | 0xcc) {
                return Some((be16(at + 7)?, be16(at + 5)?));
            }
            at += 2 + be16(at + 2)? as usize;
        }
        return None;
    }
    if bytes.starts_with(b"RIFF") && bytes.get(8..12)? == b"WEBP" {
        return match bytes.get(12..16)? {
            b"VP8 " => Some((le16(26)? & 0x3fff, le16(28)? & 0x3fff)),
            b"VP8L" => {
                let bits = u32::from_le_bytes(field(bytes, 21)?);
                Some(((bits & 0x3fff) + 1, ((bits >> 14) & 0x3fff) + 1))
            }
            b"VP8X" => Some((le24(24)? + 1, le24(27)? + 1)),
            _ => None,
        };
    }
    if is_avif(bytes) {
        return avif_dimensions(bytes);
    }
    None
}

/// Check the ISO BMFF file type box for an AVIF or AVIF sequence brand.
pub fn is_avif(bytes: &[u8]) -> bool {
    let Some(ftyp) = box_payload(bytes, b"ftyp") else {
        return false;
    };
    let is_brand = |brand: &[u8; 4]| matches!(brand, b"avif" | b"avis");
    let Some(compatible) = ftyp.get(8..) else {
        return false;
    };
    let (brands, remainder) = compatible.as_chunks::<4>();
    remainder.is_empty() && (matches!(&ftyp[..4], b"avif" | b"avis") || brands.iter().any(is_brand))
}

fn boxes(mut bytes: &[u8]) -> impl Iterator<Item = ([u8; 4], &[u8])> {
    std::iter::from_fn(move || {
        let kind = field(bytes, 4)?;
        let (size, header_size) = match u32::from_be_bytes(field(bytes, 0)?) {
            0 => (bytes.len(), 8),
            1 => (
                usize::try_from(u64::from_be_bytes(field(bytes, 8)?)).ok()?,
                16,
            ),
            size => (size as usize, 8),
        };
        let (current, rest) = bytes.split_at_checked(size)?;
        let payload = current.get(header_size..)?;
        bytes = rest;
        Some((kind, payload))
    })
}

fn box_payload<'a>(bytes: &'a [u8], kind: &[u8; 4]) -> Option<&'a [u8]> {
    boxes(bytes).find_map(|(name, payload)| (&name == kind).then_some(payload))
}

fn avif_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    let meta = box_payload(bytes, b"meta")?.get(4..)?;
    let properties = box_payload(meta, b"iprp")?;
    let container = box_payload(properties, b"ipco")?;
    let primary = box_payload(meta, b"pitm")?;
    let item_id = match *primary.first()? {
        0 => u32::from(u16::from_be_bytes(field(primary, 4)?)),
        1 => u32::from_be_bytes(field(primary, 4)?),
        _ => return None,
    };
    boxes(properties)
        .filter(|(kind, _)| kind == b"ipma")
        .find_map(|(_, associations)| item_dimensions(associations, item_id, container))
}

fn item_dimensions(mut ipma: &[u8], item_id: u32, container: &[u8]) -> Option<(u32, u32)> {
    let version = *ipma.first()?;
    let wide_index = *ipma.get(3)? & 1 != 0;
    let count = u32::from_be_bytes(field(ipma, 4)?);
    ipma = ipma.get(8..)?;
    for _ in 0..count {
        let (id, id_size) = match version {
            0 => (u32::from(u16::from_be_bytes(field(ipma, 0)?)), 2),
            1 => (u32::from_be_bytes(field(ipma, 0)?), 4),
            _ => return None,
        };
        let (assoc_count, rest) = ipma.get(id_size..)?.split_first()?;
        let index_size = 1 + usize::from(wide_index);
        let (indices, rest) = rest.split_at_checked(usize::from(*assoc_count) * index_size)?;
        ipma = rest;
        if id == item_id {
            return indices.chunks_exact(index_size).find_map(|raw| {
                let index = if wide_index {
                    u16::from_be_bytes(field(raw, 0)?) & 0x7fff
                } else {
                    u16::from(raw[0] & 0x7f)
                };
                let (kind, payload) = boxes(container).nth(usize::from(index.checked_sub(1)?))?;
                if &kind != b"ispe" {
                    return None;
                }
                let width = u32::from_be_bytes(field(payload, 4)?);
                let height = u32::from_be_bytes(field(payload, 8)?);
                (width > 0 && height > 0).then_some((width, height))
            });
        }
    }
    None
}

fn field<const N: usize>(bytes: &[u8], at: usize) -> Option<[u8; N]> {
    bytes.get(at..at.checked_add(N)?)?.try_into().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn options(format: ScreenshotFormat, quality: u8) -> ScreenshotOptions {
        ScreenshotOptions {
            format,
            quality,
            ..ScreenshotOptions::default()
        }
    }

    #[test]
    fn quality_is_sent_for_lossy_formats_only() {
        assert_eq!(
            params(&options(ScreenshotFormat::Png, 10)),
            json!({ "format": "png" })
        );
        assert_eq!(
            params(&options(ScreenshotFormat::Jpeg, 55)),
            json!({ "format": "jpeg", "quality": 55 })
        );
        assert_eq!(
            params(&options(ScreenshotFormat::Webp, 200)),
            json!({ "format": "webp", "quality": 100 })
        );
    }

    #[test]
    fn clip_only_when_wider_than_the_limit() {
        let viewport = json!({ "pageX": 0, "pageY": 300, "clientWidth": 800, "clientHeight": 600 });
        assert_eq!(downscale_clip(&viewport, 1.0, 800), None);
        let clip = downscale_clip(&viewport, 2.0, 400).unwrap();
        assert_eq!(clip["scale"], 0.25);
        assert_eq!(clip["width"], 800.0);
        assert_eq!(clip["y"], 300.0);
        assert_eq!(downscale_clip(&json!({}), 1.0, 10), None);
    }

    #[test]
    fn dirty_clip_converts_device_pixels_to_css_pixels() {
        let rect = DirtyRect {
            x: 9,
            y: 12,
            width: 15,
            height: 18,
        };
        assert_eq!(
            dirty_rect_clip(rect, 1.5),
            json!({ "x": 6.0, "y": 8.0, "width": 10.0, "height": 12.0, "scale": 1.0 })
        );
        assert_eq!(dirty_rect_clip(rect, 0.0), dirty_rect_clip(rect, 1.0));
    }

    #[test]
    fn reads_avif_primary_item_dimensions_and_validates_box_bounds() {
        fn bmff(kind: &[u8; 4], payload: &[u8]) -> Vec<u8> {
            [
                (8 + payload.len() as u32).to_be_bytes().as_slice(),
                kind,
                payload,
            ]
            .concat()
        }

        let ftyp = bmff(b"ftyp", b"mif1\0\0\0\0avif");
        let thumb = bmff(b"ispe", &12u32.to_be_bytes().repeat(3));
        let primary = bmff(b"ispe", &[0, 0, 0, 0, 0, 0, 2, 128, 0, 0, 1, 224]);
        let ipco = bmff(b"ipco", &[thumb, primary].concat());
        let ipma = bmff(
            b"ipma",
            &[0, 0, 0, 0, 0, 0, 0, 2, 0, 1, 1, 1, 0, 2, 1, 0x82],
        );
        let iprp = bmff(b"iprp", &[ipco, ipma].concat());
        let pitm = bmff(b"pitm", &[0, 0, 0, 0, 0, 2]);
        let meta = bmff(b"meta", &[vec![0; 4], pitm, iprp].concat());
        let bytes = [ftyp.clone(), meta].concat();

        assert!(is_avif(&bytes));
        assert_eq!(dimensions(&bytes), Some((640, 480)));
        assert_eq!(dimensions(&bytes[..bytes.len() - 1]), None);
        assert!(!is_avif(&ftyp[..ftyp.len() - 1]));
        assert!(!is_avif(&bmff(b"ftyp", b"mif1avif")));
        assert!(!is_avif(&bmff(b"mdat", &ftyp)));
    }

    #[test]
    fn reads_dimensions_of_each_format() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\x0dIHDR".to_vec();
        png.extend([0, 0, 2, 128, 0, 0, 1, 224]);
        assert_eq!(dimensions(&png), Some((640, 480)));

        // An APP0 segment before the start of frame.
        let jpeg = [
            0xff, 0xd8, 0xff, 0xe0, 0, 4, 0, 0, 0xff, 0xc2, 0, 11, 8, 1, 224, 2, 128,
        ];
        assert_eq!(dimensions(&jpeg), Some((640, 480)));

        let webp =
            |chunk: &[u8], body: &[u8]| [b"RIFF\0\0\0\0WEBP", chunk, &[0u8; 4], body].concat();
        let lossy = [0, 0, 0, 0x9d, 0x01, 0x2a, 0x80, 0x02, 0xe0, 0x01];
        assert_eq!(dimensions(&webp(b"VP8 ", &lossy)), Some((640, 480)));
        let bits = (639u32 | (479 << 14)).to_le_bytes();
        let lossless = [&[0x2f][..], &bits].concat();
        assert_eq!(dimensions(&webp(b"VP8L", &lossless)), Some((640, 480)));
        let extended = [0, 0, 0, 0, 0x7f, 0x02, 0, 0xdf, 0x01, 0];
        assert_eq!(dimensions(&webp(b"VP8X", &extended)), Some((640, 480)));

        assert_eq!(dimensions(b"\x89PNG\r\n\x1a\n"), None);
        assert_eq!(dimensions(b"\xff\xd8\xff"), None);
        assert_eq!(dimensions(b"not an image"), None);
    }
}
