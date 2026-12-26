//! Spell checking with Hunspell dictionaries (the ones LibreOffice and
//! Firefox use, found in /usr/share/hunspell and similar places), checked by
//! `spellbook`, a Hunspell reader in Rust.
//!
//! What to check is decided here: words in prose, but not code-like tokens
//! (`snake_case`, `camelCase`, `ALLCAPS`, words with digits), nor web
//! addresses, e-mail addresses, or paths.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

pub use spellbook::Dictionary;

/// An installed dictionary: its language ("en_US") and files.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Installed {
    pub language: String,
    pub aff: PathBuf,
    pub dic: PathBuf,
}

/// Where Hunspell dictionaries are installed.
pub fn dictionary_folders() -> Vec<PathBuf> {
    const INSTALLED: [&str; 4] =
        ["/usr/share/hunspell", "/usr/share/myspell", "/usr/share/myspell/dicts", "/usr/local/share/hunspell"];
    let own = crate::execution::host::user_folder("XDG_DATA_HOME", ".local/share").map(|data| data.join("hunspell"));
    // In a Flatpak, this computer's first, and then those that come with it.
    let outside = INSTALLED.iter().filter_map(|folder| crate::execution::host::here(Path::new(folder)));
    let mut folders: Vec<PathBuf> = own.into_iter().chain(outside).collect();
    for folder in INSTALLED.map(PathBuf::from) {
        if !folders.contains(&folder) {
            folders.push(folder);
        }
    }
    folders
}

/// The dictionaries in `folders`, by language; the first found wins.
pub fn installed_in(folders: &[PathBuf]) -> Vec<Installed> {
    let mut found: BTreeMap<String, Installed> = BTreeMap::new();
    for folder in folders {
        let Ok(entries) = std::fs::read_dir(folder) else { continue };
        for entry in entries.flatten() {
            let aff = entry.path();
            if aff.extension().and_then(|e| e.to_str()) != Some("aff") {
                continue;
            }
            let dic = aff.with_extension("dic");
            let Some(language) = aff.file_stem().map(|s| s.to_string_lossy().to_string()) else { continue };
            // Skip hyphenation and thesaurus files, and links to other names.
            if !dic.exists() || language.starts_with("hyph") || language.starts_with("th_") {
                continue;
            }
            found.entry(language.clone()).or_insert(Installed { language, aff, dic });
        }
    }
    found.into_values().collect()
}

pub fn installed() -> Vec<Installed> {
    installed_in(&dictionary_folders())
}

/// The language to check in: `chosen` if installed, else the one of the
/// user's locale (`LANG`, such as "en_GB.UTF-8"), else English, else any.
pub fn pick_language(installed: &[Installed], chosen: &str, locale: &str) -> Option<String> {
    let have = |name: &str| installed.iter().any(|d| d.language == name);
    if !chosen.is_empty() && have(chosen) {
        return Some(chosen.to_string());
    }
    let locale = locale.split(['.', '@']).next().unwrap_or("");
    if have(locale) {
        return Some(locale.to_string());
    }
    // The same language from another country.
    let base = locale.split('_').next().unwrap_or("");
    let similar = installed.iter().find(|d| !base.is_empty() && d.language.split(['_', '-']).next() == Some(base));
    if let Some(similar) = similar {
        return Some(similar.language.clone());
    }
    ["en_US", "en_GB"].iter().find(|l| have(l)).map(|l| l.to_string()).or_else(|| installed.first().map(|d| d.language.clone()))
}

/// Read a dictionary, converting files in an older encoding (as the `SET`
/// line of the .aff file names it) to UTF-8.
pub fn load(dictionary: &Installed) -> Result<Dictionary, String> {
    let aff = std::fs::read(&dictionary.aff).map_err(|e| e.to_string())?;
    let dic = std::fs::read(&dictionary.dic).map_err(|e| e.to_string())?;
    let declared = String::from_utf8_lossy(&aff)
        .lines()
        .find_map(|l| l.strip_prefix("SET ").map(|s| s.trim().to_string()))
        .unwrap_or_else(|| "UTF-8".to_string());
    let encoding = encoding_rs::Encoding::for_label(declared.as_bytes()).unwrap_or(encoding_rs::UTF_8);
    let decode = |bytes: &[u8]| encoding.decode(bytes).0.into_owned();
    let (aff, dic) = (decode(&aff), decode(&dic));
    // spellbook reads UTF-8 only, so say that is what the files now are.
    let aff = if encoding == encoding_rs::UTF_8 { aff } else { aff.replacen(&format!("SET {}", declared), "SET UTF-8", 1) };
    Dictionary::new(&aff, &dic).map_err(|e| e.to_string())
}

