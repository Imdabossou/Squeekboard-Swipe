// SPDX-License-Identifier: GPL-3.0-or-later
//! How often swipe typing guesses the right word, measured on recorded swipes.
//!
//! usage: cargo run --release -- [--misses] SWIPES.tsv...
//!
//! convert.py makes the .tsv files. One line is one swipe: the word, who wrote
//! it, its place in the sentence, the height of a row in key widths, the points.

#[allow(dead_code)]
#[path = "../../src/swipe.rs"]
mod swipe;

use std::fs::read_to_string;
use std::time::Instant;
use swipe::{guess, letters_of, Dictionary, Keys, Point, Spelling, Weights};

struct Swipe {
    word: String,
    writer: String,
    place: i32,
    row_height: f32,
    path: Vec<Point>,
}

fn qwerty(row_height: f32) -> Keys {
    let mut keys = [None; 26];
    let rows = [("qwertyuiop", 0.5), ("asdfghjkl", 1.0), ("zxcvbnm", 2.0)];
    for (row, (letters, left)) in rows.iter().enumerate() {
        for (i, letter) in letters.bytes().enumerate() {
            keys[(letter - b'a') as usize] =
                Some(Point { x: left + i as f32, y: (row as f32 + 0.5) * row_height });
        }
    }
    Keys(keys)
}

fn parse(line: &str) -> Option<Swipe> {
    let mut fields = line.split('\t');
    let word = fields.next()?.to_string();
    let writer = fields.next()?.to_string();
    let place = fields.next()?.parse().ok()?;
    let row_height = fields.next()?.parse().ok()?;
    let mut path = Vec::new();
    for point in fields.next()?.split(' ') {
        let mut numbers = point.split(',').map(|n| n.parse::<f32>());
        path.push(Point { x: numbers.next()?.ok()?, y: numbers.next()?.ok()? });
    }
    Some(Swipe { word, writer, place, row_height, path })
}

/// The word before, if it is known; "^" is the start of a sentence
fn before(swipes: &[Swipe], i: usize) -> Option<&str> {
    if swipes[i].place == 0 {
        return Some("^");
    }
    let last = &swipes[i.checked_sub(1)?];
    (last.writer == swipes[i].writer && last.place + 1 == swipes[i].place).then_some(&last.word)
}

/// How many words were guessed first, and among the first four, of how many
fn measure(dictionary: &Dictionary, swipes: &[Swipe], misses: bool) -> (usize, usize, usize, f32) {
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    let weights = Weights::default();
    let count = |thread: usize| {
        let (mut first, mut offered, mut all, mut slowest) = (0, 0, 0, 0f32);
        for i in (thread..swipes.len()).step_by(threads) {
            let swipe = &swipes[i];
            if swipe.word.len() < 2 {
                continue;
            }
            let start = Instant::now();
            let words = guess(dictionary, &qwerty(swipe.row_height), &swipe.path,
                before(swipes, i), Spelling::Any, &weights, 4);
            slowest = slowest.max(start.elapsed().as_secs_f32() * 1000.0);
            all += 1;
            let place = words.iter().position(|word| letters_of(&word.text) == swipe.word);
            first += (place == Some(0)) as usize;
            offered += place.is_some() as usize;
            if misses && place != Some(0) {
                let words: Vec<&str> = words.iter().map(|word| word.text.as_str()).collect();
                println!("{:16}{}", swipe.word, words.join(" "));
            }
        }
        (first, offered, all, slowest)
    };
    std::thread::scope(|scope| {
        let handles: Vec<_> = (0..threads).map(|t| scope.spawn(move || count(t))).collect();
        handles.into_iter().map(|handle| handle.join().unwrap())
            .fold((0, 0, 0, 0f32), |a, b| (a.0 + b.0, a.1 + b.1, a.2 + b.2, a.3.max(b.3)))
    })
}

fn main() {
    let words = concat!(env!("CARGO_MANIFEST_DIR"), "/../words/en");
    let dictionary = Dictionary::new(
        &read_to_string(format!("{words}.txt")).expect("words/en.txt"),
        &read_to_string(format!("{words}.pairs")).expect("words/en.pairs"),
    );
    let (options, files): (Vec<_>, Vec<_>) =
        std::env::args().skip(1).partition(|argument| argument.starts_with("--"));
    let misses = options.iter().any(|option| option == "--misses");
    for file in files {
        let text = read_to_string(&file).unwrap_or_else(|error| panic!("{file}: {error}"));
        let swipes: Vec<Swipe> = text.lines().filter_map(parse).collect();
        let (first, offered, all, slowest) = measure(&dictionary, &swipes, misses);
        let share = |n: usize| 100.0 * n as f32 / all.max(1) as f32;
        println!("{file}: {all} swipes, first {:.1} %, among four {:.1} %, slowest {slowest:.1} ms",
            share(first), share(offered));
    }
}
