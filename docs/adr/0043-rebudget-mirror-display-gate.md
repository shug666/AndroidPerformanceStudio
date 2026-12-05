# 0043. Re-budget the mirror display gate and move the frame conversion off the UI thread

Date: 2026-12-04
Status: accepted
Extends: [0040](0040-cap-mirror-texture-uploads.md) and [0041](0041-release-retired-mirror-atlas-tiles.md)

## Context

After 0040/0041, casting was stable but **Native quality read as a slideshow**:
on the reference host (HP EliteDesk 880 G6, Intel UHD 630 iGPU, dual monitor
2560×1440 + 1920×1080) against a TB710FU tablet (3200×2000), the status line
sat at 5 fps while scrcpy felt live. Two mechanisms, both measured:

1. **The display gate starved every preset larger than Fluent.** The promotion
   gap is `width*height*4 / PROMOTE_UPLOAD_CAP` with a 33 ms floor, and the cap
   was the 128 MiB/s chosen in 0040 when the tile *leak* was still unfixed. At
   3200×2000 a BGRA frame is 25.6 MB, so the gate reached ~185 ms and the
   display showed ≤5.4 fps of a 30 fps stream; even HD (1000×1600, 6.4 MB)
   was cut to ~22 fps of its 60 fps stream. The cap's original justification -
   unbounded tile accumulation - had been gone since 0041 (steady state holds
   one tile plus the one being uploaded), but the budget had never been
   revisited.
2. **Every promoted frame paid the NV12→BGRA conversion on the UI thread.**
   `to_render_image` ran inside the frame pump on the foreground executor:
   measured on this host, 4.9 ms mean / 11.4 ms worst at 3200×2000 (plus a
   2.3 ms fresh 25.6 MB allocation) - UI stalls at every promotion, on top of
   the atlas swizzle copy and `write_texture` that painting adds anyway.

Two facts bound the fix. The **pipeline is not the bottleneck**: with the
interactive `live_probe` harness (adb-driven swipes), the session delivered
every access unit the device produced at 3% decode CPU. The **device encoder
is the ceiling**: TB710FU produces ~19.5 AU/s at native 3200×2000 (30 fps
preset never fills) and ~34 AU/s average with 57 fps bursts at HD 1600×1000.
scrcpy - which cannot exceed the device's own MediaCodec output - faces the
same ceiling; on this hardware scrcpy 1.25 additionally cannot start at all
(`SurfaceControl.createDisplay` hidden-API restriction on this Android
build), so the parity baseline is the device production rate itself.

## Decisions

- `PROMOTE_UPLOAD_CAP` rises to **768 MiB/s** (25.6 MB × 30 fps exactly - the
  full Native stream rate on the largest reference device), overridable via
  `APS_MIRROR_UPLOAD_CAP` (bytes/s); `134217728` restores the 0040 budget.
  The ADR 0041 retirement fix is what makes this safe: tile lifetime is
  bounded, so the rate is churn, not growth.
- `PROMOTE_MIN_GAP` drops 33 ms → **17 ms** so the HD preset can promote every
  frame of its 60 fps stream (6.4 MB × 60 fps = 384 MiB/s, well under the
  cap). The 6 ms beat tolerance is unchanged.
- The NV12→BGRA conversion runs on the **background executor**, one conversion
  in flight (`promotion_in_flight`); frames decoded meanwhile pile into a
  single `pending_frame` slot (newest wins) and the pump dispatches when the
  slot frees. A late promotion whose generation moved on (stop/replace) is
  dropped instead of resurrecting a dead session's pixels. This is the
  follow-up ADR 0040 itself flagged.
- The gate math moved into a pure `promotion_gap(bytes)` with tests asserting
  every preset promotes at its stream rate at the reference resolutions, and
  `parse_upload_cap` covers the env override.
- User guides (en/zh) updated: the display cadence follows the decode output,
  bounded by the upload budget and the device encoder, with the measured
  numbers.

## Verification (release build, this host, TB710FU 3200×2000)

| preset | before (gate math) | after, adb-driven swipes |
|---|---|---|
| Native 3200×2000 | ≤5.4 fps | **12–27 fps** (mean ~16, = device production ceiling) |
| HD 1000×1600 | ≤22 fps | **18–47 fps** (bursts reach the 57 fps device peak) |
| Fluent 800×1280 | 30 fps (full) | unchanged by design (unit-tested full rate) |

First-frame and startup metrics are unchanged (the probe measured 0.78 s to
`Running` and ~1.0–3.0 s to first frame depending on screen activity).

Stability: a **30-minute interactive soak** on the iGPU host (five adb-driven
swipe bursts over idle stretches, Native 3200×2000) held Xorg, kept swap at 0,
and app RSS plateaued at ~1.19 GB after an initial ~200 MB working-set ramp
(mean 1161/1188/1188 MB across thirds - flat, no growth; the 0041 leak class
is absent), with **132 allocstall events total** (the 0041 wedge showed
thousands per minute). `pgmigrate_fail` averaged 3.2 k/s during the soak -
below the 4.4 k/s this desktop measures with no cast running (remote-control
stream + browser on the same iGPU), so the counter is dominated by ambient
load; allocstall and RSS/swap are the signals that moved in 0041 and they
stayed quiet. The `APS_MIRROR_UPLOAD_CAP` escape hatch exists for hosts that
do show pressure.

## Consequences

- Native is no longer opt-in-by-tolerance: it displays everything the device
  encoder sends, which is the same thing scrcpy shows. The preset's remaining
  cost is real (25.6 MB per promoted frame through the swizzle + upload path
  versus scrcpy's 9.6 MB NV12), paid ~19 times per second at worst here.
- The structural follow-up stays open: uploading NV12 planes and converting in
  a shader (or a retained dynamic texture that re-uploads into one tile)
  would cut the per-promotion bytes ~2.7× and the CPU conversion entirely.
  That requires extending the gpui-pre/gpui-pre-wgpu rendering stack (snapshot
  of zed@f816e1f, wgpu 30) and is tracked as the next step if native 60 fps
  or lower host cost is ever needed - with these numbers as the baseline.
