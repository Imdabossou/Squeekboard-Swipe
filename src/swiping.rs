/* SPDX-License-Identifier: GPL-3.0-or-later */
/*! Swipe typing: from the finger on the keys to the word in the application.
 *
 * `swipe` knows which word a path means. This module follows the finger,
 * keeps the text before the cursor as far as it is known
 * (for the space before a word, and its capital),
 * and holds what is shown for it: the finger's trail, and other words
 * the path may have meant, in place of the keys above the letters.
 *
 * A letter is typed when the finger is lifted, not when it is put down,
 * because until then it may be the beginning of a word.
 */

use std::cell::RefCell;
use std::collections::{ HashMap, VecDeque };
use std::ffi::CString;
use std::fs;
use std::io::Write;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::mpsc;
use std::thread;
use std::time::{ Duration, Instant };

use gio::prelude::SettingsExt;
use gtk::prelude::WidgetExt;
use glib::translate::FromGlibPtrNone;

use crate::action::Action;
use crate::imservice::{ ContentHint, ContentPurpose };
use crate::layout::{ ButtonPosition, LatchedState, Layout, LayoutData };
use crate::layout::c::{ EekGtkKeyboard, Point, Transformation };
use crate::submission::{ Submission, Timestamp };
use crate::swipe::{ self, Dictionary, Guess, Spelling };
use crate::xdg;


/// How far a finger goes before it means a word, in key widths
const BEGINS: f64 = 0.7;
/// How far above the highest letters' middle a finger has left the keyboard,
/// in key widths. Between the two is room to overshoot, and often a row of keys.
const LEAVES: f64 = 2.0;
/// How long the other words stay
const SHOWN_FOR: Duration = Duration::from_secs(6);
/// How many of them there are
const OFFERED: usize = 3;
/// How long an application gets to act on Backspace before a word follows
const AFTER_ERASING: Duration = Duration::from_millis(60);
/// How long the trail is
const TRAIL: Duration = Duration::from_millis(450);
/// The word under way is guessed again no more often than this
const GUESS_EVERY: Duration = Duration::from_millis(80);
/// A word typed letter by letter this often is a word of the owner's
const LEARNED_AT: u32 = 2;

thread_local! {
    /// The name of the layout on screen: its words are in a file named after it
    static LAYOUT_NAME: RefCell<String> = RefCell::new(String::new());
}

/// Called when a layout is loaded
pub fn use_layout_name(name: &str) {
    LAYOUT_NAME.with(|n| *n.borrow_mut() = name.to_string());
}

/// The text before the cursor, as far as it is known
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Tail {
    text: String,
    /// Nothing is before the text. Otherwise something may be.
    whole: bool,
}

/// This much text says all there is to know
const TAIL_LENGTH: usize = 80;

impl Tail {
    fn push(&mut self, text: &str) {
        self.text.push_str(text);
        self.trim();
    }

    fn trim(&mut self) {
        let count = self.text.chars().count();
        if count > TAIL_LENGTH {
            self.text = self.text.chars().skip(count - TAIL_LENGTH).collect();
            self.whole = false;
        }
    }

    fn pop(&mut self, count: usize) {
        for _ in 0..count {
            if self.text.pop().is_none() {
                break;
            }
        }
    }

    fn from_told(text: &str, cursor: usize) -> Tail {
        let mut tail = Tail {
            text: text.get(..cursor).unwrap_or(text).to_string(),
            whole: true,
        };
        tail.trim();
        // The text told of need not be all there is
        if cursor > 1000 {
            tail.whole = false;
        }
        tail
    }

    /// Whether what an application says is before the cursor is this
    fn is_told_as(&self, told: &Tail) -> bool {
        match self.whole && told.whole {
            true => self.text == told.text,
            false => {
                let length = self.text.len().min(told.text.len());
                (length > 0 || self.text == told.text)
                    && self.text.as_bytes()[self.text.len() - length..]
                        == told.text.as_bytes()[told.text.len() - length..]
            },
        }
    }

    /// Whether a word that follows needs a space before it
    fn wants_space(&self) -> bool {
        match self.text.chars().last() {
            None => false,
            Some('"') => {
                // The second of two closes what was said
                self.text.chars().filter(|c| *c == '"').count() % 2 == 0
            },
            Some(c) => c.is_alphanumeric() || ".,!?;:)]}%…”’".contains(c),
        }
    }

    /// Whether a sentence begins here
    fn begins_sentence(&self) -> bool {
        let text = self.text.trim_end_matches([' ', '"', '“', '(']);
        match text.chars().last() {
            None => self.whole,
            Some('\n') | Some('?') | Some('!') => true,
            Some('.') => {
                // "e.g." and "..." don't end one
                let word = text.rsplit([' ', '\n']).next().unwrap_or("");
                !word[..word.len() - 1].contains('.')
            },
            _ => false,
        }
    }

