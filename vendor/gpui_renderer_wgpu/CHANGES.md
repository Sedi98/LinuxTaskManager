# Why this copy exists

This is `gpui_renderer_wgpu` 0.3.0 from crates.io (Apache-2.0, `LICENSE-APACHE`), used through
`[patch.crates-io]` in the root `Cargo.toml`.

The one change in behavior: a window's GPU context is made with Vulkan alone when that gives a
discrete or integrated GPU. Only otherwise is OpenGL loaded too, as the original always does.
Loading it keeps Mesa's OpenGL driver and LLVM in memory, about 37 MB on an Intel laptop.

- `src/wgpu_context.rs`: `instance_of` takes the backends.
- `src/wgpu_renderer.rs`: `new_context`, used by `new` and `recover`.
- `Cargo.toml`: benches, dev-dependencies and lints left out.

`tools/check/run.sh renderer` checks both ways. When `gpui-kit` brings another version of this crate,
Cargo warns that the patch was not used: copy the new one here and make the change again, or drop the
patch if it does this by itself.
