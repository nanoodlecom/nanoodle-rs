//! A short loop from a still picture and its depth map: the camera sways,
//! and each pixel travels by its depth.

use super::combine::MP4;
use super::ffmpeg::{ffmpeg, h264_args, read_output, Args, Bits, Encode, TempDir};
use super::picture::{js_round, load_pixels};
use super::png::{encode_png_fast, PngImage};
use super::soundtrack::EVEN;
use super::{bad_setting, media_failed};
use crate::media::bytes_to_data_url;
use crate::stop::{self, Stop};
use crate::values::number;
use crate::{Node, Result};

/// What a step asks for. Values outside their limits are moved to them.
#[derive(Debug, PartialEq)]
pub(super) struct Plan {
    frames: u32,
    fps: u32,
    shift: (f64, f64),
}

impl Plan {
    pub(super) fn from_node(node: &Node) -> Result<Plan> {
        let field = |name: &str| node.fields.get(name).and_then(number);
        let count = |name: &str, most: f64, least: f64| js_round(field(name).filter(|n| *n != 0.0).unwrap_or(24.0)).clamp(least, most) as u32;
        let shift = |name: &str, unset: f64| field(name).unwrap_or(unset).clamp(-512.0, 512.0);
        let plan = Plan { frames: count("frames", 240.0, 2.0), fps: count("fps", 60.0, 1.0), shift: (shift("shiftX", 24.0), shift("shiftY", 0.0)) };
        if plan.shift == (0.0, 0.0) {
            return Err(bad_setting("depthshift needs a non-zero shiftX or shiftY"));
        }
        Ok(plan)
    }

    /// How far a frame is swayed, from -1 to 1.
    fn sway(&self, frame: u32) -> f64 {
        // With two frames, a sine would give the same picture twice.
        match (self.frames, frame) {
            (2, 0) => 1.0,
            (2, _) => -1.0,
            _ => (f64::from(frame) / f64::from(self.frames) * std::f64::consts::TAU).sin(),
        }
    }
}

/// One frame: every pixel samples the picture at `depth × shift` away, where
/// the depth map's brightness runs from -1 (far) to 1 (near). Bilinear, and
/// edges repeat. ffmpeg's displace filter moves pixels by other distances
/// than asked, so this loop defines the result for every executor.
fn shifted(image: &PngImage, depth: &PngImage, (shift_x, shift_y): (f64, f64), stop: &Stop) -> Result<PngImage> {
    let (w, h) = (image.width as usize, image.height as usize);
    let (dw, dh) = (depth.width as usize, depth.height as usize);
    let mut rgba = Vec::with_capacity(image.rgba.len());
    for y in 0..h {
        stop.check()?;
        let depth_row = &depth.rgba[(y * dh / h) * dw * 4..][..dw * 4];
        for x in 0..w {
            let near = &depth_row[x * dw / w * 4..][..3];
            let light = (f64::from(near[0]) * 299.0 + f64::from(near[1]) * 587.0 + f64::from(near[2]) * 114.0) / 1000.0;
            let depth = light / 255.0 * 2.0 - 1.0;
            let from_x = (x as f64 - depth * shift_x).clamp(0.0, w as f64 - 1.0);
            let from_y = (y as f64 - depth * shift_y).clamp(0.0, h as f64 - 1.0);
            let (left, top) = (from_x as usize, from_y as usize);
            let (fx, fy) = (from_x - left as f64, from_y - top as f64);
            let (right, bottom) = ((left + 1).min(w - 1), (top + 1).min(h - 1));
            let pixel = |x: usize, y: usize| &image.rgba[(y * w + x) * 4..][..4];
            let (a, b, c, d) = (pixel(left, top), pixel(right, top), pixel(left, bottom), pixel(right, bottom));
            for channel in 0..4 {
                rgba.push(js_round(
                    f64::from(a[channel]) * (1.0 - fx) * (1.0 - fy) + f64::from(b[channel]) * fx * (1.0 - fy)
                        + f64::from(c[channel]) * (1.0 - fx) * fy + f64::from(d[channel]) * fx * fy,
                ) as u8);
            }
        }
    }
    Ok(PngImage { width: image.width, height: image.height, rgba })
}

pub(super) fn render(image_url: &str, depth_url: &str, plan: &Plan) -> Result<String> {
    let (image, depth) = (load_pixels(image_url)?, load_pixels(depth_url)?);
    let dir = TempDir::new()?;
    let stop = stop::current();
    for frame in 0..plan.frames {
        let sway = plan.sway(frame);
        let picture = shifted(&image, &depth, (plan.shift.0 * sway, plan.shift.1 * sway), &stop)?;
        std::fs::write(dir.path(&format!("f{frame:04}.png")), encode_png_fast(&picture))
            .map_err(|e| media_failed(format!("couldn't write a temporary file: {e}")))?;
    }
    let encoder = h264_args(&Encode { crf: 18, preset: None, size: (image.width, image.height), fps: plan.fps.into(), bits: Bits::Free })?;
    let out = dir.path("out.mp4");
    ffmpeg(Args::new("-framerate").arg(plan.fps.to_string()).opts("-i").arg(dir.path("f%04d.png")).opts("-vf").arg(EVEN)
        .args(encoder).opts("-pix_fmt yuv420p").arg(&out))?;
    Ok(bytes_to_data_url(&read_output(&out)?, Some(MP4)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::{json, Value};

    fn plan(fields: Value) -> Result<Plan> {
        Plan::from_node(&Node { id: "d".into(), ty: "depthshift".into(), name: None, fields: fields.as_object().unwrap().clone(), unknown: false })
    }

    #[test]
    fn settings_are_moved_into_their_limits() {
        assert_eq!(plan(json!({})).unwrap(), Plan { frames: 24, fps: 24, shift: (24.0, 0.0) });
        assert_eq!(plan(json!({"frames": 1, "fps": "900", "shiftX": -9999, "shiftY": " 7 "})).unwrap(), Plan { frames: 2, fps: 60, shift: (-512.0, 7.0) });
        assert_eq!(plan(json!({"shiftX": "0"})).unwrap_err().message, "depthshift needs a non-zero shiftX or shiftY");
        assert_eq!([0, 1].map(|frame| plan(json!({"frames": 2})).unwrap().sway(frame)), [1.0, -1.0]);
    }

    #[test]
    fn near_pixels_travel_the_whole_shift_and_far_ones_the_other_way() {
        // One bright column on black, five wide.
        let picture = |lit: usize, on: u8| PngImage {
            width: 5, height: 1, rgba: (0..5).flat_map(|x| [if x == lit { on } else { 0 }, 0, 0, 255]).collect(),
        };
        let flat = |light: u8| PngImage { width: 1, height: 1, rgba: vec![light, light, light, 255] };
        let lit = |light: u8, shift: f64| shifted(&picture(2, 200), &flat(light), (shift, 0.0), &Stop::default()).unwrap()
            .rgba.chunks_exact(4).map(|pixel| pixel[0]).collect::<Vec<_>>();
        assert_eq!(lit(255, 1.0), [0, 0, 0, 200, 0]);
        assert_eq!(lit(0, 1.0), [0, 200, 0, 0, 0]);
        assert_eq!(lit(255, 0.5), [0, 0, 100, 100, 0]);
    }
}