/// A word in some text: where it starts and ends, in characters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Word {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '\'' || c == '\u{2019}'
}

/// The words in `text` worth checking. Leaves out code-like tokens, and
/// any word in a run of non-space text that looks like an address or path.
pub fn words(text: &str) -> Vec<Word> {
    let chars: Vec<char> = text.chars().collect();
    let mut out = Vec::new();
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_whitespace() {
            i += 1;
            continue;
        }
        // A run of non-space text, such as "https://x.org/a" or "word,".
        let chunk_start = i;
        while i < chars.len() && !chars[i].is_whitespace() {
            i += 1;
        }
        let chunk: String = chars[chunk_start..i].iter().collect();
        if looks_like_address(&chunk) {
            continue;
        }
        let mut j = chunk_start;
        while j < i {
            if !is_word_char(chars[j]) {
                j += 1;
                continue;
            }
            let start = j;
            while j < i && is_word_char(chars[j]) {
                j += 1;
            }
            // Apostrophes around a word are quotes, not part of it.
            let (mut s, mut e) = (start, j);
            while s < e && matches!(chars[s], '\'' | '\u{2019}') {
                s += 1;
            }
            while e > s && matches!(chars[e - 1], '\'' | '\u{2019}') {
                e -= 1;
            }
            let word: String = chars[s..e].iter().collect();
            if worth_checking(&word) {
                out.push(Word { start: s, end: e, text: word });
            }
        }
    }
    out
}

/// Whether a run of non-space text is an address, a path, a file name, or
/// code (where spelling does not apply).
fn looks_like_address(chunk: &str) -> bool {
    if chunk.contains("://") || chunk.contains('@') || chunk.contains('/') || chunk.contains('\\') {
        return true;
    }
    // A dot between letters, as in "main.rs" or "self.value", but not at
    // the end of a sentence.
    let chars: Vec<char> = chunk.chars().collect();
    chars.windows(3).any(|w| w[0].is_alphanumeric() && w[1] == '.' && w[2].is_alphanumeric())
        || chunk.contains("::")
        || chunk.contains("->")
}

/// The longest run of letters checked as a word. No real word is longer,
/// and a long line of unbroken letters (a minified file, a data dump) would
/// otherwise be one enormous "misspelled word" to underline on every redraw.
const LONGEST_WORD: usize = 60;

fn worth_checking(word: &str) -> bool {
    let letters = word.chars().filter(|c| c.is_alphabetic()).count();
    if letters < 2 || letters > LONGEST_WORD || word.chars().any(|c| c.is_numeric() || c == '_') {
        return false;
    }
    let mut chars = word.chars().filter(|c| c.is_alphabetic());
    let first_upper = chars.next().is_some_and(char::is_uppercase);
    let rest: Vec<char> = chars.collect();
    let rest_upper = rest.iter().filter(|c| c.is_uppercase()).count();
    // ALLCAPS (acronyms) and camelCase are names, not prose.
    let all_caps = first_upper && rest_upper == rest.len();
    let camel = rest_upper > 0 && rest_upper < rest.len();
    !all_caps && !camel
}

/// Words the user has added, kept in `dictionary.txt` in the configuration
/// folder, one to a line.
pub fn personal_path() -> PathBuf {
    crate::config::Settings::config_dir().join("dictionary.txt")
}

pub fn load_personal(path: &Path) -> HashSet<String> {
    std::fs::read_to_string(path)
        .map(|t| t.lines().map(str::trim).filter(|l| !l.is_empty()).map(str::to_string).collect())
        .unwrap_or_default()
}

pub fn add_personal(path: &Path, word: &str) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    writeln!(file, "{}", word)
}

/// A dictionary with the user's own words.
#[derive(Clone)]
pub struct Speller {
    pub language: String,
    dictionary: Arc<Dictionary>,
    personal: Arc<HashSet<String>>,
}

impl Speller {
    pub fn new(language: String, dictionary: Arc<Dictionary>, personal: HashSet<String>) -> Self {
        Speller { language, dictionary, personal: Arc::new(personal) }
    }

    pub fn with_personal(&self, personal: HashSet<String>) -> Self {
        Speller { personal: Arc::new(personal), ..self.clone() }
    }

    pub fn check(&self, word: &str) -> bool {
        // Typographic apostrophes are spelled ' in dictionaries.
        let word = word.replace('\u{2019}', "'");
        self.personal.contains(&word) || self.personal.contains(&word.to_lowercase()) || self.dictionary.check(&word)
    }

