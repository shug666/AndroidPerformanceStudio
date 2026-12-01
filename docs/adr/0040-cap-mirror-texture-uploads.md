# 0040. Cap the mirror's GPU texture uploads and fit the picture to its viewport

Date: 2026-11-28
Status: accepted

Extended by: [0041](0041-release-retired-mirror-atlas-tiles.md)
Extends: [0039](0039-keep-the-screencast-mirror-live.md)

## Context

Two defects surfaced once the mirror ran on iGPU hosts for minutes at a time:

1. **The picture did not fit.** The `img` element inside the mirror canvas used
   `.size_full()`, but GPUI's image layout resolves a percentage height against
   the canvas and then applies the image aspect ratio: the element ended up
   `canvas_width x (canvas_width / device_ratio)` — about 1045 px tall in a
   752 px canvas. The overflow clip cut the bottom of the device screen off, so
   the launcher dock and gesture bar were invisible while the picture "filled"
   the canvas. Template matching measured a uniform 0.536 render scale
   (= canvas_width / device_width): width-fit, not contain.
2. **The machine froze mid-cast.** Xorg died after roughly six minutes of
   Native-resolution casting and the session came back to the login screen;
   swap grew to 4 GB beforehand. Every promoted frame uploads a fresh
   1920x1200x4 (~9.2 MB) texture into GPUI's sprite atlas at stream cadence —
   hundreds of MB/s of GPU allocations, sustained.

## Decisions

- The mirror image is placed **at the contain-fit viewport with explicit pixel
  geometry** (`left/top/w/h`), the same rectangle the touch mapping already
  computes (`ScreencastWorkspace::viewport()`). Picture and input now share one
  source of truth, letterboxing replaces cropping, and GPUI's aspect-ratio
  fallback can no longer resize the element.
- The promotion gate compares against a gap **six milliseconds shorter** than
  the computed one. A stream delivering one frame per gap lands a millisecond
  either side of it, and an exact `>=` comparison halved the displayed rate by
  dropping every other frame: the session reported 29-30 fps decoded and
  delivered, while the canvas showed 9-20 fps. With the tolerance the mirror
  shows a median 26 fps during sustained scrolling against the same stream.
- Promotions are **throttled to a texture-upload bandwidth cap**
  (`PROMOTE_UPLOAD_CAP`), with a cadence floor (`PROMOTE_MIN_GAP`). The frame
  pump still drains the socket at stream cadence and keeps only the newest
  frame; skipped promotions park the pump instead of spinning. After the 0041
  leak fix proved the steady-state cost benign, the budget was raised to
  128 MB/s with a 33 ms floor, so Fluent promotes every frame of its 30 fps
  stream and the heavier presets stay bounded by the upload budget.
- **Fluent (1280 px, 30 fps, 4 Mbps) is the default preset** instead of
  Native, so an out-of-the-box cast costs ~4 MB per promotion, not ~9 MB.

## Consequences

- The full device screen — dock and gesture bar included — is always visible;
  the mirror letterboxes like scrcpy instead of cropping.
- A five-minute cast on the affected iGPU host holds: Xorg survives, app RSS
  stabilises (~196 MB), swap stays at 0.
- Heavy presets trade display cadence for stability; hosts with real GPUs can
  raise `PROMOTE_UPLOAD_CAP`. Replacing per-frame full-texture uploads with a
  tiled/diff-based atlas remains the structural fix if Native ever needs
  20 fps again.
- `wgpu-hal` swapchain-semaphore panics observed on window teardown are a
  separate upstream issue and are not addressed here.

## Update (2026-12-01): hardware decode is now the default

The remaining host cost was the software decoder itself (111% of one core at
this resolution), which the user experiences as machine-wide lag while
casting. `FFMPEG_DECODER_ARGV` now carries `-hwaccel auto`: ffmpeg engages
VA-API when a usable iGPU exists and silently falls back to software where it
does not, so the same argv fits every machine (`APS_HWACCEL=off` opts out).
Verified on the reference iGPU host: "Initialised VAAPI connection ... Intel
iHD driver", 29/29 frames from a captured stream, and a same-protocol
live_probe comparison of 20.9 s casting: 28.1 fps average versus 25.5
software, worst inter-frame gap 536 ms versus 812 ms, first frame 1.4 s
versus 3.3 s - the first frame is now faster than scrcpy's on the same
device, which paid the identical device-side boot.

Two implementation notes stand for whoever touches this next: input options
(`-hwaccel ...`) must be spliced **before** `-i` - placing them after it
silently disabled hardware decode and produced zero frames from the live
pipe; and without `hwaccel_output_format` the decoder auto-downloads each
frame to system NV12 right after the GPU decode, which is what keeps the
existing `pix_fmt bgra` output working unchanged.

## Update (2026-12-01, second): the pipe carries NV12 and conversion happens per displayed frame

The pipe still carried 9.2 MB of BGRA per frame while the hardware decode
output was NV12 - four times the bytes the picture needs, with the BGRA
conversion paid for every *decoded* frame inside ffmpeg even though the mirror
only *shows* the newest one (the throttle skips the rest).

The decoder now emits `Nv12Frame` (argv output `pix_fmt nv12`, drain threshold
`w*h*3/2`), the frame channel carries NV12, and `aps-app` converts to BGRA at
promotion only, via `yuvutils-rs` (`yuv_nv12_to_bgra`, limited range, BT.709 -
validated against ffmpeg's swscale on a real capture: max channel delta 4,
mean 0.775, i.e. rounding). Per-frame ffmpeg CPU dropped 10.9 -> 3.4 ms; the
pipe carries 43 instead of 113 MB/s at the same cadence.

Two follow-ups this creates: the color matrix is hard-coded BT.709 because
that is what modern Android display capture signals and what swscale honored -
a stream signaling BT.601 will show a slight shift until the SPS VUI is parsed
dynamically; and the conversion now runs inside the app process per displayed
frame (~3 ms at 1280x800), which is fine on the UI thread only because
yuvutils is SIMD - if it ever shows up in traces, move it to the frame pump's
background executor.
