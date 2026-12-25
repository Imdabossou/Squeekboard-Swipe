/* SPDX-License-Identifier: GPL-3.0-or-later */
/*! Swipe typing: which word a finger's path over the keys means.
 *
 * This is a library module, with no knowledge of layouts, drawing or Wayland:
 * keys are points, a path is points with times, both measured in key widths.
 *
 * Every word is a line from the middle of one of its keys to the next.
 * A path is laid along the lines of the words that begin and end near where
 * it does, each of its points on one stretch of the line, in order.
 * What it costs is how far the points are from their stretch,
 * how much the finger's direction differs from the stretch's,
 * and how far from each key the path passes.
 * How common the word is, and how often it follows the word before,
 * is weighed against that.
 */

use std::collections::HashMap;

/// A place on the keyboard, in key widths
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f32,
    pub y: f32,
}

impl Point {
    fn distance(self, other: Point) -> f32 {
        (self.x - other.x).hypot(self.y - other.y)
    }
}

/// The path is laid along the words in so many steps to a key width...
const STEP: f32 = 0.3;
/// ... but in no more than so many altogether.
const MAX_SAMPLES: usize = 96;
const LETTERS: usize = 26;
/// The most the word before may speak for a word (a logarithm)
const MOST_FOLLOWS: f32 = 5.0;
/// What a word costs that is not in the spelling asked for
const OTHER_SPELLING: f32 = 4.0;

/// What weighs how much. The values are fitted to recorded swipes.
#[derive(Clone, Debug)]
pub struct Weights {
    /// The path's points off the line
    pub line: f32,
    /// The path's direction off the line's
    pub direction: f32,
    /// The path passing a key at a distance
    pub key: f32,
    /// The same for the first and the last key
    pub first: f32,
    pub last: f32,
    /// The path's length differing from the line's
    pub length: f32,
    /// How common the word is
    pub common: f32,
    /// How well it follows the word before
    pub follows: f32,
    /// How far the pairs of words are trusted, from 0 to 1
    pub trust: f32,
    /// A turn of the path that no key explains
    pub turn: f32,
    /// Distances beyond this count no further, in key widths
    pub far: f32,
}

impl Default for Weights {
    fn default() -> Self {
        Weights {
            line: 0.4, direction: 1.3, key: 1.7, first: 3.8, last: 1.2,
            length: 0.72, common: 0.52, follows: 0.25, trust: 0.6, turn: 0.8, far: 4.0,
        }
    }
}

/// Whose spelling a word is: "colour" or "color"
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Spelling {
    Any,
    British,
    American,
}

struct Word {
    /// Where it and its keys end in the dictionary's texts and keys;
    /// they begin where the word before ends
    text_end: u32,
    keys_end: u32,
    /// The logarithm of its share of all words
    share: f32,
    /// Its number among the words that pairs are known of
    single: u32,
    spelling: Spelling,
}

/// The number of a word that no pairs are known of
const NO_SINGLE: u32 = u32::MAX;

/// The words of a language
pub struct Dictionary {
    words: Vec<Word>,
    /// All words, as they are written, one after another
    texts: String,
    /// The keys of all words (0 is a, 25 is z), none twice in a row
    keys: Vec<u8>,
    /// Words by their first and last key
    ends: Vec<Vec<u32>>,
    /// The words that pairs are known of, and how often each is seen
    singles: HashMap<Box<str>, u32>,
    counts: Vec<f32>,
    total: f32,
    /// By the word before: how often it is, and which come after how often
    pairs: HashMap<u32, (f32, Vec<(u32, f32)>)>,
    /// The words added later, by their letters
    own: HashMap<String, u32>,
}

/// The letters alone, in lower case: "don't" is "dont"
pub fn letters_of(word: &str) -> String {
    word.chars()
        .filter(|c| c.is_alphabetic())
        .flat_map(|c| c.to_lowercase())
        .collect()
}

