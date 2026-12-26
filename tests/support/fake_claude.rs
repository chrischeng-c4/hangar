//! A stand-in for the input box of Claude Code 2.1.357, as it was looked at
//! for `docs/message-and-draft.md`. It takes keys and draws the screen. The
//! unit tests of `src/deliver.rs` use it too, so it needs only `std`.

#![allow(dead_code)]

const BOX_ROWS: usize = 10;

#[derive(Clone, Debug)]
pub struct FakeClaude {
    pub columns: usize,
    pub rows: usize,
    /// The name of the session, in the upper edge of the box.
    pub name: String,
    pub app: &'static str,
    /// What stands in the box, without the `!` of the shell mode.
    pub text: String,
    pub shell: bool,
    /// The one draft that was put aside, and its mode.
    pub stash: Option<(String, bool)>,
    pub working: bool,
    /// A question that waits. It takes the place of an empty box, and stands
    /// above one with a draft. Then the keys go into the draft.
    pub question: bool,
    /// A page such as `/help` covers everything.
    pub page: bool,
    /// The default mode of the program: no screen of its own, the cursor is
    /// hidden, and the hints are below the box.
    pub inline: bool,
    /// Typed letters are commands (vim mode).
    pub normal_mode: bool,
    /// What was submitted, in order.
    pub sent: Vec<String>,
    /// `Ctrl+S` means something else.
    pub other_ctrl_s: bool,
    /// A draft does not come back by itself.
    pub keeps_stash: bool,
    pub ignores_paste: bool,
    pub ignores_enter: bool,
    /// A question comes up when a text was pasted.
    pub asks_after_paste: bool,
    /// A page comes up when a text was submitted.
    pub opens_page: bool,
    /// A suggestion is open, and an Enter takes it.
    pub enter_completes: bool,
    /// An e and its accent become one letter.
    pub composes: bool,
    /// The terminal shows only the first part of a joined emoji.
    pub drops_joined: bool,
    /// The menu for a `/command` or an `@path` was closed with Escape.
    pub menu_closed: bool,
    /// The rest of a command that the default mode offers behind the text. The
    /// cursor stands on its first letter.
    pub offers: Option<&'static str>,
    /// The row of a status line that the user has set up, below the box.
    pub status_line: Option<&'static str>,
    /// How often `Ctrl+S` was pressed.
    pub stash_keys: usize,
    /// How many letters the cursor stands before the end of the text.
    pub back: usize,
    pastes: Vec<(String, String)>,
}

impl Default for FakeClaude {
    fn default() -> Self {
        Self {
            columns: 60,
            rows: 24,
            name: String::new(),
            app: "claude-code",
            text: String::new(),
            shell: false,
            stash: None,
            working: false,
            question: false,
            page: false,
            inline: false,
            normal_mode: false,
            sent: Vec::new(),
            other_ctrl_s: false,
            keeps_stash: false,
            ignores_paste: false,
            ignores_enter: false,
            asks_after_paste: false,
            opens_page: false,
            enter_completes: false,
            composes: false,
            drops_joined: false,
            menu_closed: false,
            offers: None,
            status_line: None,
            stash_keys: 0,
            back: 0,
            pastes: Vec::new(),
        }
    }
}

impl FakeClaude {
    pub fn with_draft(draft: &str) -> Self {
        let mut claude = Self::default();
        claude.paste(draft);
        claude
    }

    /// It takes the place of the row that says "draft stashed".
    pub fn menu(&self) -> bool {
        let last = self.text.rsplit(char::is_whitespace).next();
        !self.menu_closed && last.is_some_and(|word| word.starts_with(['/', '@']))
    }

    fn has_text(&self) -> bool {
        self.shell || !self.text.is_empty()
    }

    /// The draft with pasted texts in full.
    pub fn draft(&self) -> String {
        self.full(&self.text, self.shell)
    }

    fn full(&self, text: &str, shell: bool) -> String {
        let mut full = text.to_owned();
        for (sign, pasted) in &self.pastes {
            full = full.replace(sign, pasted);
        }
        format!("{}{full}", if shell { "!" } else { "" })
    }

    pub fn paste(&mut self, text: &str) {
        let mut text = text.replace('\r', "\n");
        if self.composes {
            text = text.replace("e\u{301}", "\u{e9}");
        }
        let text = &text;
        let lines = text.lines().count();
        let mut text = text.as_str();
        if self.text.is_empty() && !self.shell && text.starts_with('!') {
            self.shell = true;
            text = &text[1..];
        }
        if lines < 5 && text.chars().count() < 800 {
            self.insert(text);
            return;
        }
        let number = self.pastes.len() + 1;
        let sign = match lines {
            1 => format!("[Pasted text #{number}]"),
            _ => format!("[Pasted text #{number} +{} lines]", lines - 1),
        };
        self.insert(&sign);
        self.pastes.push((sign, text.to_owned()));
    }