    /// Up to `limit` spellings for a misspelled word, the likeliest first.
    pub fn suggest(&self, word: &str, limit: usize) -> Vec<String> {
        let mut out = Vec::new();
        self.dictionary.suggest(&word.replace('\u{2019}', "'"), &mut out);
        out.truncate(limit);
        out
    }

    /// The misspelled words in `text`.
    #[cfg(test)]
    pub fn misspelled(&self, text: &str) -> Vec<Word> {
        words(text).into_iter().filter(|w| !self.check(&w.text)).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texts(text: &str) -> Vec<String> {
        words(text).into_iter().map(|w| w.text).collect()
    }

    #[test]
    fn which_words_are_checked() {
        assert_eq!(texts("Hello, wrold! It's 'quoted'."), ["Hello", "wrold", "It's", "quoted"]);
        // Code-like tokens are left alone.
        assert_eq!(texts("call snake_case and camelCase or HTTP x2 a"), ["call", "and", "or"]);
        // So are addresses, paths, and file names, whole.
        assert_eq!(texts("see https://exmaple.org/pth, mail me@exmaple.org, open src/mian.rs or main.rs."), ["see", "mail", "open", "or"]);
        assert_eq!(texts("use std::fs or a->b, then stop."), ["use", "or", "then", "stop"]);
        // Positions are in characters.
        let found = words("\u{e9}t\u{e9} wrod");
        assert_eq!((found[1].start, found[1].end, found[1].text.as_str()), (4, 8, "wrod"));
    }

    #[test]
    fn enormous_words_are_not_checked() {
        let long = "x".repeat(LONGEST_WORD + 1);
        assert_eq!(texts(&format!("a wrold {long} here")), ["wrold", "here"]);
        assert_eq!(texts(&"q".repeat(LONGEST_WORD)).len(), 1, "the longest still is");
        // A megabyte of letters in one line splits into no words at once.
        let start = std::time::Instant::now();
        assert!(words(&"z".repeat(1_000_000)).is_empty());
        assert!(start.elapsed() < std::time::Duration::from_secs(2));
    }

    #[test]
    fn choosing_a_language() {
        let d = |l: &str| Installed { language: l.into(), aff: PathBuf::new(), dic: PathBuf::new() };
        let installed = [d("de_DE"), d("en_GB"), d("en_US")];
        assert_eq!(pick_language(&installed, "de_DE", "en_US.UTF-8").as_deref(), Some("de_DE"), "chosen");
        assert_eq!(pick_language(&installed, "", "en_GB.UTF-8").as_deref(), Some("en_GB"), "the locale's");
        assert_eq!(pick_language(&installed, "fr_FR", "de_AT.UTF-8").as_deref(), Some("de_DE"), "a near one");
        assert_eq!(pick_language(&installed, "", "C").as_deref(), Some("en_US"), "else English");
        assert_eq!(pick_language(&[d("nl_NL")], "", "C").as_deref(), Some("nl_NL"), "else any");
        assert_eq!(pick_language(&[], "", "en_US"), None);
    }

    #[test]
    fn personal_words() {
        let dir = std::env::temp_dir().join(format!("indiedit-dict-{}", std::process::id()));
        let path = dir.join("dictionary.txt");
        add_personal(&path, "indiEdit").unwrap();
        add_personal(&path, "Milano").unwrap();
        assert_eq!(load_personal(&path), ["indiEdit".to_string(), "Milano".to_string()].into_iter().collect());
        assert!(load_personal(&dir.join("missing.txt")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// With a real dictionary, when one is installed.
    #[test]
    fn checking_with_a_dictionary() {
        let installed = installed();
        let Some(english) = installed.iter().find(|d| d.language.starts_with("en")) else {
            eprintln!("skipping: no English Hunspell dictionary installed");
            return;
        };
        let speller = Speller::new(english.language.clone(), Arc::new(load(english).unwrap()), HashSet::new());
        assert!(speller.check("hello") && speller.check("Hello") && speller.check("it\u{2019}s"));
        assert!(!speller.check("wrold"));
        assert!(speller.suggest("wrold", 5).contains(&"world".to_string()));
        let found: Vec<String> = speller.misspelled("The quick brwon fox jumpd.").into_iter().map(|w| w.text).collect();
        assert_eq!(found, ["brwon", "jumpd"]);
        let mut mine = HashSet::new();
        mine.insert("brwon".to_string());
        assert!(speller.with_personal(mine).check("brwon"));
    }
}