fn keys_of(word: &str) -> Option<Vec<u8>> {
    let mut keys = Vec::new();
    for c in letters_of(word).chars() {
        let key = match c {
            'a'..='z' => c as u8 - b'a',
            _ => return None,
        };
        if keys.last() != Some(&key) {
            keys.push(key);
        }
    }
    match keys.is_empty() {
        true => None,
        false => Some(keys),
    }
}

impl Dictionary {
    /// @words has a word and its count on each line, and "gb" or "us" where
    /// only one of them writes it so, with tabs between. @pairs tells which
    /// word follows which: "total N", "words", lines of a word and its count,
    /// "pairs", lines of a word and the words after it ("the cat:12").
    /// The word before the first of a sentence is "^".
    pub fn new(words: &str, pairs: &str) -> Dictionary {
        let mut dictionary = Dictionary {
            words: Vec::new(),
            texts: String::new(),
            keys: Vec::new(),
            ends: vec![Vec::new(); LETTERS * LETTERS],
            singles: HashMap::new(),
            counts: Vec::new(),
            total: 1.0,
            pairs: HashMap::new(),
            own: HashMap::new(),
        };
        dictionary.read_pairs(pairs);
        let entries = || words.lines()
            .filter(|line| !line.starts_with('#'))
            .filter_map(|line| {
                let mut parts = line.split('\t');
                let (text, count) = (parts.next()?, parts.next()?.trim().parse::<f32>().ok()?);
                let spelling = match parts.next() {
                    Some("gb") => Spelling::British,
                    Some("us") => Spelling::American,
                    _ => Spelling::Any,
                };
                Some((text, count, spelling))
            });
        let total = entries().map(|(_, count, _)| count as f64).sum::<f64>().max(1.0) as f32;
        for (text, count, spelling) in entries() {
            dictionary.add(text, (count.max(1.0) / total).ln(), spelling);
        }
        dictionary.texts.shrink_to_fit();
        dictionary.keys.shrink_to_fit();
        dictionary.words.shrink_to_fit();
        dictionary
    }

    fn add(&mut self, text: &str, share: f32, spelling: Spelling) -> bool {
        let keys = match keys_of(text) {
            Some(keys) => keys,
            None => return false,
        };
        let ends = keys[0] as usize * LETTERS + keys[keys.len() - 1] as usize;
        self.ends[ends].push(self.words.len() as u32);
        self.texts.push_str(text);
        self.keys.extend(&keys);
        self.words.push(Word {
            text_end: self.texts.len() as u32,
            keys_end: self.keys.len() as u32,
            share,
            single: self.single(&letters_of(text)),
            spelling,
        });
        true
    }

    /// Adds a word of the owner's, as common as an everyday word.
    pub fn add_own(&mut self, text: &str) {
        // One in fifty thousand
        const SHARE: f32 = -10.8;
        let letters = letters_of(text);
        if !self.own.contains_key(&letters) && self.add(text, SHARE, Spelling::Any) {
            self.own.insert(letters, self.words.len() as u32 - 1);
        }
    }

    pub fn contains(&self, text: &str) -> bool {
        let letters = letters_of(text);
        if self.own.contains_key(&letters) {
            return true;
        }
        keys_of(text).map_or(false, |keys| {
            self.ends[keys[0] as usize * LETTERS + keys[keys.len() - 1] as usize].iter()
                .any(|index| self.keys(*index) == &keys[..]
                    && letters_of(self.text(*index)) == letters)
        })
    }

    fn text(&self, index: u32) -> &str {
        let begin = match index {
            0 => 0,
            index => self.words[index as usize - 1].text_end,
        };
        &self.texts[begin as usize..self.words[index as usize].text_end as usize]
    }

    fn keys(&self, index: u32) -> &[u8] {
        let begin = match index {
            0 => 0,
            index => self.words[index as usize - 1].keys_end,
        };
        &self.keys[begin as usize..self.words[index as usize].keys_end as usize]
    }

    fn single(&self, letters: &str) -> u32 {
        self.singles.get(letters).copied().unwrap_or(NO_SINGLE)
    }