    /// The word before, "^" at the beginning of a sentence
    fn word_before(&self) -> Option<String> {
        if self.begins_sentence() {
            return Some("^".into());
        }
        let word: String = self.text.trim_end_matches(' ')
            .chars().rev()
            .take_while(|c| c.is_alphabetic() || *c == '\'')
            .collect::<Vec<char>>().into_iter().rev().collect();
        match word.is_empty() {
            true => None,
            false => Some(word),
        }
    }

    /// The word the cursor is right behind, if it is known from its first letter
    fn word_at_cursor(&self) -> Option<&str> {
        let begin = self.text.char_indices().rev()
            .take_while(|(_, c)| c.is_alphabetic() || *c == '\'')
            .last()?.0;
        match begin {
            0 if !self.whole => None,
            begin => Some(&self.text[begin..]),
        }
    }
}

/// How a word is written, by the Shift key
#[derive(Clone, Copy, Debug, PartialEq)]
enum Case {
    AsIs,
    /// Names too: in an address
    Small,
    Capital,
    AllCapitals,
}

impl Case {
    fn apply(self, word: &str) -> String {
        match self {
            Case::AsIs => word.into(),
            Case::Small => word.to_lowercase(),
            Case::AllCapitals => word.to_uppercase(),
            Case::Capital => {
                let mut chars = word.chars();
                chars.next().into_iter()
                    .flat_map(|c| c.to_uppercase())
                    .chain(chars)
                    .collect()
            },
        }
    }
}

/// A finger that was put down on a letter
struct Touch {
    button: ButtonPosition,
    /// Where it has been, on the widget
    path: Vec<(Point, Instant)>,
    /// Whether it went far enough to mean a word
    swiping: bool,
    guessed: Instant,
}

/// What is shown in place of the keys above the letters
#[derive(Clone, Debug, PartialEq)]
pub enum Shown {
    Nothing,
    /// The word under way
    Guess(String),
    /// Other words the last one may have been
    Others(Vec<String>),
}

pub struct Swiping {
    settings: Option<gio::Settings>,
    /// The words of the layout named, once they are read
    words: Option<(String, Option<Dictionary>)>,
    reading: Option<(String, mpsc::Receiver<Option<Dictionary>>)>,
    touch: Option<Touch>,
    shown: Shown,
    /// Distinguishes what is shown now from what was
    shown_id: u32,
    /// The word last typed by a swipe, while the cursor is right behind it
    typed: Option<String>,
    /// To be typed once the application has erased what it replaces
    waiting: Option<String>,
    tail: Tail,
    /// What the text was before the last few keys. An application tells
    /// of its text some time after it changes, so it may tell of these.
    earlier: VecDeque<Tail>,
    /// The time the text field was entered, and what it last told
    field: (u32, Option<(String, usize)>),
    own: Option<HashMap<String, u32>>,
}

/// Where words are: the owner's directory first
fn words_file(name: &str) -> Option<PathBuf> {
    let mut directories: Vec<PathBuf> = xdg::data_path("squeekboard/words").into_iter().collect();
    let system = std::env::var("XDG_DATA_DIRS").ok().filter(|dirs| !dirs.is_empty())
        .unwrap_or("/usr/local/share:/usr/share".into());
    directories.extend(system.split(':').map(|dir| PathBuf::from(dir).join("squeekboard/words")));
    let base = name.split('+').next().unwrap_or(name);
    let names = [format!("{}.txt", name), format!("{}.txt", base)];
    directories.iter()
        .flat_map(|dir| names.iter().map(move |name| dir.join(name)))
        .find(|path| path.is_file())
}

fn own_words_file() -> Option<PathBuf> {
    xdg::data_path("squeekboard/own-words.txt")
}

fn parse_own_words(text: &str) -> HashMap<String, u32> {
    text.lines()
        .filter_map(|line| {
            let (word, count) = line.split_once('\t')?;
            Some((word.to_string(), count.trim().parse().ok()?))
        })
        .collect()
}

fn read_words(name: &str) -> Option<Dictionary> {
    // A link's target names the language, as the pairs' file does
    let path = fs::canonicalize(words_file(name)?).ok()?;
    let words = fs::read_to_string(&path).ok()?;
    let pairs = fs::read_to_string(path.with_extension("pairs")).unwrap_or_default();
    let mut dictionary = Dictionary::new(&words, &pairs);
    let own = own_words_file().and_then(|path| fs::read_to_string(path).ok()).unwrap_or_default();
    for (word, count) in parse_own_words(&own) {
        if count >= LEARNED_AT {
            dictionary.add_own(&word);
        }
    }
    Some(dictionary)
}

