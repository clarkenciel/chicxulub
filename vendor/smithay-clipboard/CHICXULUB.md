# Why this copy is here

This is smithay-clipboard 0.7.3 from crates.io, with one addition: `src/drag.rs`,
and the calls to it from the data device handler in `src/state.rs`. Its examples
and their dependencies are left out.

winit 0.30 doesn't report files dragged onto a window on Wayland. A client can
listen for itself, but KWin tells a drag to only one data device of a client,
the first it made. In an iced program that is always the clipboard's, and the
clipboard ignores drags. So the clipboard's is where they have to be heard.

`Cargo.toml` puts it in place of the original with `[patch.crates-io]`. It can go
once winit reports drags on Wayland and iced uses that winit.
