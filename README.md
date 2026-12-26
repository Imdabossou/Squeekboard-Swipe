# Squeekboard-Swipe

**Swipe typing for Linux phones.** Put a finger on the first letter of a word, slide it over the others, and lift it: the word is written.

This is [Squeekboard](https://gitlab.gnome.org/World/Phosh/squeekboard), the on-screen keyboard many Linux phones already use, with swipe typing built in. Everything else works as before: tap whenever you like, with the same layouts, the same themes and the same settings.

| Sliding | Lifted |
| --- | --- |
| ![A finger's trail over the letters, and the word "tomorrow" above them](doc/swipe/sliding.png) | ![The word typed, with three others above the letters](doc/swipe/typed.png) |

## What it does

- **Guesses while you slide.** The word it is thinking of is shown above the letters, and a line follows your finger.
- **Offers other words.** Up to three more appear when you lift your finger. Tap one to swap it in.
- **Spaces and capitals for you.** A space goes between words, and a sentence starts with a capital letter.
- **One Backspace** straight after a swipe removes the whole word.
- **Slide off the top** of the keyboard and lift your finger to type nothing.
- **Learns your words.** A name you type twice letter by letter can be swiped from then on.
- **Private.** Everything happens on the phone. Nothing is sent anywhere, and nothing is learned from passwords or from terminals.
- **Stays out of the way** in password, PIN and number fields, where every touch is a tap.

On recordings of real people swiping everyday sentences, the first guess is right 9 times out of 10, and the right word is among the four shown 97 times out of 100.

## Limits

- English only for now, with the US, British and Australian layouts. Other layouts type by tapping, as before.
- It needs a keyboard layout with the letters on it, and an app that takes text the usual Wayland way.
- With swipe typing on, a letter is typed when you lift your finger, not when you touch the key.
- It is new. Please [report](https://github.com/Imdabossou/Squeekboard-Swipe/issues) words it keeps getting wrong.

## Install

On Arch Linux and Arch-based phone systems, this package takes the place of `squeekboard`:

```sh
git clone https://github.com/Imdabossou/Squeekboard-Swipe
cd Squeekboard-Swipe/pkgbuild
makepkg -si
```

Then restart the keyboard, or the phone. For other systems see [BUILDING.md](BUILDING.md).

## Settings

| To | Run |
| --- | --- |
| Turn swipe typing off (or `true` for on) | `gsettings set sm.puri.Squeekboard swipe-typing false` |
| Prefer one spelling: `british`, `american` or `any` | `gsettings set sm.puri.Squeekboard swipe-typing-spelling british` |
| Stop it learning words | `gsettings set sm.puri.Squeekboard swipe-typing-learns false` |

The words it has learned are in `~/.local/share/squeekboard/own-words.txt`. Delete the file and restart the keyboard to make it forget them.

## Credits

- [Squeekboard](https://gitlab.gnome.org/World/Phosh/squeekboard) by Purism and its contributors. Its own readme is [here](doc/squeekboard.md).
- Word counts from [FrequencyWords](https://github.com/hermitdave/FrequencyWords), spelling from [SCOWL](http://wordlist.aspell.net), and which word follows which from [Tatoeba](https://tatoeba.org)'s sentences, counted by W4HO.
- Tuned with the swipes people gave to [FUTO](https://swipe.futo.org).

Licence: GPL-3.0-or-later, as Squeekboard. The word lists have their own: see [words/WORDS](words/WORDS).
