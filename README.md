# waysaver

Tiny procedural Wayland wallpaper — **OpenGL ES 2** fragment shader on a `zwlr_layer_shell_v1` background surface.

No CPU framebuffer, no images: one fullscreen triangle, color from math (`uv`, `time`).
Wayland frame callbacks automatically match the compositor/output refresh rate.

```bash
cargo build --release
pkill awww-daemon; pkill swaybg   # if needed
./target/release/waysaver
```

Needs: layer-shell compositor, `libEGL`, `libGLESv2`, `libwayland-egl`.

Namespace: `waysaver`. Shader lives in [`src/gpu.rs`](src/gpu.rs) (`FS`).
