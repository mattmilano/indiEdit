use memmap2::Mmap;
use ropey::Rope;
use std::fs::File;
use std::io::{self, BufReader, BufWriter, Write};
use std::path::Path;

const LARGE_FILE_THRESHOLD: u64 = 10 * 1024 * 1024;

pub struct TextBuffer {
    rope: Rope,
    original_content_hash: u64,
    line_ending: LineEnding,
    encoding: Encoding,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum LineEnding {
    Lf,
    CrLf,
    Cr,
}

impl LineEnding {
    pub fn as_str(&self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
        }
    }

    pub fn chars(&self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }

    fn detect(content: &str) -> Self {
        if content.contains("\r\n") {
            LineEnding::CrLf
        } else if content.contains('\r') {
            LineEnding::Cr
        } else {
            LineEnding::Lf
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Encoding {
    Utf8,
    Utf16Le,
    Utf16Be,
    Latin1,
}

impl Encoding {
    pub fn as_str(&self) -> &'static str {
        match self {
            Encoding::Utf8 => "UTF-8",
            Encoding::Utf16Le => "UTF-16 LE",
            Encoding::Utf16Be => "UTF-16 BE",
            Encoding::Latin1 => "ISO-8859-1",
        }
    }
}

impl TextBuffer {
    pub fn new() -> Self {
        Self {
            rope: Rope::new(),
            original_content_hash: 0,
            line_ending: LineEnding::Lf,
            encoding: Encoding::Utf8,
        }
    }

    pub fn from_string(text: &str) -> Self {
        let line_ending = LineEnding::detect(text);
        let rope = Rope::from_str(text);
        let hash = Self::compute_hash(&rope);

        Self {
            rope,
            original_content_hash: hash,
            line_ending,
            encoding: Encoding::Utf8,
        }
    }

    pub fn load_file(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let metadata = file.metadata()?;
        let file_size = metadata.len();

        let content = if file_size > LARGE_FILE_THRESHOLD {
            Self::load_large_file(&file)?
        } else {
            Self::load_small_file(&file)?
        };

        let line_ending = LineEnding::detect(&content);
        let rope = Rope::from_str(&content);
        let hash = Self::compute_hash(&rope);

        Ok(Self {
            rope,
            original_content_hash: hash,
            line_ending,
            encoding: Encoding::Utf8,
        })
    }

    fn load_small_file(file: &File) -> io::Result<String> {
        let _reader = BufReader::new(file);
        let mut content = String::new();
        std::io::Read::read_to_string(&mut BufReader::new(std::fs::File::try_clone(file)?), &mut content)?;
        Ok(content)
    }

    fn load_large_file(file: &File) -> io::Result<String> {
        let mmap = unsafe { Mmap::map(file)? };
        let content = String::from_utf8_lossy(&mmap).into_owned();
        Ok(content)
    }

    pub fn save_file(&self, path: &Path) -> io::Result<()> {
        let file = File::create(path)?;
        let mut writer = BufWriter::new(file);

        for chunk in self.rope.chunks() {
            writer.write_all(chunk.as_bytes())?;
        }

        writer.flush()?;
        Ok(())
    }

    fn compute_hash(rope: &Rope) -> u64 {
        use std::hash::{Hash, Hasher};
        use std::collections::hash_map::DefaultHasher;

        let mut hasher = DefaultHasher::new();
        for chunk in rope.chunks() {
            chunk.hash(&mut hasher);
        }
        hasher.finish()
    }

    pub fn is_modified(&self) -> bool {
        Self::compute_hash(&self.rope) != self.original_content_hash
    }

    pub fn mark_saved(&mut self) {
        self.original_content_hash = Self::compute_hash(&self.rope);
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn line(&self, line_idx: usize) -> Option<String> {
        if line_idx < self.rope.len_lines() {
            Some(self.rope.line(line_idx).to_string())
        } else {
            None
        }
    }

    pub fn lines_range(&self, start: usize, end: usize) -> Vec<String> {
        let end = end.min(self.rope.len_lines());
        (start..end)
            .filter_map(|i| self.line(i))
            .collect()
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn char_count(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn byte_count(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn insert(&mut self, char_idx: usize, text: &str) {
        let idx = char_idx.min(self.rope.len_chars());
        self.rope.insert(idx, text);
    }

    pub fn insert_at_line_col(&mut self, line: usize, col: usize, text: &str) {
        let line = line.min(self.rope.len_lines().saturating_sub(1));
        let line_start = self.rope.line_to_char(line);
        let line_len = self.rope.line(line).len_chars();
        let col = col.min(line_len);
        self.rope.insert(line_start + col, text);
    }

    pub fn delete(&mut self, start: usize, end: usize) {
        let start = start.min(self.rope.len_chars());
        let end = end.min(self.rope.len_chars());
        if start < end {
            self.rope.remove(start..end);
        }
    }

    pub fn delete_line(&mut self, line: usize) {
        if line < self.rope.len_lines() {
            let start = self.rope.line_to_char(line);
            let end = if line + 1 < self.rope.len_lines() {
                self.rope.line_to_char(line + 1)
            } else {
                self.rope.len_chars()
            };
            self.rope.remove(start..end);
        }
    }

    pub fn replace(&mut self, start: usize, end: usize, text: &str) {
        self.delete(start, end);
        self.insert(start, text);
    }

    pub fn char_to_line(&self, char_idx: usize) -> usize {
        self.rope.char_to_line(char_idx.min(self.rope.len_chars()))
    }

    pub fn line_to_char(&self, line: usize) -> usize {
        if line < self.rope.len_lines() {
            self.rope.line_to_char(line)
        } else {
            self.rope.len_chars()
        }
    }

    pub fn line_ending(&self) -> LineEnding {
        self.line_ending
    }

    pub fn encoding(&self) -> Encoding {
        self.encoding
    }

    pub fn set_line_ending(&mut self, ending: LineEnding) {
        self.line_ending = ending;
    }

    pub fn get_slice(&self, start: usize, end: usize) -> String {
        let start = start.min(self.rope.len_chars());
        let end = end.min(self.rope.len_chars());
        if start < end {
            self.rope.slice(start..end).to_string()
        } else {
            String::new()
        }
    }

    pub fn search(&self, pattern: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
        let text = self.rope.to_string();
        let search_text = if case_sensitive {
            text.clone()
        } else {
            text.to_lowercase()
        };
        let pattern = if case_sensitive {
            pattern.to_string()
        } else {
            pattern.to_lowercase()
        };

        let mut matches = Vec::new();
        let mut start = 0;

        while let Some(pos) = search_text[start..].find(&pattern) {
            let absolute_pos = start + pos;
            matches.push((absolute_pos, absolute_pos + pattern.len()));
            start = absolute_pos + 1;
        }

        matches
    }

    pub fn search_regex(&self, pattern: &regex::Regex) -> Vec<(usize, usize)> {
        let text = self.rope.to_string();
        pattern
            .find_iter(&text)
            .map(|m| (m.start(), m.end()))
            .collect()
    }
}

impl Default for TextBuffer {
    fn default() -> Self {
        Self::new()
    }
}
