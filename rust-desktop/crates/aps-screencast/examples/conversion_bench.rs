//! Phase-0 baseline bench for the mirror display path (ADR 0039/0040 context):
//!
//! 1. `Nv12Frame::to_bgra` conversion cost at the real device resolutions —
//!    today this runs on the UI thread once per *promoted* frame.
//! 2. BGRA buffer allocation cost (`vec![0u8; w*h*4]`) — one fresh 25.6 MB
//!    mapping per promotion at 2000×3200, the allocator churn PROMOTE_UPLOAD_CAP
//!    regulates.
//! 3. A full-frame memcpy — the fixed per-upload copy tax every path pays
//!    before bytes reach the GPU.
//!
//! ```sh
//! cargo run -p aps-screencast --example conversion_bench
//! ```
//!
//! No device needed: NV12 input is synthetic (gradient + noise), which is
//! representative for a SIMD conversion whose cost does not depend on content.

use std::time::Instant;

use yuvutils_rs::{YuvBiPlanarImage, YuvConversionMode, YuvRange, YuvStandardMatrix};

/// (label, width, height) — device portrait, device landscape, ADR reference.
const SIZES: [(&str, u32, u32); 3] = [
    ("TB710FU portrait 2000x3200", 2000, 3200),
    ("TB710FU landscape 3200x2000", 3200, 2000),
    ("ADR reference 2136x1280", 2136, 1280),
];

const FRAMES: u32 = 60;

fn nv12_bytes(width: u32, height: u32) -> Vec<u8> {
    let w = width as usize;
    let h = height as usize;
    let mut nv12 = vec![0u8; w * h * 3 / 2];
    for (i, byte) in nv12.iter_mut().enumerate() {
        *byte = (i % 251) as u8;
    }
    nv12
}

fn convert(width: u32, height: u32, nv12: &[u8], bgra: &mut [u8]) {
    let w = width as usize;
    let h = height as usize;
    let image = YuvBiPlanarImage {
        y_plane: &nv12[..w * h],
        y_stride: width,
        uv_plane: &nv12[w * h..],
        uv_stride: width,
        width,
        height,
    };
    yuvutils_rs::yuv_nv12_to_bgra(
        &image,
        bgra,
        width * 4,
        YuvRange::Limited,
        YuvStandardMatrix::Bt709,
        YuvConversionMode::Balanced,
    )
    .expect("bench buffers sized by construction");
}

fn main() {
    for (label, width, height) in SIZES {
        let nv12 = nv12_bytes(width, height);
        let bgra_bytes = width as usize * height as usize * 4;
        let mut bgra = vec![0u8; bgra_bytes];

        // 1. Conversion cost (the per-promoted-frame UI-thread tax today).
        let mut times = Vec::with_capacity(FRAMES as usize);
        for _ in 0..FRAMES {
            let started = Instant::now();
            convert(width, height, &nv12, &mut bgra);
            times.push(started.elapsed());
        }
        let mean_us = times.iter().map(|t| t.as_micros()).sum::<u128>() / u128::from(FRAMES);
        let worst_us = times.iter().map(|t| t.as_micros()).max().unwrap_or(0);

        // 2. Fresh BGRA allocation per frame (what `to_bgra`'s `vec![0u8; n]`
        //    plus `RenderImage::new` pay at every promotion).
        let mut alloc_times = Vec::with_capacity(FRAMES as usize);
        for _ in 0..FRAMES {
            let started = Instant::now();
            let fresh = vec![0u8; bgra_bytes];
            alloc_times.push(started.elapsed());
            std::hint::black_box(&fresh);
        }
        let alloc_mean_us =
            alloc_times.iter().map(|t| t.as_micros()).sum::<u128>() / u128::from(FRAMES);

        // 3. One full-frame copy — the unavoidable staging cost each upload
        //    (ImageBuffer wrap / atlas upload) pays at least once.
        let mut copy_times = Vec::with_capacity(FRAMES as usize);
        let mut sink = vec![0u8; bgra_bytes];
        for _ in 0..FRAMES {
            let started = Instant::now();
            sink.copy_from_slice(&bgra);
            copy_times.push(started.elapsed());
        }
        let copy_mean_us =
            copy_times.iter().map(|t| t.as_micros()).sum::<u128>() / u128::from(FRAMES);

        // Display-side gate math with the current 128 MiB/s upload cap and the
        // 6 ms tolerance (see aps-app/src/screencast.rs).
        let cap: f64 = 128.0 * 1024.0 * 1024.0;
        let gate_ms = (bgra_bytes as f64 / cap * 1000.0 - 6.0).max(33.0 - 6.0);
        let stream_fps = 30.0;
        let promoted_fps = (1000.0 / gate_ms).min(stream_fps);

        println!(
            "{label}: frame={bgra_bytes} bytes\n  to_bgra        : mean {mean_us} µs, worst {worst_us} µs ({:.1} ms)\n  fresh 25MB-alloc: mean {alloc_mean_us} µs\n  full memcpy    : mean {copy_mean_us} µs\n  current display gate: {gate_ms:.1} ms → ≤{promoted_fps:.1} fps @ {stream_fps} fps stream",
            mean_us as f64 / 1000.0,
        );
        let _ = sink;
    }
}