/// Letter keys: which letter, and the middle of the key on the widget
fn letter_places(layout: &Layout, to_layout: &Transformation) -> (Vec<(u8, Point)>, f64) {
    let mut places = Vec::new();
    let mut widths = Vec::new();
    layout.foreach_visible_button(|offset, button, _| {
        if let Some(letter) = letter_of(&button.action) {
            let bounds = to_layout.reverse_bounds(crate::layout::c::Bounds {
                x: offset.x,
                y: offset.y,
                width: button.size.width,
                height: button.size.height,
            });
            widths.push(bounds.width);
            if let 'a'..='z' = letter {
                places.push((letter as u8 - b'a', Point {
                    x: bounds.x + bounds.width / 2.0,
                    y: bounds.y + bounds.height / 2.0,
                }));
            }
        }
    });
    widths.sort_by(f64::total_cmp);
    let width = widths.get(widths.len() / 2).copied().unwrap_or(1.0).max(1.0);
    (places, width)
}

/// Whether a finger here has left the letters, upwards: no word is meant.
/// The space key is below them, so there is no telling there.
fn has_left(point: &Point, places: &[(u8, Point)], width: f64) -> bool {
    places.iter()
        .map(|(_, place)| place.y)
        .min_by(f64::total_cmp)
        .map_or(false, |top| point.y < top - LEAVES * width)
}

/// The letter a key types, in lower case
fn letter_of(action: &Action) -> Option<char> {
    let text = match action {
        Action::Submit { text: Some(text), .. } => text.to_str().ok()?,
        _ => return None,
    };
    let mut chars = text.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_alphabetic() => c.to_lowercase().next(),
        _ => None,
    }
}

/// The row that words may be shown in: one above the letters
/// whose keys type nothing themselves
fn row_for_words(layout: &Layout) -> Option<usize> {
    let (_, row) = layout.get_current_view().get_rows().first()?;
    let types_nothing = row.get_buttons().iter()
        .all(|(_, button)| matches!(button.action, Action::Submit { text: None, .. }));
    match types_nothing && row.get_buttons().len() > 1 {
        true => Some(0),
        false => None,
    }
}

/// The room for words: all of the row but its last key
fn room_for_words(layout: &Layout) -> Option<(usize, crate::layout::c::Bounds)> {
    let row = row_for_words(layout)?;
    let last = layout.get_current_view().get_rows()[row].1.get_buttons().len() - 1;
    let mut room: Option<crate::layout::c::Bounds> = None;
    layout.foreach_visible_button(|offset, button, (r, i)| {
        if r == row && i < last {
            let room = room.get_or_insert(crate::layout::c::Bounds {
                x: offset.x, y: offset.y, width: 0.0, height: button.size.height,
            });
            room.width = offset.x + button.size.width - room.x;
        }
    });
    Some((row, room?))
}

impl Swiping {
    pub fn new() -> Swiping {
        Swiping {
            settings: None,
            words: None,
            reading: None,
            touch: None,
            shown: Shown::Nothing,
            shown_id: 0,
            typed: None,
            waiting: None,
            tail: Tail::default(),
            earlier: VecDeque::new(),
            field: (0, None),
            own: None,
        }
    }

    fn setting(&mut self, name: &str) -> bool {
        self.settings
            .get_or_insert_with(|| gio::Settings::new("sm.puri.Squeekboard"))
            .boolean(name)
    }

    fn spelling(&mut self) -> Spelling {
        let settings = self.settings
            .get_or_insert_with(|| gio::Settings::new("sm.puri.Squeekboard"));
        match settings.string("swipe-typing-spelling").as_str() {
            "british" => Spelling::British,
            "american" => Spelling::American,
            _ => Spelling::Any,
        }
    }

    /// Whether the layout's words are there. If not, they are read meanwhile.
    fn has_words(&mut self) -> bool {
        let name = LAYOUT_NAME.with(|name| name.borrow().clone());
        if let Some((words_of, words)) = &self.words {
            if *words_of == name {
                return words.is_some();
            }
        }
        if let Some((reading, receiver)) = &self.reading {
            if *reading == name {
                return match receiver.try_recv() {
                    Ok(words) => {
                        let found = words.is_some();
                        self.words = Some((name, words));
                        self.reading = None;
                        found
                    },
                    Err(mpsc::TryRecvError::Empty) => false,
                    Err(mpsc::TryRecvError::Disconnected) => {
                        self.words = Some((name, None));
                        self.reading = None;
                        false
                    },
                };
            }
        }
        let (sender, receiver) = mpsc::channel();
        self.reading = Some((name.clone(), receiver));
        thread::spawn(move || { let _ = sender.send(read_words(&name)); });
        false
    }

    /// Another layout is shown, for another text field perhaps:
    /// reads its words ahead of the first swipe
    pub fn prepare(&mut self) {
        self.touch = None;
        self.show(Shown::Nothing);
        if self.setting("swipe-typing") {
            self.has_words();
        }
    }