    fn read_pairs(&mut self, pairs: &str) {
        let mut in_pairs = false;
        for line in pairs.lines().filter(|line| !line.starts_with('#')) {
            let (word, rest) = match line.split_once(' ') {
                Some(parts) => parts,
                None => {
                    in_pairs = in_pairs || line == "pairs";
                    continue;
                },
            };
            if in_pairs {
                let mut after: Vec<(u32, f32)> = rest.split(' ')
                    .filter_map(|pair| {
                        let (word, count) = pair.split_once(':')?;
                        Some((*self.singles.get(word)?, count.parse().ok()?))
                    })
                    .collect();
                after.sort_by_key(|(word, _)| *word);
                let total = after.iter().map(|(_, count)| count).sum();
                let word = match self.single(word) {
                    // The beginning of a sentence is not itself a word
                    NO_SINGLE => self.add_single(word, 0.0),
                    word => word,
                };
                self.pairs.insert(word, (total, after));
            } else if let Ok(count) = rest.parse::<f32>() {
                match word {
                    "total" if self.counts.is_empty() => self.total = count.max(1.0),
                    "sentences" if self.counts.is_empty() => {},
                    word => { self.add_single(word, count); },
                }
            }
        }
    }

    fn add_single(&mut self, word: &str, count: f32) -> u32 {
        let index = self.counts.len() as u32;
        self.singles.insert(word.into(), index);
        self.counts.push(count);
        index
    }

    /// How much likelier a word is after another than anywhere (a logarithm)
    fn follows(&self, after: &(f32, Vec<(u32, f32)>), single: u32, trust: f32) -> f32 {
        let alone = match self.counts.get(single as usize) {
            Some(count) => count / self.total,
            None => return 0.0,
        };
        let (total, after) = after;
        let seen = after.binary_search_by_key(&single, |(word, _)| *word)
            .map_or(0.0, |index| after[index].1);
        // The pairs are far from all there are: one not seen is no proof
        (trust * seen / (total * alone).max(1e-9) + 1.0 - trust).ln().min(MOST_FOLLOWS)
    }
}

/// Where the letters' keys are
#[derive(Clone)]
pub struct Keys(pub [Option<Point>; LETTERS]);

/// A word a path may mean, and how well it does (more is better)
#[derive(Clone, Debug)]
pub struct Guess {
    pub text: String,
    pub score: f32,
}

/// The same path in even steps
fn resample(path: &[Point]) -> (Vec<Point>, f32) {
    let length: f32 = path.windows(2).map(|p| p[0].distance(p[1])).sum();
    let count = ((length / STEP) as usize + 2).min(MAX_SAMPLES);
    let step = length / (count - 1) as f32;
    let mut samples = Vec::with_capacity(count);
    samples.push(path[0]);
    let mut left = step;
    for pair in path.windows(2) {
        let (mut from, to) = (pair[0], pair[1]);
        let mut distance = from.distance(to);
        while distance > 0.0 && distance >= left && samples.len() < count - 1 {
            let part = left / distance;
            from = Point {
                x: from.x + (to.x - from.x) * part,
                y: from.y + (to.y - from.y) * part,
            };
            samples.push(from);
            distance -= left;
            left = step;
        }
        left -= distance;
    }
    samples.push(path[path.len() - 1]);
    (samples, length)
}

fn squared(value: f32) -> f32 {
    value * value
}

