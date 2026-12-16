//! Tile-based frame comparison and optional SVT-AV1 encoding via FFmpeg.

use std::fs::{self, DirBuilder};
use std::io::Write;
use std::path::PathBuf;
use std::process::{self, Command, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::screenshot::is_avif;

const MAX_AV1_THREADS: usize = 14;
pub const DEFAULT_FULL_FRAME_THRESHOLD_PCT: f32 = 65.0;

/// Estimate the physical core count and cap SVT-AV1's parallelism.
pub fn av1_encode_thread_budget(logical_cpus: usize) -> usize {
    (logical_cpus / 2).clamp(1, MAX_AV1_THREADS)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameDiff {
    Unchanged,
    Dirty(DirtyRect),
    FullFrame,
}

/// Compare tightly packed RGBA frames and bound the changed tiles, clipping
/// edge tiles to the frame. The threshold is a percentage from 0 to 100.
/// Each buffer must match the supplied dimensions. A zero tile size or invalid
/// threshold requests a full capture when pixels differ.
pub fn compute_dirty_rect(
    prev_rgba: &[u8],
    curr_rgba: &[u8],
    width: u32,
    height: u32,
    tile_size: u32,
    full_frame_threshold_pct: f32,
) -> FrameDiff {
    let Some(stride) = (width as usize).checked_mul(4) else {
        return FrameDiff::FullFrame;
    };
    let frame_bytes = stride.checked_mul(height as usize);
    if frame_bytes != Some(prev_rgba.len()) || prev_rgba.len() != curr_rgba.len() {
        return FrameDiff::FullFrame;
    }
    if prev_rgba == curr_rgba {
        return FrameDiff::Unchanged;
    }
    if tile_size == 0 || !(0.0..=100.0).contains(&full_frame_threshold_pct) {
        return FrameDiff::FullFrame;
    }

    let area = f64::from(width) * f64::from(height);
    let max_area = area * f64::from(full_frame_threshold_pct) / 100.0;
    let (mut left, mut top, mut right, mut bottom) = (width, height, 0, 0);
    for y in (0..height).step_by(tile_size as usize) {
        let tile_bottom = y.saturating_add(tile_size).min(height);
        let rows = y as usize * stride..tile_bottom as usize * stride;
        if prev_rgba[rows.clone()] == curr_rgba[rows] {
            continue;
        }

        for x in (0..width).step_by(tile_size as usize) {
            let tile_right = x.saturating_add(tile_size).min(width);
            let changed = (y..tile_bottom).any(|row| {
                let offset = row as usize * stride;
                let span = offset + x as usize * 4..offset + tile_right as usize * 4;
                prev_rgba[span.clone()] != curr_rgba[span]
            });
            if changed {
                left = left.min(x);
                top = top.min(y);
                right = right.max(tile_right);
                bottom = bottom.max(tile_bottom);
                if f64::from(right - left) * f64::from(bottom - top) > max_area {
                    return FrameDiff::FullFrame;
                }
            }
        }
    }

    FrameDiff::Dirty(DirtyRect {
        x: left,
        y: top,
        width: right - left,
        height: bottom - top,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AvifEncodeOptions {
    pub preset: u8,
    pub crf: u8,
    pub max_threads: usize,
}

impl Default for AvifEncodeOptions {
    fn default() -> Self {
        Self {
            preset: 12,
            crf: 35,
            max_threads: av1_encode_thread_budget(
                std::thread::available_parallelism().map_or(1, usize::from),
            ),
        }
    }
}

/// Encode a single PNG frame. A failed encode leaves format fallback to the caller.
pub fn encode_png_to_avif(png_bytes: &[u8], opts: &AvifEncodeOptions) -> Option<Vec<u8>> {
    if !png_bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        return None;
    }

    let output_dir = EncodeDirectory::create().ok()?;
    let output = output_dir.0.join("frame.avif");
    let preset = opts.preset.to_string();
    let crf = opts.crf.to_string();
    let svt_params = format!("lp={}", opts.max_threads.clamp(1, MAX_AV1_THREADS));
    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-hide_banner",
            "-loglevel",
            "error",
            "-nostdin",
            "-y",
            "-f",
            "png_pipe",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-c:v",
            "libsvtav1",
            "-pix_fmt",
            "yuv420p",
            "-preset",
            &preset,
            "-crf",
            &crf,
            "-svtav1-params",
            &svt_params,
            "-f",
            "avif",
        ])
        .stdin(Stdio::piped())
        .stderr(Stdio::null());

    // FFmpeg's AVIF muxer needs to seek back to finish the ISO BMFF header.
    #[cfg(target_os = "linux")]
    command
        .stdout(fs::File::create(&output).ok()?)
        .arg("/dev/stdout");
    #[cfg(not(target_os = "linux"))]
    command.stdout(Stdio::null()).arg(&output);

    let mut child = command.spawn().ok()?;
    let input_result = child.stdin.take()?.write_all(png_bytes);
    let status = child.wait().ok()?;
    if input_result.is_err() || !status.success() {
        return None;
    }

    let bytes = fs::read(output).ok()?;
    is_avif(&bytes).then_some(bytes)
}

struct EncodeDirectory(PathBuf);

impl EncodeDirectory {
    fn create() -> std::io::Result<Self> {
        static NEXT_ID: AtomicU64 = AtomicU64::new(0);

        let builder = &mut DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        let temp = std::env::temp_dir();
        loop {
            let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
            let path = temp.join(format!("febeco-avif-{}-{id}", process::id()));
            match builder.create(&path) {
                Ok(()) => return Ok(Self(path)),
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => return Err(error),
            }
        }
    }
}

impl Drop for EncodeDirectory {
    fn drop(&mut self) {
        let _ = fs::remove_file(self.0.join("frame.avif"));
        let _ = fs::remove_dir(&self.0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::{engine::general_purpose::STANDARD, Engine as _};

    #[test]
    fn thread_budget_estimates_physical_cores_and_caps_at_14() {
        for (logical, expected) in [
            (0, 1),
            (1, 1),
            (8, 4),
            (27, 13),
            (28, 14),
            (42, 14),
            (usize::MAX, 14),
        ] {
            assert_eq!(av1_encode_thread_budget(logical), expected);
        }
        let opts = AvifEncodeOptions::default();
        assert_eq!((opts.preset, opts.crf), (12, 35));
        assert!((1..=14).contains(&opts.max_threads));
    }

    #[test]
    fn compares_tiles_and_clips_partial_edges() {
        let (width, height) = (10, 9);
        let before = vec![0; (width * height * 4) as usize];
        let mut after = before.clone();
        let compare = |after: &[u8]| {
            compute_dirty_rect(
                &before,
                after,
                width,
                height,
                4,
                DEFAULT_FULL_FRAME_THRESHOLD_PCT,
            )
        };
        assert_eq!(compare(&after), FrameDiff::Unchanged);

        after[((8 * width + 9) * 4 + 3) as usize] = 1;
        assert_eq!(
            compare(&after),
            FrameDiff::Dirty(DirtyRect {
                x: 8,
                y: 8,
                width: 2,
                height: 1
            })
        );
        after[0] = 1;
        assert_eq!(compare(&after), FrameDiff::FullFrame);
        assert_eq!(compare(&after[..after.len() - 4]), FrameDiff::FullFrame);
        assert_eq!(
            compute_dirty_rect(&after, &after, width + 1, height, 4, 65.0),
            FrameDiff::FullFrame
        );
    }

    #[test]
    fn bounding_box_at_threshold_remains_dirty() {
        let before = [0; 80];
        let mut after = before;
        after[0] = 1;
        after[12 * 4] = 1;
        assert_eq!(
            compute_dirty_rect(&before, &after, 20, 1, 1, DEFAULT_FULL_FRAME_THRESHOLD_PCT),
            FrameDiff::Dirty(DirtyRect {
                x: 0,
                y: 0,
                width: 13,
                height: 1
            })
        );
        assert_eq!(
            compute_dirty_rect(&before, &after, 20, 1, 1, 64.9),
            FrameDiff::FullFrame
        );
    }

    #[test]
    fn invalid_png_falls_back() {
        let opts = AvifEncodeOptions::default();
        assert_eq!(encode_png_to_avif(b"invalid", &opts), None);
        assert_eq!(encode_png_to_avif(b"\x89PNG\r\n\x1a\n", &opts), None);
    }

    #[test]
    fn encodes_real_png_when_ffmpeg_supports_svt_avif() {
        let available = |flag, name| {
            Command::new("ffmpeg")
                .args(["-hide_banner", flag])
                .output()
                .is_ok_and(|output| {
                    output.status.success()
                        && String::from_utf8_lossy(&output.stdout)
                            .split_ascii_whitespace()
                            .any(|word| word == name)
                })
        };
        // 64 x 66 RGB PNG.
        let png = STANDARD.decode(concat!(
            "iVBORw0KGgoAAAANSUhEUgAAAEAAAABCCAIAAABow0eCAAAATklEQVR42u3PAQkAAAgDsEczms21hsJgBZbp",
            "ei0CAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgICAgLXLeOG0SWlnY7gAAAAAElFTkSuQmCC"
        )).unwrap();
        let opts = AvifEncodeOptions {
            max_threads: 2,
            ..AvifEncodeOptions::default()
        };
        let encoded = encode_png_to_avif(&png, &opts);
        if !available("-encoders", "libsvtav1") || !available("-muxers", "avif") {
            assert_eq!(encoded, None);
            return;
        }
        let bytes = encoded.expect("FFmpeg with SVT-AV1 and AVIF");
        assert!(is_avif(&bytes));
        assert_eq!(crate::screenshot::dimensions(&bytes), Some((64, 66)));
    }
}