    pub fn shown(&self) -> &Shown {
        &self.shown
    }

    /// A number that stays the same as long as the keys look the same
    /// while a finger draws its trail over them; 0 when none does.
    pub fn still_picture(&self) -> u32 {
        match &self.touch {
            Some(touch) if touch.swiping => self.shown_id.wrapping_mul(2) | 1,
            _ => 0,
        }
    }

    fn show(&mut self, shown: Shown) {
        if self.shown != shown {
            self.shown = shown;
            self.shown_id = self.shown_id.wrapping_add(1);
        }
    }

    /// The trail to draw: places on the widget, and how fresh each is, 0 to 1
    pub fn trail(&self) -> Vec<(Point, f64)> {
        let touch = match &self.touch {
            Some(touch) if touch.swiping => touch,
            _ => return Vec::new(),
        };
        let now = match touch.path.last() {
            Some((_, time)) => *time,
            None => return Vec::new(),
        };
        touch.path.iter()
            .map(|(point, time)| (
                point.clone(),
                1.0 - (now - *time).as_secs_f64() / TRAIL.as_secs_f64(),
            ))
            .filter(|(_, fresh)| *fresh > 0.0)
            .collect()
    }

    /// The text changed by a key of ours
    fn changed(&mut self, change: impl FnOnce(&mut Tail)) {
        self.earlier.push_back(self.tail.clone());
        while self.earlier.len() > 6 {
            self.earlier.pop_front();
        }
        change(&mut self.tail);
    }

    fn forget(&mut self) {
        self.tail = Tail::default();
        self.earlier.clear();
    }

    /// A key was pressed that types this
    pub fn note_text(&mut self, text: &str) {
        self.typed = None;
        self.changed(|tail| tail.push(text));
    }

    pub fn note_erased(&mut self) {
        self.typed = None;
        self.changed(|tail| tail.pop(1));
    }

    /// A key was pressed that may do anything: Return, an arrow, Ctrl and a letter
    pub fn note_other(&mut self) {
        self.typed = None;
        self.forget();
    }

    /// Hears what the application says is before the cursor.
    /// @entered is a number that changes with each text field.
    fn hear(&mut self, entered: u32, told: Option<(String, usize)>) {
        if entered != self.field.0 {
            self.forget();
            self.typed = None;
            self.field = (entered, None);
        }
        if told == self.field.1 {
            return;
        }
        self.field.1 = told;
        if let Some((text, cursor)) = &self.field.1 {
            let told = Tail::from_told(text, *cursor);
            if self.tail.is_told_as(&told) {
                self.tail = told;
            } else if !self.earlier.iter().any(|tail| tail.is_told_as(&told)) {
                // Changed by something else
                self.forget();
                self.typed = None;
                self.tail = told;
            }
        }
    }

    fn guess(&mut self, layout: &Layout, to_layout: &Transformation, count: usize)
        -> Vec<Guess>
    {
        let spelling = self.spelling();
        let (path, dictionary) = match (&self.touch, &self.words) {
            (Some(touch), Some((_, Some(dictionary)))) => (&touch.path, dictionary),
            _ => return Vec::new(),
        };
        let (places, width) = letter_places(layout, to_layout);
        let place = |point: &Point| swipe::Point {
            x: (point.x / width) as f32,
            y: (point.y / width) as f32,
        };
        let mut keys = swipe::Keys(Default::default());
        for (letter, point) in &places {
            keys.0[*letter as usize] = Some(place(point));
        }
        let path: Vec<swipe::Point> = path.iter().map(|(point, _)| place(point)).collect();
        swipe::guess(
            dictionary, &keys, &path,
            self.tail.word_before().as_deref(),
            spelling, &swipe::Weights::default(), count,
        )
    }

    /// Whether the application has said that this word is in its text.
    /// It may be a letter behind. A terminal that asks for a password
    /// says nothing, and can't be told from another in any other way.
    fn is_told(&self, word: &str) -> bool {
        let mut begin = word.chars();
        begin.next_back();
        match &self.field.1 {
            Some((text, cursor)) => text.get(..*cursor).unwrap_or(text)
                .trim_end_matches('\'')
                .rsplit(|c: char| !c.is_alphabetic() && c != '\'')
                .next()
                .map_or(false, |last| {
                    let last = last.trim_start_matches('\'');
                    last == word || last == begin.as_str()
                }),
            None => false,
        }
    }