/// The words a path may mean, the likeliest first.
/// @before is the word before, if known; "^" at a sentence's start.
pub fn guess(
    dictionary: &Dictionary,
    keys: &Keys,
    path: &[Point],
    before: Option<&str>,
    spelling: Spelling,
    weights: &Weights,
    count: usize,
) -> Vec<Guess> {
    if path.is_empty() {
        return Vec::new();
    }
    let (samples, length) = resample(path);
    let n = samples.len();
    let far = squared(weights.far);

    // The direction the finger went at each sample, over two steps
    let directions: Vec<Point> = (0..n).map(|i| {
        let (a, b) = (samples[i.saturating_sub(1)], samples[(i + 1).min(n - 1)]);
        let d = a.distance(b).max(1e-3);
        Point { x: (b.x - a.x) / d, y: (b.y - a.y) / d }
    }).collect();
    // How sharply it turned there: 0 straight on, 1 back the way it came
    let turns: Vec<f32> = (0..n).map(|i| {
        if i < 2 || i + 2 >= n {
            return 0.0;
        }
        let (a, b, c) = (samples[i - 2], samples[i], samples[i + 2]);
        let (u, v) = (a.distance(b).max(1e-3), b.distance(c).max(1e-3));
        let cos = ((b.x - a.x) * (c.x - b.x) + (b.y - a.y) * (c.y - b.y)) / (u * v);
        (1.0 - cos) / 2.0
    }).collect();

    // What each sample costs as the place of each key
    let mut at_key = vec![0f32; LETTERS * n];
    for (key, place) in keys.0.iter().enumerate() {
        if let Some(place) = place {
            for (i, sample) in samples.iter().enumerate() {
                let d = squared(sample.x - place.x) + squared(sample.y - place.y);
                at_key[key * n + i] = d.min(far) * weights.key - turns[i] * weights.turn;
            }
        }
    }

    // What each sample costs on the stretch between two keys, as needed.
    // Weighed by the step, so that a path's sampling doesn't matter.
    let step = length / (n - 1) as f32;
    let mut stretches: Vec<Option<Vec<f32>>> = vec![None; LETTERS * LETTERS];
    let stretch = |from: Point, to: Point| -> Vec<f32> {
        let d = from.distance(to).max(1e-3);
        let along = Point { x: (to.x - from.x) / d, y: (to.y - from.y) / d };
        (0..n).map(|i| {
            let (x, y) = (samples[i].x - from.x, samples[i].y - from.y);
            let part = (x * along.x + y * along.y).clamp(0.0, d);
            let off = squared(x - along.x * part) + squared(y - along.y * part);
            let cos = directions[i].x * along.x + directions[i].y * along.y;
            step * (off.min(far) * weights.line + (1.0 - cos) * weights.direction)
        }).collect()
    };

    let near = |point: Point| -> Vec<(usize, f32)> {
        let mut all: Vec<(usize, f32)> = keys.0.iter().enumerate()
            .filter_map(|(key, place)| Some((key, place.as_ref()?.distance(point))))
            .collect();
        all.sort_by(|a, b| a.1.total_cmp(&b.1));
        let nearest = all.first().map(|(_, d)| *d).unwrap_or(0.0);
        all.retain(|(_, d)| *d < (nearest + 1.0).max(1.6));
        all
    };
    let firsts = near(samples[0]);
    let lasts = near(samples[n - 1]);
    let after = before.and_then(|word| dictionary.pairs.get(&match word {
        "^" => dictionary.single("^"),
        word => dictionary.single(&letters_of(word)),
    }));

    // The best so far, and what a word must do better than to be among them
    let mut best: Vec<(f32, u32)> = Vec::with_capacity(count + 1);
    let keep = |best: &mut Vec<(f32, u32)>, score: f32, index: u32| -> f32 {
        let place = best.partition_point(|(other, _)| *other >= score);
        best.insert(place, (score, index));
        best.truncate(count);
        match best.len() == count {
            true => best[count - 1].0,
            false => f32::NEG_INFINITY,
        }
    };
    let mut enough = f32::NEG_INFINITY;
    // Nearest keys first: the sooner good words are found, the fewer are weighed
    let mut ends: Vec<(f32, usize, usize)> = firsts.iter()
        .flat_map(|(first, first_d)| lasts.iter().map(move |(last, last_d)| (
            squared(*first_d) * weights.first + squared(*last_d) * weights.last,
            *first, *last,
        )))
        .collect();
    ends.sort_by(|a, b| a.0.total_cmp(&b.0));
    let mut costs = vec![0f32; n];
    let mut next = vec![0f32; n];
    for (ends, first, last) in ends {{
            'words: for index in &dictionary.ends[first * LETTERS + last] {
                let word = &dictionary.words[*index as usize];
                let word_keys = dictionary.keys(*index);
                let mut line = 0.0;
                for pair in word_keys.windows(2) {
                    match (keys.0[pair[0] as usize], keys.0[pair[1] as usize]) {
                        (Some(a), Some(b)) => line += a.distance(b),
                        _ => continue 'words,
                    }
                }
                // Not worth a closer look
                if line > length * 1.6 + 2.0 || length > line * 1.9 + 2.5 {
                    continue;
                }
                let ratio = ((line + 1.0) / (length + 1.0)).ln();
                let mut score = word.share * weights.common
                    - ends
                    - squared(ratio) * 10.0 * weights.length;
                if spelling != Spelling::Any && word.spelling != Spelling::Any
                    && word.spelling != spelling
                {
                    score -= OTHER_SPELLING;
                }
                // What the turns at its keys may still earn it, and the word before
                let turns = weights.turn * word_keys.len() as f32;
                if score + turns + weights.follows * MOST_FOLLOWS < enough {
                    continue;
                }
                if let Some(after) = after {
                    score += dictionary.follows(after, word.single, weights.trust) * weights.follows;
                }

                let stretch_count = word_keys.len() - 1;
                if stretch_count == 0 {
                    // One key: everything the finger did is off it
                    score -= step * (0..n).map(|i| at_key[first * n + i].max(0.0)).sum::<f32>();
                    enough = keep(&mut best, score, *index);
                    continue;
                }
                // costs[i]: samples up to i laid along the stretches so far
                for (s, pair) in word_keys.windows(2).enumerate() {
                    let (from, to) = (pair[0] as usize, pair[1] as usize);
                    let id = from * LETTERS + to;
                    if stretches[id].is_none() {
                        stretches[id] = Some(stretch(
                            keys.0[from].unwrap(), keys.0[to].unwrap(),
                        ));
                    }
                    let on = stretches[id].as_ref().unwrap();
                    if s == 0 {
                        let mut sum = 0.0;
                        for i in 0..n {
                            sum += on[i];
                            costs[i] = sum;
                        }
                    } else {
                        // The key between two stretches is at one of the samples
                        let at = &at_key[from * n..(from + 1) * n];
                        let mut sum = f32::INFINITY;
                        for i in 0..n {
                            // This stretch begins at i, or did before
                            sum = (sum + on[i]).min(costs[i] + at[i]);
                            next[i] = sum;
                        }
                        std::mem::swap(&mut costs, &mut next);
                    }
                    let least = costs[..n].iter().copied().fold(f32::INFINITY, f32::min);
                    if score - least + turns < enough {
                        continue 'words;
                    }
                }
                score -= costs[n - 1];
                if score > enough {
                    enough = keep(&mut best, score, *index);
                }
            }
        }
    }
    best.into_iter()
        .map(|(score, index)| Guess {
            text: dictionary.text(index).to_string(),
            score,
        })
        .collect()
}

