# 0044. Paint the mirror from NV12 planes in the shader (scrcpy-isomorphic uploads)

Date: 2026-12-05
Status: accepted
Extends: [0043](0043-rebudget-mirror-display-gate.md); fulfills the structural
follow-up flagged by [0040](0040-cap-mirror-texture-uploads.md)/[0043].

## Context

ADR 0043 re-budgeted the display gate so Native promotes at the device's own
production rate, but every promoted frame still paid the scrcpy-unlike costs
the whole ADR chain documents: a CPU NV12→BGRA conversion (bench: 4.9 ms mean /
11.4 ms worst at 3200×2000 plus a 2.3 ms fresh 25.6 MB allocation), a BGRA→RGBA
swizzle copy, and a full-RGBA texture upload — 25.6 MB of GPU traffic per frame
where scrcpy uploads **9.6 MB of NV12 planes** and converts to RGB in a shader,
leaving frames on the GPU the whole way. That byte inflation is why the upload
budget had to exist at all.

## Decision

- **Vendor the rendering stack**: `gpui-pre 0.3.11` (gpui snapshot of
  zed@f816e1f) and `gpui-pre-wgpu 0.3.11` are vendored under `third_party/`
  (version pins unchanged, wired through `[patch.crates-io]`; the patch sites
  are tagged `APS-NV12`). Upgrading gpui-kit means re-applying the patch on the
  new snapshot. A standalone `cargo test` inside the vendor tree resolves
  unpinned dependencies and is not supported — tests run through the
  `rust-desktop` workspace (`cargo test -p aps-app`).
- **New primitive `Nv12Sprite`** in gpui-pre/scene.rs: one hardware-decoded
  NV12 frame per instance, carrying two `AtlasTile`s (Y plane + interleaved UV
  plane), opacity, bounds and content mask. Batched per (Y, UV) texture pair
  like the sprite kinds.
- **New dynamic-surface atlas path**: `AtlasKey::Nv12Y/Nv12Uv(RenderNv12Params)`
  with `PlatformAtlas::upload_dynamic` — the tile pair is allocated on first
  paint and every later frame **re-uploads into the same tiles in place**
  (`AtlasBackend::upload`, queue.write_texture), so a live surface never
  reallocates atlas space per frame. Release goes through `Window::drop_nv12`
  at session stop/replace; a leaked dynamic tile is exactly the ADR 0041
  failure class, and the app retires surfaces in `render()` where a Window
  handle exists, mirroring the 0041 pattern.
- **New textures kinds** `Nv12Y` (R8Unorm) and `Nv12Uv` (Rg8Unorm, half
  resolution) with a two-plane bind group and a WGSL fragment shader converting
  limited-range BT.709 to RGB — the matrix Android display capture signals,
  the same one the yuvutils CPU path honored.
- **The app promotion no longer touches pixels**: `drain_frame` stages the
  decoded `Nv12Frame` and the paint phase calls `Window::paint_nv12` with the
  frame's two planes under the session-stable key. `to_render_image`, the
  retired-RenderImage queue and `cx.drop_image` are gone from the mirror path.
- **Gate math counts NV12 bytes** (1.5/pixel) — at 3200×2000 the upload drops
  25.6 MB → 9.6 MB per frame, and every preset now promotes at its stream rate
  under the 768 MiB/s budget with headroom.
- **Platform scope**: the new primitive/API is `cfg(not(target_os = "macos"))`.
  Windows and Linux (the CI matrix) run the NV12 path; macOS — no CI coverage,
  acceptance separately deferred — keeps the ADR 0043 CPU-conversion path via
  `img`, and the default `AtlasBackend::upload` no-op keeps other backends
  compiling unchanged.

## Verification