    /// Remembers a word that was typed letter by letter and ended by a key
    fn learn(&mut self) {
        let word = match self.tail.word_at_cursor() {
            Some(word) if word.chars().count() >= 3 => word.trim_matches('\'').to_string(),
            _ => return,
        };
        if !self.is_told(&word) {
            return;
        }
        if self.words.as_ref().and_then(|(_, words)| words.as_ref())
            .map_or(true, |words| words.contains(&word))
            || !self.setting("swipe-typing-learns")
        {
            return;
        }
        let path = match own_words_file() {
            Some(path) => path,
            None => return,
        };
        let own = self.own.get_or_insert_with(|| parse_own_words(
            &fs::read_to_string(&path).unwrap_or_default()
        ));
        // A capital from the beginning of a sentence says nothing
        let word = match own.contains_key(&word.to_lowercase()) {
            true => word.to_lowercase(),
            false => word,
        };
        let count = own.entry(word.clone()).or_insert(0);
        *count += 1;
        if *count > LEARNED_AT {
            return;
        }
        if *count == LEARNED_AT {
            if let Some((_, Some(words))) = &mut self.words {
                words.add_own(&word);
            }
        }
        let mut lines: Vec<String> = own.iter()
            .map(|(word, count)| format!("{}\t{}\n", word, count))
            .collect();
        lines.sort();
        let _ = path.parent().map(fs::create_dir_all);
        let new = path.with_extension("new");
        // The owner's words are nobody else's business
        let written = fs::OpenOptions::new()
            .write(true).create(true).truncate(true)
            .mode(0o600)
            .open(&new)
            .and_then(|mut file| file.write_all(lines.concat().as_bytes()))
            .and_then(|()| fs::rename(&new, &path));
        if let Err(e) = written {
            log_print!(crate::logging::Level::Warning, "Can't write {:?}: {}", path, e);
        }
    }
}

/// What the finger's end meant
pub enum Ended {
    /// Nothing for this module: no letter was under the finger
    NotOurs,
    /// A tap on this letter key: to be typed
    Tap(ButtonPosition),
    /// A word was typed, or nothing was meant
    Done,
}

impl Submission {
    fn may_swipe(&mut self, layout: &Layout) -> bool {
        use ContentPurpose::*;
        let purpose_fits = matches!(
            layout.shape.purpose, Normal | Alpha | Name | Url | Email | Terminal
        );
        purpose_fits
            && !self.field_hint().intersects(ContentHint::HIDDEN_TEXT)
            && self.get_active_modifiers().is_empty()
            && self.swiping.setting("swipe-typing")
            && self.swiping.has_words()
    }

    /// Finds out what the application last said
    fn hear_field(&mut self) {
        let (entered, told) = self.field_text();
        self.swiping.hear(entered, told);
    }

    /// A finger was put down on a key. Returns whether that is all for now:
    /// a letter waits until the finger is lifted.
    pub fn swipe_press(
        &mut self,
        layout: &mut Layout,
        button: &ButtonPosition,
        point: Point,
        time: Timestamp,
    ) -> bool {
        self.type_waiting(&layout.shape, time);
        self.hear_field();
        let action = match layout.shape.get_button(button) {
            Some(button) => button.action.clone(),
            None => return false,
        };
        self.swiping.show(Shown::Nothing);
        if letter_of(&action).is_some() && self.may_swipe(layout) {
            let now = Instant::now();
            self.swiping.touch = Some(Touch {
                button: button.clone(),
                path: vec![(point, now)],
                swiping: false,
                guessed: now,
            });
            return true;
        }

        match &action {
            // Backspace right after a swiped word takes all of it away.
            // The key itself takes the last letter.
            Action::Erase => if let Some(word) = self.swiping.typed.take() {
                let count = word.chars().count() - 1;
                self.erase(&layout.shape, count, time);
            },
            Action::Submit { text: Some(text), .. } => {
                let ends_word = text.to_str()
                    .map_or(false, |text| !text.contains(|c: char| c.is_alphanumeric() || c == '\''));
                if ends_word && self.swiping.typed.is_none() && self.may_learn(layout) {
                    self.swiping.learn();
                }
            },
            _ => {},
        }
        false
    }

    fn may_learn(&mut self, layout: &Layout) -> bool {
        layout.shape.purpose == ContentPurpose::Normal
            && !self.field_hint()
                .intersects(ContentHint::HIDDEN_TEXT | ContentHint::SENSITIVE_DATA)
            && self.may_swipe(layout)
    }