#[cfg(test)]
mod test {
    use super::*;

    const WORDS: &str = "# comment\nhello\t900\nhelp\t800\nhell\t300\nwas\t5000\n\
        we\t5000\nwe're\t900\nwere\t300\nto\t9000\ntoo\t800\nas\t3000\ngold\t100\n\
        cat\t100\ncar\t100\nworld\t700\ncolor\t50\tus\ncolour\t30\tgb\nI\t9000\n";
    const PAIRS: &str = "# comment\ntotal 1000\nsentences 10\nwords\ncat 10\ncar 10\nthe 90\n\
        pairs\n^ the:9\nthe cat:9 the:1\n";

    fn keys() -> Keys {
        let mut keys = [None; LETTERS];
        for (row, (letters, x)) in [("qwertyuiop", 0.5), ("asdfghjkl", 1.0), ("zxcvbnm", 2.0)]
            .iter().enumerate()
        {
            for (i, c) in letters.bytes().enumerate() {
                keys[(c - b'a') as usize] = Some(Point {
                    x: x + i as f32,
                    y: (row as f32 + 0.5) * 1.4,
                });
            }
        }
        Keys(keys)
    }

    /// A finger that goes from key to key, a little off each
    fn swipe(word: &str) -> Vec<Point> {
        let places: Vec<Point> = word.bytes().enumerate().map(|(i, c)| {
            let place = keys().0[(c - b'a') as usize].unwrap();
            let off = [0.2, -0.15, 0.1][i % 3];
            Point { x: place.x + off, y: place.y - off }
        }).collect();
        let mut path = vec![places[0]];
        for pair in places.windows(2) {
            for i in 1..=10 {
                let part = i as f32 / 10.0;
                path.push(Point {
                    x: pair[0].x + (pair[1].x - pair[0].x) * part,
                    y: pair[0].y + (pair[1].y - pair[0].y) * part,
                });
            }
        }
        path
    }