    /// At the cursor.
    fn insert(&mut self, text: &str) {
        let before = self.text.chars().count() - self.back;
        let at = self.text.char_indices().nth(before);
        let at = at.map_or(self.text.len(), |(at, _)| at);
        self.text.insert_str(at, text);
    }

    pub fn key(&mut self, bytes: &[u8]) {
        let mut left = String::from_utf8_lossy(bytes).into_owned();
        while !left.is_empty() {
            if let Some(rest) = left.strip_prefix("\x1b[200~") {
                let (text, after) = rest.split_once("\x1b[201~").expect("a whole paste");
                if text.is_empty() {
                    // It finds a picture in the clipboard.
                    self.text.push_str("[Image #1]");
                } else if (!self.question || self.has_text()) && !self.ignores_paste {
                    self.paste(text);
                    self.question = self.asks_after_paste;
                }
                left = after.to_owned();
                continue;
            }
            // Other arrows and a report of the focus change nothing here.
            let silent = ["\x1b[A", "\x1b[B", "\x1b[C", "\x1b[D", "\x1b[I"];
            if let Some(key) = silent.iter().find(|key| left.starts_with(**key)) {
                let letters = self.text.chars().count();
                self.back = match *key {
                    "\x1b[D" => (self.back + 1).min(letters),
                    "\x1b[C" => self.back.saturating_sub(1),
                    _ => self.back,
                };
                left.drain(..key.len());
                continue;
            }
            // A press or a release of the mouse. The test moves the cursor.
            if left.starts_with("\x1b[<") {
                let end = left.find(['M', 'm']).expect("a whole report");
                left.drain(..=end);
                continue;
            }
            let key = left.remove(0);
            self.press(key);
        }
    }

    fn press(&mut self, key: char) {
        if matches!(key, '\x13' | '\r') {
            self.back = 0;
        }
        match key {
            _ if self.question && !self.has_text() => {
                self.sent.push(format!("ANSWER {key:?}"));
                self.question = false;
            }
            '\x13' => {
                self.stash_keys += 1;
                if self.other_ctrl_s {
                    // Blanks are not put aside (looked at in 2.1.358).
                } else if self.text.trim().is_empty() && !self.shell {
                    if let Some((text, shell)) = self.stash.take() {
                        (self.text, self.shell) = (text, shell);
                    }
                } else {
                    self.stash = Some((std::mem::take(&mut self.text), self.shell));
                    self.shell = false;
                }
            }
            '\r' if self.text.is_empty() || self.ignores_enter => {}
            '\r' if self.enter_completes => self.text.push_str(".md"),
            // A backslash makes it a new line.
            '\r' if self.text.ends_with('\\') => {
                self.text.pop();
                self.text.push('\n');
            }
            '\r' => {
                self.sent.push(self.draft());
                self.page = self.opens_page;
                (self.text, self.shell) = (String::new(), false);
                if !self.keeps_stash {
                    if let Some((text, shell)) = self.stash.take() {
                        (self.text, self.shell) = (text, shell);
                    }
                }
            }
            // There it only moves the cursor (looked at in 2.1.358).
            '\x7f' if self.normal_mode => {
                self.back = (self.back + 1).min(self.text.chars().count());
            }
            '\x7f' => {
                self.text.pop();
            }
            '\t' => {}
            'i' if self.normal_mode => self.normal_mode = false,
            _ if self.normal_mode => {}
            '!' if self.text.is_empty() && !self.shell => self.shell = true,
            // It opens a help, which is not drawn here.
            '?' if !self.has_text() => {}
            key => {
                let before = self.text.chars().count() - self.back;
                let at = self.text.char_indices().nth(before);
                self.text
                    .insert(at.map_or(self.text.len(), |(at, _)| at), key);
            }
        }
    }

