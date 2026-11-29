# 0041. Release the retired mirror frames' atlas tiles

Date: 2026-11-29
Status: accepted
Extends: [0040](0040-cap-mirror-texture-uploads.md)

## Context

The freeze returned the same evening with [0040]'s throttle in place, so the
bandwidth cap treated the symptom, not the cause. Forensics on the machine
showed the session had *not* crashed this time, but the kernel counters told
the real story: 6182 `allocstall` events and **1.43 billion failed page
migrations** — the compactor thrashing on high-order allocations while the
app and Xorg stayed up.

The leak: GPUI uploads every promoted mirror frame as a *new* sprite-atlas
tile keyed by image id, and `AtlasTile`s are only freed when
`App::drop_image` is called. The stock eviction path lives in the image cache
used for UI icons; our mirror promotes frames through `ImageSource::Render`
directly and replaced `self.frame` without ever dropping the previous image.
So every promoted frame left a permanent 4–9 MB tile — at the 0040 cadence
that is still ~160 MB/min of unreclaimable GPU/GTT allocations, and over a
couple of hours it wedged the memory manager and, with it, the whole desktop
(the user was also driving the machine over a remote-control stream that
captures and encodes the screen on the same iGPU, so both consumers collapsed
together).

## Decision

When a promotion replaces `self.frame`, the previous `Arc<RenderImage>` goes
into a `retired_images` queue; `render()` drains the queue through
`cx.drop_image(image, Some(window))`, the sanctioned release path. `stop()`
and session-end state transitions retire the last frame too, so tiles never
outlive the session.

## Consequences

- Steady state holds exactly one mirror tile plus the one being uploaded;
  casting for hours no longer grows GPU/GTT memory.
- A dropped tile is keyed by its own image id, and the retired image is no
  longer referenced by any element, so release is safe from `render()`; the
  pattern mirrors the stock image-cache eviction.
- The 0040 throttle stays as the bandwidth regulator (it also bounds the
  *rate* of fresh high-order allocations, which is what the compactor felt),
  but correctness no longer depends on it.
- Remote-control screen capture on the same iGPU shares this budget; hosts
  that stream their own console should prefer the Fluent preset.
