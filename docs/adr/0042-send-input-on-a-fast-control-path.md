# 0042. Send injected input on a fast control path

Date: 2026-11-29
Status: accepted
Extends: [0038](0038-port-screencast-and-reverse-tethering-to-the-rust-desktop.md)

## Context

Dragging and scrolling through the mirror felt heavier than the same gesture in
scrcpy. The mirror itself was already keeping up (the video path sets
`TCP_NODELAY` and a 2 MiB receive buffer), so the delay was in the **control**
socket that carries injected input. Three differences from scrcpy, all on that
path:

1. **No `TCP_NODELAY`.** Only `configure_video_socket` set it; the accepted
   control socket ran with Nagle's algorithm enabled, so each small input
   message could wait for the previous segment's acknowledgement (up to the
   peer's delayed-ACK timer) before leaving. scrcpy sets it on both sockets.
2. **Seven writes per message.** `ControlWriter` wrote each field straight to
   the socket - type, pointer id, x, y, size, pressure, buttons - so a single
   32-byte touch event became seven segments. A pointer moving at 125 Hz put
   ~875 writes and packets per second on the input path.
3. **Hover traffic.** Idle pointer motion was injected as
   `ACTION_HOVER_MOVE`, which scrcpy's default (SDK) mouse mode never sends:
   at a 125 Hz pointer that is ~125 extra messages per second sharing the
   socket a drag depends on, each one processed by the device.

## Decisions

- The control socket gets `TCP_NODELAY`, matching the video socket and scrcpy.
- `ControlWriter` assembles each message in a small buffer and hands it to the
  socket in **one** write (`finish_message`), keeping the wire layout
  byte-identical; `into_inner` commits a partially built message rather than
  dropping it.
- Only a pressed pointer injects motion. Idle motion sends nothing, matching
  scrcpy's SDK mouse mode; `ACTION_HOVER_MOVE` is gone from the UI layer. The
  decision reads the event's own `pressed_button` rather than the sticky
  `pointer_pressed` flag: a release outside the canvas never reaches
  `on_mouse_up`, and a stale flag would otherwise keep dragging the device
  with no button held.

## Consequences

- Measured on the reference host (`strace -e setsockopt`): `TCP_NODELAY` is now
  applied to both session sockets (video `fd 109`, control `fd 111`), where
  before only the video socket had it.
- A 20-move drag now produces **22 data segments** on the control socket (one
  per message); the field-at-a-time writer produced roughly seven times as
  many.
- Thirty idle hover moves produce **zero** segments.
- Drag and scroll still reach the device (verified by pixel diff), and the
  control-message layout is covered by the existing byte-exact tests plus a new
  one asserting one write per message.
- `ControlWriter::flush` still flushes the socket; nothing depends on
  unbuffered field writes.