    /// The whole screen as the program writes it.
    pub fn screen(&self) -> String {
        const GREY: &str = "\x1b[38;2;136;136;136m";
        let state = match (self.question, self.working) {
            (true, _) => "blocked",
            (_, true) => "working",
            _ => "idle",
        };
        let mut lines: Vec<String> = Vec::new();
        for sent in &self.sent {
            // One row each, so that the box stays where it is.
            let sent = format!("❯ SENT<{}>", sent.replace('\n', "|"));
            lines.push(sent.chars().take(self.columns - 1).collect());
            // A line in an answer is not the edge of the box.
            lines.push(format!("  {}", "─".repeat(self.columns - 4)));
        }
        let mut cursor = None;
        if self.page {
            lines.push("  For more help: esc to close".into());
        }
        if self.question {
            lines.push("─".repeat(self.columns));
            lines.push(" Do you want to proceed?".into());
            lines.push(" ❯ 1. Yes".into());
            lines.push("   2. No".into());
            lines.push(" Esc to cancel".into());
        }
        if !self.page && (!self.question || self.has_text()) {
            let mut hint = "● high · /effort".to_owned();
            if self.stash.is_some() {
                hint = "● h… · draft stashed".into();
            }
            let pad = self.columns.saturating_sub(hint.chars().count() + 1);
            let hint = format!("{}\x1b[38;2;168;168;168m{hint}\x1b[m", " ".repeat(pad));
            let menu = [
                "    /color       Set the prompt bar color",
                "  ❯ /copy        Copy the last response",
                "    /compact     Free up context",
            ];
            let menu = menu.map(|row| row.chars().take(self.columns).collect::<String>());
            match (self.inline, self.menu()) {
                (false, true) => lines.extend(menu.clone()),
                (false, false) => lines.push(hint.clone()),
                (true, _) => {}
            }
            let body = self.body();
            let hidden = body.len().saturating_sub(BOX_ROWS);
            let mut edge = match (hidden, self.name.as_str()) {
                (0, "") => "─".repeat(self.columns),
                (0, name) => format!(" {name} ─"),
                (n, _) => format!("─── ↑ {n} more ─"),
            };
            let missing = self.columns.saturating_sub(edge.chars().count());
            if hidden > 0 {
                edge.push_str(&"─".repeat(missing));
            } else {
                edge.insert_str(0, &"─".repeat(missing));
            }
            lines.push(format!("{GREY}{edge}\x1b[m"));
            for (n, line) in body.iter().enumerate().skip(hidden) {
                let sign = match (n, self.shell) {
                    (0, true) => "\x1b[38;2;253;93;177m!\x1b[m",
                    (0, false) => "❯",
                    _ => " ",
                };
                lines.push(format!("{sign} {line}"));
            }
            let end = body.last().map_or(0, |line| {
                let before = line.chars().count().saturating_sub(self.back);
                line.chars().take(before).map(width).sum()
            });
            cursor = Some((lines.len(), end + 3));
            if let (true, Some(rest)) = (self.inline, self.offers) {
                let line = lines.last_mut().expect("the box");
                let (first, rest) = rest.split_at(1);
                line.push_str(&format!("\x1b[7m{first}\x1b[27m\x1b[2m{rest}\x1b[m"));
            } else if self.text.is_empty() {
                let place = lines.last_mut().expect("the box");
                place.push_str("\x1b[2mTry \"fix lint errors\"\x1b[m");
            }
            lines.push(format!("{GREY}{}\x1b[m", "─".repeat(self.columns)));
            if self.inline && self.menu() {
                lines.extend(menu);
            } else {
                lines.extend(self.status_line.map(Into::into));
                lines.push("  ⏵⏵ auto mode on".into());
                if self.inline {
                    lines.push(hint);
                }
            }
        }
        let skip = lines.len().saturating_sub(self.rows);
        let mut out = format!(
            "\x1b[?{}\x1b[?2004h\x1b]7501;app={}:state={state}\x07\x1b[?2026h\x1b[?25l\x1b[H\x1b[J",
            if self.inline { "1049l" } else { "1049h" },
            self.app
        );
        for (n, line) in lines.iter().skip(skip).enumerate() {
            out.push_str(&format!("\x1b[{};1H{line}", n + 1));
        }
        if let Some((row, column)) = cursor {
            out.push_str(&format!("\x1b[{};{column}H", row - skip));
            if !self.inline {
                out.push_str("\x1b[?25h");
            }
        }
        out.push_str("\x1b[?2026l");
        out
    }

    /// The rows of the draft, broken at the width of the box.
    fn body(&self) -> Vec<String> {
        let columns = self.columns - 3;
        let mut rows = Vec::new();
        let mut text = self.text.clone();
        while let (true, Some(at)) = (self.drops_joined, text.find('\u{200d}')) {
            text.remove(at);
            text.remove(at);
        }
        for line in text.split('\n') {
            let (mut row, mut used) = (String::new(), 0);
            for letter in line.chars() {
                if used + width(letter) > columns {
                    rows.push(std::mem::take(&mut row));
                    used = 0;
                }
                row.push(letter);
                used += width(letter);
            }
            rows.push(row);
        }
        rows
    }
}

/// How many columns the terminal gives a letter.
fn width(letter: char) -> usize {
    match letter {
        '\u{300}'..='\u{36f}' | '\u{200b}'..='\u{200f}' | '\u{fe00}'..='\u{fe0f}' => 0,
        '\u{1100}'..='\u{115f}'
        | '\u{2e80}'..='\u{a4cf}'
        | '\u{ac00}'..='\u{d7a3}'
        | '\u{f900}'..='\u{faff}'
        | '\u{ff00}'..='\u{ff60}'
        | '\u{1f300}'..='\u{1faff}' => 2,
        _ => 1,
    }
}
