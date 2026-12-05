//! Screencast quality presets, ported from `ScreencastQuality` (spec §7).
//!
//! The three presets map onto scrcpy-server v3.1 `key=value` options verbatim;
//! the keys are the server's own parser keys (`max_size`, `max_fps`,
//! `video_bit_rate`).
//!
//! The numbers are budgeted for the NV12-pipeline host (ADR 0044): decoding
//! runs through ffmpeg's hardware path by default (software is the
//! `APS_HWACCEL=off` fallback), and the display upload carries NV12 planes at
//! 1.5 bytes per pixel inside the 768 MiB/s budget — the host constraints that
//! pinned Native to 30 fps (ADR 0039's one-thread decode budget, ADR 0040's
//! BGRA upload) are gone. The remaining ceilings are the device's own encoder
//! and the adb link, exactly scrcpy's ceilings:
//!
//! - 流畅 / FLUENT mirrors 1280 px and 30 fps: a mirror that updates ten times
//!   a second (the legacy preset) reads as broken, and 1280 px is comfortable
//!   for every host and link. The default preset.
//! - 高清 / HD mirrors 1600 px at up to 60 fps: the smooth-scrolling preset;
//!   measured 34–57 fps bursts on the reference tablet.
//! - 原生 / NATIVE keeps the device resolution (no `max_size`) at up to 60 fps
//!   — downscaling hurts text legibility, and ADR 0044 removed the host-side
//!   reason for the 30 fps cap (measured: the TB312FU encodes full-speed
//!   60 fps at 1920×1200 that the old cap halved; the slower TB710FU still
//!   produces whatever its encoder manages, ~19.5 fps at 3200×2000).
//!
//! Bitrates: Native carries 16 Mbps so a 60 fps stream is not starved (the
//! measured scroll traffic at 12 Mbps sat at 10.7 Mbps); the other presets
//! stay near scrcpy's own default (8 Mbps). The link — adb USB or Wi-Fi — and
//! the device encoder pay for every megabit, while a still screen costs almost
//! nothing either way.

/// Encoding quality preset selected per session (spec §7).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ScreencastQuality {
    /// 流畅: 1280 / 30 fps / 4 Mbps. For weak hosts and USB 2 links.
    #[default]
    Fluent,
    /// 高清: 1600 / 60 fps / 12 Mbps. Smooth scrolling with host headroom.
    Hd,
    /// 原生: native resolution (no `max_size`) / up to 60 fps / 16 Mbps. The
    /// interaction surface at full device resolution; the device encoder's
    /// own rate is the ceiling (ADR 0044 removed the host-side one).
    Native,
}

impl ScreencastQuality {
    /// Fluent stays the default: it is the conservative choice for unknown
    /// links (4 Mbps over Wi-Fi) while Native is one click away for hosts and
    /// devices that can carry it (ADR 0044 removed the iGPU-freeze reason for
    /// the old default, but the link cost of a 16 Mbps native stream is real).
    pub const DEFAULT: ScreencastQuality = ScreencastQuality::Fluent;