- **Shader correctness (headless readback)**: `aps-app/tests/
  nv12_shader_readback.rs` renders a 64×32 synthetic NV12 frame through the
  real pipeline (shared WGSL, storage-buffer instance transport, R8/Rg8 plane
  textures) and compares every pixel against the yuvutils BT.709 limited CPU
  reference: **worst |delta| 3 ≤ 4** across all channels — same tolerance
  family as the `nv12_check` swscale comparison. The synthetic chroma moves
  slowly (≤2/texel) so bilinear resampling of subsampled chroma — which the
  GPU does exactly like scrcpy's display path — cannot mask matrix error.
- **Real device (TB312FU 1920×1200, Native preset, release build)**: scrolling
  shows 22–26 fps — the device encoder's own production rate, matching the
  ADR 0039 numbers at this resolution; no color shift visible in the mirror.
  Total app CPU during active casting measured at ~22% of one core (decode
  feed + socket + paint + upload); the removed CPU work is the 5.2 ms/frame
  conversion+allocation measured by `conversion_bench` at this resolution
  (~115 ms/s at 22 fps) plus 62% less paint-side copy traffic (3.5 MB vs
  9.2 MB per frame).
- **Stability**: 30-minute interactive soak on the UHD 630 host (five swipe
  bursts over idle stretches, TB312FU 1920×1200 Native) — Xorg alive, swap 0,
  **RSS flat at 187–188 MB for the entire session** (the BGRA path plateaued
  at ~1.19 GB: the per-promotion 25.6 MB BGRA buffers and RGBA tiles are
  gone), and **zero allocstall events** (ADR 0043's BGRA soak logged 132).
  The dynamic-tile pair stays resident and is re-uploaded in place, so the
  per-frame high-order allocation churn ADR 0040 guarded against is gone
  entirely. `pgmigrate_fail` runs at ambient-desktop scale (5.2 k/s vs the
  4.4–5.1 k/s no-cast baselines measured on this machine) and tracks the
  remote-control stream + browser, not the mirror.
- `cargo test`: aps-app 1049 unit tests + the readback gate + aps-screencast
  52 protocol tests pass; the gate-math tests now count NV12 bytes.

## Consequences

- The mirror's GPU traffic is now what scrcpy uploads on the same hardware:
  9.6 MB/frame at 3200×2000 (288 MiB/s at 30 fps), inside the envelope scrcpy
  demonstrates, with zero CPU pixel conversion. The upload-budget knob remains
  as a host-safety valve but no preset is gated by it at reference resolutions.
- Native 60 fps is now a device-encoder question, not a host-pipeline one: the
  pipe, the conversion and the upload no longer impose a 30 fps ceiling.
- The vendored crates carry a small, tagged patch surface (scene primitive,
  atlas kinds + upload, window paint/drop, renderer pipeline/bind groups,
  WGSL); re-applying it on a gpui-kit upgrade is the recorded maintenance
  cost. macOS parity needs the same primitive in the Metal backend or the
  retained CPU fallback — tracked as open work.
- The BT.709 matrix is still hard-coded (SPS VUI parsing remains future work);
  a stream signaling BT.601 shows the same slight shift it showed under the
  CPU path.


## Update (2026-12-05): presets re-budgeted for the NV12 pipeline

The preset table itself still carried the old host ceilings: Native capped at
30 fps / 12 Mbps. A live probe with the cap raised to 60 measured the TB312FU
encoding full-speed **60 fps at 1920×1200** (808 access units in 20 s, the
pipeline delivering 99.5% of them at 1% decode CPU) that the 30 fps cap had
been halving; the slower TB710FU is encoder-bound (~19.5 fps at 3200×2000) and
unaffected by the cap. Native now sends `max_fps=60` and `video_bit_rate=16`
(the measured 60 fps scroll traffic sat at 10.7 Mbps under the old budget —
headroom without racing the link); Fluent (1280/30/4) and HD (1600/60/12) are
unchanged, and Fluent stays the default for unknown links. The preset-budget
test now asserts the NV12 upload traffic per preset against the 768 MiB/s
regulator (Native at 3200×2000×60 = 576 MB/s fits), replacing the retired
one-thread software-decode assertion. Measured against the 30 fps cap: the
reference device's Native mirror went from 22–26 fps displayed to tracking its
full 60 fps production.
