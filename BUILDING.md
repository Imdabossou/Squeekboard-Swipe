# Building Squeekboard-Swipe

## Requirements

Rust, meson, GTK 3, feedbackd, gnome-desktop 3, wayland-protocols and libbsd: the same as for Squeekboard. On Arch Linux, `makepkg -s` in `pkgbuild/` installs them.

## Build and install

```sh
meson setup _build --buildtype=release
meson compile -C _build
sudo meson install -C _build
```

## Tests

```sh
meson test -C _build
```

## How good the guesses are

`swipe-bench/` measures them on recorded swipes, such as [FUTO's](https://huggingface.co/datasets/futo-org/swipe.futo.org) (MIT):

```sh
swipe-bench/convert.py RECORDINGS.jsonl > swipes.tsv
cd swipe-bench && cargo run --release -- ../swipes.tsv    # add --misses to see the wrong ones
```

## The word list

`words/en.txt` is made by a script from FrequencyWords' `en_50k.txt` and hunspell's large English dictionaries:

```sh
words/make-words en_50k.txt /usr/share/hunspell > words/en.txt
```

[words/WORDS](words/WORDS) says where everything comes from.

## How it is put together

| File | What it does |
| --- | --- |
| `src/swipe.rs` | Which word a path means. Knows nothing of keyboards on screens |
| `src/swiping.rs` | The touch, the words shown, spaces, capitals and learning |
| `src/layout.rs`, `src/submission.rs`, `src/imservice.rs`, `src/drawing.rs` | Squeekboard's own, with calls to the two above |
| `words/` | The word list, and which word follows which |

A new version of Squeekboard is merged with `git merge vX.Y.Z` from its repository.