    fn first(dictionary: &Dictionary, word: &str, before: Option<&str>, spelling: Spelling)
        -> String
    {
        guess(dictionary, &keys(), &swipe(word), before, spelling, &Weights::default(), 4)
            [0].text.clone()
    }

    #[test]
    fn finds_words() {
        let dictionary = Dictionary::new(WORDS, PAIRS);
        for word in ["hello", "was", "world", "as", "gold"] {
            assert_eq!(first(&dictionary, word, None, Spelling::Any), word);
        }
    }

    #[test]
    fn same_keys_most_common_first() {
        let dictionary = Dictionary::new(WORDS, PAIRS);
        let guesses = guess(
            &dictionary, &keys(), &swipe("were"), None, Spelling::Any, &Weights::default(), 4,
        );
        assert_eq!(guesses[0].text, "we're");
        assert_eq!(guesses[1].text, "were");
    }

    #[test]
    fn word_before() {
        let dictionary = Dictionary::new(WORDS, PAIRS);
        // Between the r and the t
        let mut path = swipe("cat");
        let last = path.len() - 1;
        for (i, point) in path.iter_mut().enumerate().skip(last - 9) {
            point.x -= 0.42 * (i + 10 - last) as f32 / 10.0;
        }
        let with = |before| guess(
            &dictionary, &keys(), &path, before, Spelling::Any, &Weights::default(), 2,
        );
        let gap = |guesses: Vec<Guess>| {
            let of = |text| guesses.iter().find(|g| g.text == text).unwrap().score;
            of("cat") - of("car")
        };
        assert!(gap(with(Some("The"))) > gap(with(None)) + 0.3);
        // Not a word: no harm
        assert_eq!(gap(with(Some("...")) ), gap(with(None)));
    }

    #[test]
    fn spelling() {
        let dictionary = Dictionary::new(WORDS, PAIRS);
        let path = "colour";
        assert_eq!(first(&dictionary, path, None, Spelling::British), "colour");
        assert_eq!(first(&dictionary, "color", None, Spelling::American), "color");
    }

    #[test]
    fn own_words() {
        let mut dictionary = Dictionary::new(WORDS, PAIRS);
        assert!(!dictionary.contains("Omarchy"));
        assert!(dictionary.contains("were"));
        assert!(!dictionary.contains("weer"));
        dictionary.add_own("Omarchy");
        dictionary.add_own("omarchy");
        dictionary.add_own("123");
        assert!(dictionary.contains("omarchy"));
        assert_eq!(first(&dictionary, "omarchy", None, Spelling::Any), "Omarchy");
    }

    #[test]
    fn odd_paths() {
        let dictionary = Dictionary::new(WORDS, PAIRS);
        let none = Keys([None; LETTERS]);
        let spot = Point { x: 3.0, y: 1.0 };
        let far = Point { x: -90.0, y: 1e6 };
        for path in [vec![], vec![spot], vec![spot; 50], vec![far, spot, far]] {
            for keys in [&keys(), &none] {
                for guess in guess(
                    &dictionary, keys, &path, Some("^"), Spelling::Any, &Weights::default(), 4,
                ) {
                    assert!(guess.score.is_finite());
                }
            }
        }
        let empty = Dictionary::new("", "");
        assert!(guess(
            &empty, &keys(), &swipe("was"), None, Spelling::Any, &Weights::default(), 4,
        ).is_empty());
    }
}