    /// The finger moved. Returns whether it is following a word or a letter.
    pub fn swipe_drag(
        &mut self,
        layout: &Layout,
        point: Point,
        to_layout: &Transformation,
    ) -> bool {
        let now = Instant::now();
        let touch = match &mut self.swiping.touch {
            Some(touch) => touch,
            None => return false,
        };
        touch.path.push((point.clone(), now));
        let (places, width) = letter_places(layout, to_layout);
        let left_letters = has_left(&point, &places, width);
        if !touch.swiping {
            let (start, _) = touch.path[0].clone();
            let distance = (point.x - start.x).hypot(point.y - start.y);
            let left = layout.find_index_by_position(to_layout.forward(point))
                != Some((touch.button.row, touch.button.position_in_row));
            if distance < BEGINS * width || !left {
                return true;
            }
            touch.swiping = true;
        }
        if left_letters {
            // Lifted here, it types nothing. This shows it.
            self.swiping.show(Shown::Nothing);
            return true;
        }
        if now - touch.guessed > GUESS_EVERY && row_for_words(layout).is_some() {
            touch.guessed = now;
            if let Some(guess) = self.swiping.guess(layout, to_layout, 1).into_iter().next() {
                let word = self.case(layout).apply(&guess.text);
                self.swiping.show(Shown::Guess(word));
            }
        }
        true
    }

    fn case(&self, layout: &Layout) -> Case {
        let touch = match &self.swiping.touch {
            Some(touch) => touch,
            None => return Case::AsIs,
        };
        let capitals = layout.shape.get_button(&touch.button)
            .and_then(|button| match &button.action {
                Action::Submit { text: Some(text), .. } => text.to_str().ok(),
                _ => None,
            })
            .map_or(false, |text| text.chars().any(char::is_uppercase));
        let sentences = layout.shape.purpose == ContentPurpose::Normal
            && !self.field_hint().intersects(ContentHint::LOWERCASE);
        match (capitals, layout.get_view_latched()) {
            (true, LatchedState::Not) => Case::AllCapitals,
            (true, LatchedState::FromView(_)) => Case::Capital,
            (false, _) if !spaces_itself(&layout.shape) => Case::Small,
            (false, _) => match sentences && self.swiping.tail.begins_sentence() {
                true => Case::Capital,
                false => Case::AsIs,
            },
        }
    }

    /// The finger was lifted
    pub fn swipe_release(
        &mut self,
        layout: &mut Layout,
        to_layout: &Transformation,
        time: Timestamp,
    ) -> Ended {
        match &self.swiping.touch {
            None => return Ended::NotOurs,
            Some(touch) if !touch.swiping => {
                let button = touch.button.clone();
                self.swiping.touch = None;
                self.hear_field();
                // A letter after a swiped word begins the next
                if self.swiping.typed.is_some() && spaces_itself(&layout.shape) {
                    self.type_text(&layout.shape, " ", time);
                }
                return Ended::Tap(button);
            },
            Some(touch) => {
                let (places, width) = letter_places(layout, to_layout);
                if touch.path.last().map_or(false, |(end, _)| has_left(end, &places, width)) {
                    self.swipe_cancel();
                    return Ended::Done;
                }
            },
        }
        self.hear_field();
        let guesses = self.swiping.guess(layout, to_layout, OFFERED + 1);
        let case = self.case(layout);
        self.swiping.touch = None;
        let mut words = guesses.iter().map(|guess| case.apply(&guess.text));
        let word = match words.next() {
            Some(word) => word,
            None => {
                self.swiping.show(Shown::Nothing);
                return Ended::Done;
            },
        };
        let others = that_fit(words.filter(|other| *other != word).collect());
        let space = match self.swiping.tail.wants_space() && spaces_itself(&layout.shape) {
            true => " ",
            false => "",
        };
        self.type_text(&layout.shape, &format!("{}{}", space, word), time);
        self.swiping.typed = Some(word);
        self.swiping.show(match others.is_empty() {
            true => Shown::Nothing,
            false => Shown::Others(others),
        });
        // Shift was for this word
        layout.apply_view_transition(&Action::Submit { text: None, keys: Vec::new() });
        Ended::Done
    }

    /// The finger was taken for something else: nothing was meant
    pub fn swipe_cancel(&mut self) -> bool {
        if self.swiping.touch.take().is_some() {
            self.swiping.show(Shown::Nothing);
            true
        } else {
            false
        }
    }

    /// Which of the words shown is at this place of the layout
    fn word_at(&self, layout: &Layout, point: &Point) -> Option<String> {
        let words = match &self.swiping.shown {
            Shown::Others(words) => words,
            _ => return None,
        };
        let (_, room) = room_for_words(layout)?;
        if !room.contains(point) {
            return None;
        }
        let index = ((point.x - room.x) / room.width * words.len() as f64) as usize;
        words.get(index).cloned()
    }

    /// A finger was put down: if on one of the words shown,
    /// that word takes the place of the last one.
    pub fn swipe_choose(&mut self, layout: &Layout, point: &Point, time: Timestamp) -> bool {
        let chosen = match self.word_at(layout, point) {
            Some(word) => word,
            None => return false,
        };
        self.type_waiting(&layout.shape, time);
        self.hear_field();
        let typed = match self.swiping.typed.take() {
            Some(typed) => typed,
            // The text has changed since
            None => {
                self.swiping.show(Shown::Nothing);
                return true;
            },
        };
        self.erase(&layout.shape, typed.chars().count(), time);
        let words = match &self.swiping.shown {
            Shown::Others(words) => words.iter()
                .map(|word| if *word == chosen { typed.clone() } else { word.clone() })
                .collect(),
            _ => Vec::new(),
        };
        self.swiping.typed = Some(chosen.clone());
        self.swiping.waiting = Some(chosen);
        self.swiping.show(Shown::Others(words));
        true
    }

