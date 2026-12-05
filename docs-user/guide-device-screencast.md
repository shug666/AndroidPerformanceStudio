# Device Screencast

The Device Screencast module mirrors a connected Android device's screen inside the app and lets you control it with the mouse and keyboard. It is useful while inspecting UI behavior, reproducing interactions next to a profiler, or verifying frame problems on a real device.

## Start mirroring

1. Connect a device with USB debugging enabled and authorize the host.
2. Open **Device Screencast** from the home grid or the navigation rail.
3. Pick the device from the dropdown (use **刷新 / Refresh** to rescan) and click **开始投屏 / Start**.

The app pushes a small scrcpy server (about 100 KB) to the device's `/data/local/tmp`, creates an adb reverse tunnel, and starts mirroring. No app is installed on the device and no root is required. Stopping the session or closing the module removes the tunnel and the pushed file.

## Fullscreen

Click **Fullscreen** in the toolbar (or double-click the mirror) to expand the mirror to the whole window: the title bar and navigation rail step aside, the frame is contain-fitted on a black backdrop, and device control keeps working. Press **Esc** or the **Exit fullscreen (Esc)** button in the top-right corner to return.

## Controls

- **Mouse**: click to tap, drag to swipe, wheel to scroll. Coordinates map to the mirrored canvas area (letterboxing is ignored).
- **Navigation**: 返回 / 主页 / 最近任务 buttons in the bottom bar inject Android's back, home, and recents keys.
- **Text**: type in the bottom input field and click **发送到设备 / Send to device** to write the device clipboard and paste it into the focused input field.

## Session states

| State | Meaning |
|---|---|
| Idle | No session; select a device and start. |
| Connecting | Push/tunnel/handshake in progress; cannot be interrupted. |
| Running | Mirroring; canvas shows the live screen. |
| Disconnected | The device or stream dropped; start again to reconnect. |
| Failed | Startup failed; the error message explains what went wrong (for example, an unauthorized device). |

## Troubleshooting

- **"选择设备" is empty**: run `adb devices` to confirm the device is listed as `device` (not `unauthorized`/`offline`), then click Refresh.
- **Startup fails with a server error**: another scrcpy instance may be using the device; stop it and retry.
- **The mirror takes a couple of seconds to show the first frame**: the cold start is dominated by the device-side scrcpy server (Android app_process plus the hardware encoder), typically 1.5–2.5 s on a tablet. The app asks for a fresh keyframe as soon as the session is running, so the picture appears shortly after the device reports the stream — not after an idle timeout.
- **A still screen does not repaint**: expected. The device encoder only sends frames when the screen changes, and the display keeps the last frame. Interaction (tap, key, scroll) resumes the stream; the app nudges the device once per activity burst so the final frame of a change is not left undelivered.
- **Lag while scrolling or typing**: the status line shows the display frame rate (`… · 20 fps`). The display cadence follows the decode output: every preset promotes at its stream rate (Fluent 30, HD 60, Native 60 — re-budgeted in ADR 0044: the device encoder's own rate is the ceiling, measured 60 fps on the TB312FU and ~19.5 fps on the TB710FU), bounded only by the host's texture-upload budget (ADR 0044 uploads the NV12 planes — 1.5 bytes/pixel — and converts to RGB in the shader; the budget defaults to 768 MiB/s, overridable with `APS_MIRROR_UPLOAD_CAP` in bytes/s). Measured on the reference tablet (TB710FU 3200×2000): Native 12–27 fps and HD 18–47 fps while scrolling — at that point the ceiling is the **device-side encoder** (~20 access units/s at native resolution), which any scrcpy build hits on the same hardware. For the sharpest text choose **原生 / Native**. If the mirror falls behind, the session drops buffered frames and resynchronizes at the next keyframe rather than accumulating delay.
- **Runs noticeably smoother in a release build**: the decoded NV12 frame is copied and converted once per promoted frame, and an unoptimized `cargo run` build cannot keep up with a native-resolution stream. Use `cargo run --release -p aps-app` when judging smoothness.
- **Diagnostics**: ending a mirror prints the pipeline counters to stderr — frames delivered, first-frame latency, dropped frames, keyframe nudges and resynchronizations.

## License notice

Device Screencast embeds [`scrcpy-server`](https://github.com/Genymobile/scrcpy) (version 3.1), licensed under the [Apache License 2.0](https://www.apache.org/licenses/LICENSE-2.0). The server jar and its license file are bundled with the application in `device-screencast/screencast-core/src/main/resources/scrcpy/`.
