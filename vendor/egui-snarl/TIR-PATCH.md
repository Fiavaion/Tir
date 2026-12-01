# egui-snarl 0.12.0, patched for Tír

This is egui-snarl 0.12.0 from crates.io (MIT OR Apache-2.0, by Zakarum; see LICENSE-MIT and
LICENSE-APACHE), used through `[patch.crates-io]` in the workspace `Cargo.toml`.

Two changes, in `src/ui.rs` (search for "Tír patch"):

- A wire drawn behind the nodes is not hovered while the pointer is over a node. Upstream
  registers a click widget over the whole canvas for the hovered wire, after the nodes, so it
  took the click of any node widget drawn over a wire (fix request T-016: the View flag did
  nothing), and a right-click there disconnected the wire behind the node. egui-snarl 0.13.0
  has the same code.
- The graph menu (the empty canvas's right-click menu) closes on a click outside it, not on
  any click. Upstream's `Response::context_menu` closes it on every click, so ticking the
  menu's Beginner palette checkbox closed it (fix request T-017). Tír's menu entries call
  `ui.close()` themselves.

`src/ui/wire.rs` also drops `use core::f32;`, so its three `f32::NAN` are the associated
constant, not the deprecated module one, and the build prints no warnings (path dependencies
are not lint-capped).

To upgrade: take the new release, reapply the change, and run the canvas and film tests.