    /// Types the word chosen, if it hasn't been yet
    fn type_waiting(&mut self, shape: &LayoutData, time: Timestamp) {
        if let Some(word) = self.swiping.waiting.take() {
            if self.field_text().0 != self.swiping.field.0 {
                // The text field it was for is left
                return;
            }
            self.type_text(shape, &word, time);
            self.swiping.typed = Some(word);
        }
    }

    fn type_text(&mut self, shape: &LayoutData, text: &str, time: Timestamp) {
        if let Ok(text) = CString::new(text) {
            self.submit_text(shape, &text, time);
        }
        self.swiping.note_text(text);
    }

    fn erase(&mut self, shape: &LayoutData, count: usize, time: Timestamp) {
        self.submit_erase(shape, count, time);
        self.swiping.changed(|tail| tail.pop(count));
    }
}

/// Whether spaces go between words here: not in an address
fn spaces_itself(shape: &LayoutData) -> bool {
    !matches!(shape.purpose, ContentPurpose::Url | ContentPurpose::Email)
}

/// Does what is left to do after a touch: types the word chosen
/// when the application has erased the last one, and puts the keys back
/// in the place of the words after a while.
pub fn after_touch(
    submission: Rc<RefCell<Submission>>,
    keyboard: EekGtkKeyboard,
    // Lives as long as the widget shows it
    layout: *const Layout,
) {
    let (waiting, id) = {
        let submission = submission.borrow();
        match submission.swiping.shown {
            Shown::Others(_) => {},
            _ => return,
        }
        (submission.swiping.waiting.is_some(), submission.swiping.shown_id)
    };
    if waiting {
        let submission = submission.clone();
        glib::timeout_add_local_once(AFTER_ERASING, move || {
            let mut submission = submission.borrow_mut();
            if submission.current_layout() == layout {
                let layout = unsafe { &*layout };
                submission.type_waiting(&layout.shape, Timestamp(0));
            }
        });
    }
    let widget = unsafe { gtk::Widget::from_glib_none(keyboard.0) };
    glib::timeout_add_local_once(SHOWN_FOR, move || {
        let mut submission = submission.borrow_mut();
        if submission.swiping.shown_id == id {
            submission.swiping.show(Shown::Nothing);
            widget.queue_draw();
        }
    });
}

/// As many of the words as there is room for beside each other
fn that_fit(mut words: Vec<String>) -> Vec<String> {
    /// So many letters fit in the row
    const ROOM: usize = 34;
    let longest = |words: &[String]| words.iter()
        .map(|word| word.chars().count() + 1)
        .max().unwrap_or(0);
    while words.len() > 1 && longest(&words) * words.len() > ROOM {
        words.pop();
    }
    words
}

/// The words to draw, and where on the layout
pub fn words_to_draw(submission: &Submission, layout: &Layout)
    -> Option<(usize, Vec<(crate::layout::c::Bounds, String)>)>
{
    let words = match submission.swiping.shown() {
        Shown::Nothing => return None,
        Shown::Guess(word) => vec![word.clone()],
        Shown::Others(words) => words.clone(),
    };
    let (row, room) = room_for_words(layout)?;
    let width = room.width / words.len() as f64;
    Some((row, words.into_iter().enumerate().map(|(i, word)| (
        crate::layout::c::Bounds { x: room.x + width * i as f64, width, ..room.clone() },
        word,
    )).collect()))
}

#[cfg(test)]
mod test {
    use super::*;

    fn tail(text: &str, whole: bool) -> Tail {
        Tail { text: text.into(), whole }
    }

    #[test]
    fn spaces() {
        for text in ["hello", "it,", "so.", "(yes)", "a \"quote\"", "5"] {
            assert!(tail(text, true).wants_space(), "{}", text);
        }
        for text in ["", "hello ", "line\n", "(", "a \"", "@", "#", "/usr/", "well-", "it'"] {
            assert!(!tail(text, true).wants_space(), "{}", text);
        }
    }

    #[test]
    fn sentences() {
        for text in ["", "  ", "Yes. ", "Yes.", "What? \"", "one\n", "No! "] {
            assert!(tail(text, true).begins_sentence(), "{:?}", text);
        }
        for text in ["hello ", "e.g. ", "well... ", "and, ", "7"] {
            assert!(!tail(text, true).begins_sentence(), "{:?}", text);
        }
        // Something may be before it
        assert!(!tail("", false).begins_sentence());
        assert!(tail("Yes. ", false).begins_sentence());
    }

