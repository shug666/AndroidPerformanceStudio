# 镜像渲染层结构性优化评估：NV12 直传 vs 动态纹理复用

日期：2026-12-04。状态：**已决策——方案 B 已实施**（ADR 0044，2026-12-05；
vendor gpui-pre + gpui-pre-wgpu，Nv12Sprite 两平面动态纹理 + shader YUV→RGB，
对拍测试 worst |delta| 3 ≤ 4，真机 22–26 fps 达设备产能上限，CPU 转换归零）。
以下原始评估保留作决策依据。
背景：ADR 0043 把「原生」档的显示闸门放开后，显示帧率已经顶到设备编码器产能
（TB710FU 3200×2000 ≈ 19.5 AU/s，实测显示 12–27 fps）。本文评估继续向 scrcpy
看齐所需的结构性改动——什么时候值得做、做哪一种、工作量与风险。

## 现状与 scrcpy 的差距（每次 promoted 帧）

| 环节 | APS 现状 | scrcpy |
|---|---|---|
| 解码 | ffmpeg CLI `-hwaccel auto`，NV12 自动下载到系统内存 | MediaCodec/FFmpeg 硬解，帧留在 GPU |
| YUV→RGB | UI 进程内 yuvutils 转换，3200×2000 实测 4.9 ms/帧（最差 11.4 ms）+ 2.3 ms 的 25.6 MB 分配 | 无——GPU shader 内完成 |
| 上传字节 | BGRA 25.6 MB/帧 | NV12 9.6 MB/帧（2.7× 差距） |
| 纹理 | 每帧新建 atlas tile（etagere 分配）+ swizzle 拷贝 + `queue.write_texture`，旧 tile 经 `drop_image` 释放 | 两个常驻纹理，`glTexSubImage2D` 原地更新 |

原生档全速（30 fps 满打满算）= 768 MiB/s 上传 + ~1.5 GB/s 的 CPU 拷贝；
scrcpy 同场景 288 MiB/s（NV12 30fps）、576 MiB/s（60fps），且零 CPU 转换。
本机（UHD 630）实测 768 MiB/s 预算下 10 分钟交互长跑 allocstall 仅 11 次、
RSS 平稳——参数级方案已经安全，但字节差距是结构性的。

## 渲染栈事实（决定改哪里）

- gpui-kit 0.9.0（组件库）依赖 **gpui-pre 0.3.11** = "snapshot of zed@f816e1f"
  （crates.io 快照）与 **gpui-pre-wgpu 0.3.11**（wgpu 30 渲染后端）。
- 贴图路径：`window.rs::paint_image` → `sprite_atlas.get_or_insert_with((image_id, frame_index))`
  → wgpu_atlas `insert`（etagere 分配 + `swizzle_upload_data` BGRA→RGBA 拷贝 +
  `queue.write_texture`）→ `flush_uploads`。同一 image_id 只上传一次，
  释放只能走 `App::drop_image`（0041 的 retired 队列就是这么用的）。
- 两个 crate 都从 crates.io 引入、workspace 用 `=0.9.0` 精确 pin：上游不会漂移，
  vendor 的维护成本是「升级 gpui-kit 时重放补丁」，不是持续跟主干。

## 方案 A：动态纹理复用（retained texture re-upload）

给 `RenderImage` 加 dynamic 标记；`paint_image` 对 dynamic 图像改调
`sprite_atlas.replace(key, bytes)`——同一 tile 原地重上传（跳过 etagere 分配、
跳过纹理创建、跳过 drop/alloc 循环），swizzle 与 write_texture 保留。

- 工作量：vendor gpui-pre + gpui-pre-wgpu 到 third_party（机械工作），补丁
  约 150–250 行（window.rs 分支 + atlas `replace` + RenderImage 标记 + img 元素透传）。
  估计 2–3 人日含测试。
- 收益：消除每帧 tile 分配/释放抖动（0040/0041 事故的根因类），预算可进一步上调；
  不减少字节、不去掉 CPU 转换。
- 风险：渲染器是全应用共用的；dynamic 路径必须 feature/标记隔离，只在镜像
  img 元素生效，否则回归面是整个应用。

## 方案 B：NV12 两平面纹理 + shader 转换（scrcpy 同构）

新增 AtlasTextureKind（R8Unorm ×2 或 Rg8）+ 新 primitive（Nv12Sprite：y_tile +
uv_tile）+ WGSL 片段着色器（BT.709 limited → sRGB）+ 渲染管线绑定 + img 元素
变体；镜像 promotion 直接上传 NV12 两个平面，YUV→RGB 完全交给 GPU。

- 工作量：同样的 vendor 前置，补丁横跨 scene.rs / wgpu_atlas.rs /
  wgpu_renderer.rs / shaders.wgsl / gpui-pre 元素层，约 500–800 行。
  估计 1–2 人周含对拍测试（shader 输出 vs yuvutils 现有输出，最大通道差 ≤4，
  沿用 nv12_check 的验证口径）。
- 收益：上传字节 25.6 → 9.6 MB/帧（原生 30fps = 288 MiB/s，正好是 scrcpy
  量级）；CPU 转换与 25.6 MB 分配完全消失；未来设备端能产 60fps 时管线可承载
  （576 MiB/s = scrcpy 实测量级）。这是「完全看齐」的终局形态。
- 风险：色彩矩阵目前硬编码 BT.709（与现状一致，SPS VUI 动态解析是独立待办）；
  wgpu 原语改动需要设备丢失/纹理回收路径回归。

## 建议

- 现状（ADR 0043）已达成「本机 scrcpy 可见帧率对齐」：显示 = 设备产能，
  长跑稳定，参数级改动、可回滚（env 开关）。
- **方案 B 值得做**的触发条件（满足其一）：① 需要原生档 60fps（设备升级后
  编码器产能放开）；② 弱 iGPU 宿主在 768 MiB/s 预算下出现 allocstall 压力
  （用 APS_MIRROR_UPLOAD_CAP 降级前先评估 B）；③ 想省掉每 promoted 帧
  ~7 ms 的 CPU 转换与 25.6 MB 分配。
- 若只为消除分配抖动、不追字节，先做方案 A（便宜一档），它也是 B 的 vendor 前置。
- 两方案都要求 vendor gpui-pre + gpui-pre-wgpu 并在 ADR 中记录 pin 与重放
  补丁的升级流程；建议 vendor 时同时冻结 Cargo.lock 里 wgpu 30 系列。