    /// UI-facing label; the dropdown renders `"<label> · <maxFps>fps"` (§7).
    pub fn label(self) -> &'static str {
        match self {
            Self::Fluent => "流畅",
            Self::Hd => "高清",
            Self::Native => "原生",
        }
    }

    /// `max_size` server option; `None` means "do not send `max_size`" (§7).
    pub fn max_size(self) -> Option<u32> {
        match self {
            Self::Fluent => Some(1280),
            Self::Hd => Some(1600),
            Self::Native => None,
        }
    }

    /// `max_fps` server option (§7). Native caps at 60 (the practical panel
    /// ceiling): the device encoder produces whatever it manages — measured
    /// 60 fps full-speed on the TB312FU and ~19.5 fps on the slower TB710FU —
    /// and a still screen costs nothing either way.
    pub fn max_fps(self) -> u32 {
        match self {
            Self::Fluent => 30,
            Self::Hd => 60,
            Self::Native => 60,
        }
    }

    /// `video_bit_rate` server option (§7). Native carries 16 Mbps: the
    /// measured 60 fps scroll traffic sat at 10.7 Mbps under the old 12 Mbps
    /// cap — headroom for the unlocked frame rate without racing the link.
    pub fn video_bit_rate(self) -> u32 {
        match self {
            Self::Fluent => 4_000_000,
            Self::Hd => 12_000_000,
            Self::Native => 16_000_000,
        }
    }

    /// Server options appended after the fixed app_process argv (spec §1.3/§7).
    /// Option order follows the spec table: `max_size` first (when present),
    /// then `max_fps`, then `video_bit_rate`.
    pub fn server_argv(self) -> Vec<String> {
        let mut argv = Vec::with_capacity(3);
        if let Some(max_size) = self.max_size() {
            argv.push(format!("max_size={max_size}"));
        }
        argv.push(format!("max_fps={}", self.max_fps()));
        argv.push(format!("video_bit_rate={}", self.video_bit_rate()));
        argv
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The default preset is NATIVE (deliberate deviation from the spec's
    /// `ScreencastQuality.DEFAULT == Fluent`: the default keeps the host-side
    /// texture-upload cost low (4 MB/frame at 1280x800 instead of 9 MB at
    /// Native), which is what froze iGPU hosts during casting.
    #[test]
    fn default_is_fluent() {
        assert_eq!(ScreencastQuality::DEFAULT, ScreencastQuality::Fluent);
        assert_eq!(ScreencastQuality::default(), ScreencastQuality::Fluent);
    }

    /// FLUENT carries max_size=1280 / 30 fps / 4 Mbps: a mirrored screen that
    /// updates ten times a second (the legacy values) is not a mirror.
    #[test]
    fn fluent_server_argv_matches_the_spec_table() {
        let quality = ScreencastQuality::Fluent;
        assert_eq!(
            quality.server_argv(),
            ["max_size=1280", "max_fps=30", "video_bit_rate=4000000"]
        );
        assert_eq!(quality.label(), "流畅");
    }

    /// HD carries max_size=1600 / 60 fps / 12 Mbps.
    #[test]
    fn hd_server_argv_matches_the_spec_table() {
        let quality = ScreencastQuality::Hd;
        assert_eq!(
            quality.server_argv(),
            ["max_size=1600", "max_fps=60", "video_bit_rate=12000000"]
        );
        assert_eq!(quality.label(), "高清");
    }

    /// NATIVE has no max_size and carries max_fps=60 / 16 Mbps (ADR 0044
    /// re-budget: the host no longer caps the frame rate; 16 Mbps leaves
    /// headroom for the unlocked 60 fps stream).
    #[test]
    fn native_omits_max_size() {
        let quality = ScreencastQuality::Native;
        assert!(quality.max_size().is_none());
        assert_eq!(
            quality.server_argv(),
            ["max_fps=60", "video_bit_rate=16000000"]
        );
        assert_eq!(quality.label(), "原生");
    }

    /// Every preset must stay inside the host's NV12 upload budget (ADR 0044:
    /// 1.5 bytes/pixel through the display path under the 768 MiB/s
    /// regulator) — the constraint that replaced the retired software-decode
    /// budget. Decoding itself rides ffmpeg's hardware path by default; the
    /// `APS_HWACCEL=off` software fallback sustains ~195 MP/s on one thread,
    /// which covers Fluent and HD everywhere and Native at the reference
    /// tablet's actual ~19.5 fps production but would fall behind on a device
    /// that truly encodes 60 fps at 3200×2000 — that combination should use
    /// hardware decoding (the default) rather than a smaller preset.
    #[test]
    fn presets_stay_inside_the_nv12_upload_budget() {
        const NV12_UPLOAD_BUDGET_BYTES_PER_S: f64 = 768.0 * 1024.0 * 1024.0;
        // Largest reference device: TB710FU 3200×2000.
        let native_pixels = 3200.0 * 2000.0;
        for quality in [
            ScreencastQuality::Fluent,
            ScreencastQuality::Hd,
            ScreencastQuality::Native,
        ] {
            let pixels = match quality.max_size() {
                // max_size caps the *long* side; the device here is 16:10.
                Some(size) => {
                    let scale = f64::from(size) / 3200.0;
                    native_pixels * scale * scale
                }
                None => native_pixels,
            };
            let nv12_bytes_per_frame = pixels * 1.5;
            let traffic = nv12_bytes_per_frame * f64::from(quality.max_fps());
            assert!(
                traffic <= NV12_UPLOAD_BUDGET_BYTES_PER_S,
                "{} preset needs {traffic:.0} NV12 B/s, budget is {NV12_UPLOAD_BUDGET_BYTES_PER_S:.0}",
                quality.label()
            );
        }
    }
}
