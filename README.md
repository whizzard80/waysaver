# waysaver

Tiny procedural Wayland wallpaper — **OpenGL ES 2** fragment shader on a `zwlr_layer_shell_v1` background surface.

No CPU framebuffer, no images: one fullscreen triangle, color from math (`uv`, `time`).
Wayland frame callbacks pace a low-power 20fps animation without polling.

```bash
cargo build --release
pkill awww-daemon; pkill swaybg   # if needed
./target/release/waysaver shaders/gradient.shd
./target/release/waysaver shaders/smoke.shd
./target/release/waysaver shaders/rectangles.shd
./target/release/waysaver shaders/shapes.shd
./target/release/waysaver shaders/hills.shd
./target/release/waysaver shaders/canyon.shd
```

Needs: layer-shell compositor, `libEGL`, `libGLESv2`, `libwayland-egl`.

Namespace: `waysaver`.

## Shader files

The engine loads one OpenGL ES 2 fragment shader from disk at startup. Shader
files may use:

```glsl
uniform float u_time; // elapsed seconds (optional)
uniform vec2 u_resolution; // output width and height (optional)
varying vec2 v_uv;    // normalized screen position: 0.0 to 1.0
```

Each shader owns its complete visual effect; the Wayland/EGL engine contains no
effect-specific code. Included shaders live in [`shaders/`](shaders/).
