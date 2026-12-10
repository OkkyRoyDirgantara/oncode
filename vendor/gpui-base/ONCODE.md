# gpui-base 0.10.0, patched for OnCode

This is the published `gpui-base` 0.10.0 crate (Apache-2.0, see `LICENSE-APACHE`), used in place of
the crates.io copy through `[patch.crates-io]` in the workspace `Cargo.toml`. Only the change below
differs from the published source. The crate's `Cargo.lock` was left out; nothing else was removed.

## The change

**Problem.** While an accessibility client is connected, the editor described its whole text to it on
every frame: on each caret blink and each key press, `InputBaseState::render` copied the text into a
`String` twice and split all of it into graphemes, one AccessKit text run per line. On Windows a
client is nearly always connected, because any UI Automation client (system text input, the touch
keyboard, Narrator, many third-party tools) activates the window's accessibility tree, and it stays
active. A file of a few thousand lines then made every frame take hundreds of milliseconds, and the
window stopped responding. Measured on Linux with AT-SPI enabled (release build, 20,000 lines,
1.3 MB), typing 30 characters took 5.7 s instead of 0.45 s. With the patch it takes 0.44 s, and
an AT-SPI client still reads the lines around the caret, with the caret in place.

**Fix.** A multi-line editor whose text is larger than 32 KiB
(`FULL_ACCESSIBILITY_TEXT_LIMIT`) exposes about 4 KiB around the caret, in whole lines where they are
short. It does not expose its full value and ignores a whole-text SetValue. Screen readers still
read the lines around the caret as it moves, as in VS Code. Smaller texts and single-line inputs are
unchanged.

Files changed, each marked with an "OnCode patch" comment:

- `src/input/base/a11y_text.rs`: `exposes_full_accessibility_text`, `capture_excerpt`,
  `excerpt_range`, and their tests.
- `src/input/base/state.rs`: `render` skips the full `aria_value`, and
  `handle_accessibility_set_value` skips a whole-text SetValue, when the text is exposed as an
  excerpt.

## Removing the patch

Upstream fixed the same problem in gpui-base 0.12 ([#4086], [#4090], [#4110]), with a limit of
1 MiB instead of 32 KiB. When OnCode moves to gpui-kit 0.12 or later, check whether 1 MiB is small
enough (a file of a few hundred kilobytes should type smoothly on Windows), then delete this folder,
the `[patch.crates-io]` entry and the `exclude` entry in the workspace `Cargo.toml`.

[#4086]: https://github.com/longbridge/gpui-kit/issues/4086
[#4090]: https://github.com/longbridge/gpui-kit/pull/4090
[#4110]: https://github.com/longbridge/gpui-kit/pull/4110
