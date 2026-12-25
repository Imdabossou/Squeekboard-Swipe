# Notes for coding agents

A fork of Squeekboard (Rust and C, GTK 3) that adds swipe typing. Read [BUILDING.md](BUILDING.md) for commands and the source layout.

- Work on `development`; `main` only gets tested releases.
- Keep the changes to Squeekboard's own files small: new versions of it have to merge.
- `src/swipe.rs` depends on nothing else in the project. `swipe-bench` builds it by its path.
- Run `swipe-bench` before and after any change to the guessing or the word list. Don't tune on the recordings you measure with.
- With `swipe-typing` off, or on a layout without words, the keyboard must behave exactly like Squeekboard.
- Never read, keep or learn text from password fields or fields that ask not to.
- `cargo test` alone needs `GSETTINGS_SCHEMA_DIR` (a directory with the compiled schema) and `SOURCE_DIR`; `meson test` sets them.
