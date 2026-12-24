# gpui_renderer_d3d11, changed for api-er

This is [gpui_renderer_d3d11](https://crates.io/crates/gpui_renderer_d3d11) 0.3.0, Apache-2.0
(`LICENSE-APACHE`), used in place of the published one through `[patch.crates-io]` in the root
`Cargo.toml`. Two changes, both to use less memory, each marked with `api-er:` in the source:

- `directx_devices.rs`: the graphics driver starts no threads of its own.
- `directx_renderer.rs`: resizing lets go of the old depth buffer before making the new one.

When GPUI moves to a new version, take its renderer, make the two changes again and measure. If
the published one does the same by then, delete this folder and the patch.