    #[test]
    fn words_before() {
        assert_eq!(tail("I don't ", true).word_before(), Some("don't".into()));
        assert_eq!(tail("I don't", true).word_before(), Some("don't".into()));
        assert_eq!(tail("", true).word_before(), Some("^".into()));
        assert_eq!(tail("", false).word_before(), None);
        assert_eq!(tail("7 ", true).word_before(), None);
        assert_eq!(tail("my word", false).word_at_cursor(), Some("word"));
        assert_eq!(tail("word", true).word_at_cursor(), Some("word"));
        // Its beginning may be missing
        assert_eq!(tail("ord", false).word_at_cursor(), None);
        assert_eq!(tail("word ", true).word_at_cursor(), None);
    }

    #[test]
    fn long_texts() {
        let mut t = tail("", true);
        t.push(&"ä".repeat(200));
        assert_eq!(t.text.chars().count(), TAIL_LENGTH);
        assert!(!t.whole);
        t.pop(500);
        assert_eq!(t, tail("", false));
        // A cursor that is not at a letter's boundary
        assert_eq!(Tail::from_told("ää", 1).text, "ää");
        assert_eq!(Tail::from_told("ab", 9).text, "ab");
    }

    #[test]
    fn hears_late_news() {
        let mut swiping = Swiping::new();
        swiping.hear(1, Some(("".into(), 0)));
        assert_eq!(swiping.tail, tail("", true));
        swiping.note_text("H");
        swiping.note_text("i");
        // The application is a key behind
        swiping.hear(1, Some(("H".into(), 1)));
        assert_eq!(swiping.tail, tail("Hi", true));
        swiping.hear(1, Some(("Hi".into(), 2)));
        assert_eq!(swiping.tail, tail("Hi", true));
        swiping.note_erased();
        assert_eq!(swiping.tail, tail("H", true));
        // The cursor was moved
        swiping.typed = Some("H".into());
        swiping.hear(1, Some(("Some other text".into(), 4)));
        assert_eq!(swiping.tail, tail("Some", true));
        assert_eq!(swiping.typed, None);
        // Return: anything may have happened
        swiping.note_other();
        assert_eq!(swiping.tail, tail("", false));
        // Another field, which tells nothing
        swiping.note_text("a");
        swiping.hear(2, None);
        assert_eq!(swiping.tail, tail("", false));
    }

    #[test]
    fn learns_only_what_is_shown() {
        let mut swiping = Swiping::new();
        swiping.hear(1, None);
        assert!(!swiping.is_told("hunter"));
        swiping.hear(1, Some(("".into(), 0)));
        assert!(!swiping.is_told("hunter"));
        swiping.hear(1, Some(("Password: ".into(), 10)));
        assert!(!swiping.is_told("hunter"));
        swiping.hear(1, Some(("I'm hunter".into(), 10)));
        assert!(swiping.is_told("hunter"));
        assert!(!swiping.is_told("unter"));
        // A letter behind
        swiping.hear(1, Some(("I'm hunte".into(), 9)));
        assert!(swiping.is_told("hunter"));
        // Dots in its place
        swiping.hear(1, Some(("••••••".into(), 18)));
        assert!(!swiping.is_told("hunter"));
    }

    #[test]
    fn leaves_upwards() {
        let at = |y| Point { x: 50.0, y };
        // The highest row's middle is at 100, keys are 40 wide
        let places = vec![(0, at(140.0)), (16, at(100.0))];
        assert!(!has_left(&at(100.0), &places, 40.0));
        assert!(!has_left(&at(25.0), &places, 40.0));
        assert!(has_left(&at(15.0), &places, 40.0));
        assert!(!has_left(&at(400.0), &places, 40.0));
        assert!(!has_left(&at(-400.0), &[], 40.0));
    }

    #[test]
    fn cases() {
        assert_eq!(Case::Capital.apply("they're"), "They're");
        assert_eq!(Case::AllCapitals.apply("no"), "NO");
        assert_eq!(Case::AsIs.apply("iPhone"), "iPhone");
        assert_eq!(Case::Small.apply("Google"), "google");
        assert_eq!(Case::Capital.apply(""), "");
    }

    #[test]
    fn room_for_three() {
        let words = |words: &[&str]| -> Vec<String> { words.iter().map(|w| w.to_string()).collect() };
        assert_eq!(that_fit(words(&["good", "god", "goods"])).len(), 3);
        assert_eq!(that_fit(words(&["interpreter", "inter", "in"])).len(), 2);
        assert_eq!(that_fit(words(&["antidisestablishmentarianisms", "a"])).len(), 1);
        assert_eq!(that_fit(words(&["antidisestablishmentarianismsandmore"])).len(), 1);
    }
}
