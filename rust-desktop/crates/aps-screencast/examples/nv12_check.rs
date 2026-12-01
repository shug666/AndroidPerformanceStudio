//! Tries every range/matrix combination against the swscale reference.
use yuvutils_rs::{YuvBiPlanarImage, YuvConversionMode, YuvRange, YuvStandardMatrix};
fn main() {
    let nv12 = std::fs::read("/tmp/ref-nv12.raw").expect("nv12 ref");
    let bgra_ref = std::fs::read("/tmp/ref-bgra-swscale.raw").expect("bgra ref");
    let (width, height) = (1920u32, 1200u32);
    let y_len = (width * height) as usize;
    let nv12 = &nv12[nv12.len() - y_len * 3 / 2..];
    let bgra_ref = &bgra_ref[bgra_ref.len() - (width * height * 4) as usize..];
    let uv = nv12[y_len..].to_vec();
    let y = nv12[..y_len].to_vec();
    let combos: &[(&str, YuvRange, YuvStandardMatrix)] =
        &[("Limited Bt709", YuvRange::Limited, YuvStandardMatrix::Bt709)];
    for (name, range, matrix) in combos {
        let image = YuvBiPlanarImage {
            y_plane: &y,
            y_stride: width,
            uv_plane: &uv,
            uv_stride: width,
            width,
            height,
        };
        let mut bgra = vec![0u8; (width * height * 4) as usize];
        yuvutils_rs::yuv_nv12_to_bgra(
            &image,
            &mut bgra,
            width * 4,
            *range,
            *matrix,
            YuvConversionMode::Balanced,
        )
        .unwrap();
        let mut max = 0u32;
        let mut sum = 0u64;
        for (a, b) in bgra.iter().zip(bgra_ref.iter()) {
            let d = (i32::from(*a) - i32::from(*b)).unsigned_abs();
            max = max.max(d);
            sum += d as u64;
        }
        println!(
            "{name}: max={max} mean={:.3}",
            sum as f64 / bgra.len() as f64
        );
    }
}
