//! Document symbol scanning for the "Go to Symbol" navigator.
//!
//! GtkSourceView 5 does not expose a symbol/function list, so we derive one by
//! scanning the buffer text with a small set of language-aware regular
//! expressions. This is intentionally heuristic (no full parse) but fast and
//! good enough to jump around a file. The logic is UI-free and unit-tested.

use regex::Regex;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SymbolKind {
    Function,
    Class,
    Heading,
    Other,
}

impl SymbolKind {
    /// A short glyph shown next to the symbol name in the navigator.
    pub fn icon(&self) -> &'static str {
        match self {
            SymbolKind::Function => "\u{0192}", // ƒ
            SymbolKind::Class => "\u{25C7}",    // ◇
            SymbolKind::Heading => "\u{00A7}",  // §
            SymbolKind::Other => "\u{2022}",    // •
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    pub name: String,
    /// 1-based line number.
    pub line: i32,
    pub kind: SymbolKind,
}

/// Scan `text` for navigable symbols, using patterns appropriate to
/// `language` (the GtkSourceView language name, case-insensitive). Falls back to
/// a generic set of patterns for unknown languages.
pub fn scan_symbols(text: &str, language: &str) -> Vec<Symbol> {
    let lang = language.to_lowercase();

    let patterns: Vec<(&str, SymbolKind)> = match lang.as_str() {
        "rust" => vec![
            (r"^\s*(?:pub\s+)?(?:pub\s*\([^)]*\)\s+)?(?:default\s+)?(?:async\s+)?(?:const\s+)?(?:unsafe\s+)?fn\s+([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*(?:pub\s+)?struct\s+([A-Za-z0-9_]+)", SymbolKind::Class),
            (r"^\s*(?:pub\s+)?enum\s+([A-Za-z0-9_]+)", SymbolKind::Class),
            (r"^\s*(?:pub\s+)?trait\s+([A-Za-z0-9_]+)", SymbolKind::Class),
            (r"^\s*impl(?:\s*<[^>]*>)?\s+(.+?)\s*\{", SymbolKind::Other),
        ],
        "python" | "python 3" => vec![
            (r"^\s*def\s+([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*class\s+([A-Za-z0-9_]+)", SymbolKind::Class),
        ],
        "go" => vec![
            (r"^\s*func\s+(?:\([^)]*\)\s*)?([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*type\s+([A-Za-z0-9_]+)", SymbolKind::Class),
        ],
        "javascript" | "typescript" | "jsx" | "tsx" | "js" | "ts" => vec![
            (r"^\s*(?:export\s+)?(?:default\s+)?(?:async\s+)?function\s*\*?\s+([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*(?:export\s+)?(?:abstract\s+)?class\s+([A-Za-z0-9_]+)", SymbolKind::Class),
            (r"^\s*(?:export\s+)?(?:const|let|var)\s+([A-Za-z0-9_]+)\s*=\s*(?:async\s+)?(?:\([^)]*\)|[A-Za-z0-9_]+)\s*=>", SymbolKind::Function),
        ],
        "ruby" => vec![
            (r"^\s*def\s+([A-Za-z0-9_?!.]+)", SymbolKind::Function),
            (r"^\s*(?:class|module)\s+([A-Za-z0-9_:]+)", SymbolKind::Class),
        ],
        "c" | "c++" | "cpp" | "chdr" | "objc" | "java" | "c#" | "csharp" => vec![
            (r"^\s*(?:public\s+|private\s+|protected\s+|static\s+|final\s+|abstract\s+|virtual\s+|inline\s+)*class\s+([A-Za-z0-9_]+)", SymbolKind::Class),
            (r"^\s*(?:typedef\s+)?struct\s+([A-Za-z0-9_]+)", SymbolKind::Class),
            (r"^\s*(?:[A-Za-z_][\w:<>,\*&\s]+?\s+)+([A-Za-z_]\w*)\s*\([^;{]*\)\s*(?:const\s*)?\{?\s*$", SymbolKind::Function),
        ],
        "markdown" => return scan_markdown(text),
        _ => vec![
            (r"^\s*(?:pub\s+)?(?:async\s+)?fn\s+([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*def\s+([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*(?:export\s+)?(?:async\s+)?function\s+([A-Za-z0-9_]+)", SymbolKind::Function),
            (r"^\s*(?:class|struct)\s+([A-Za-z0-9_]+)", SymbolKind::Class),
        ],
    };

    let compiled: Vec<(Regex, SymbolKind)> = patterns
        .into_iter()
        .filter_map(|(p, k)| Regex::new(p).ok().map(|re| (re, k)))
        .collect();

    let mut symbols = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        for (re, kind) in &compiled {
            if let Some(caps) = re.captures(line) {
                if let Some(m) = caps.get(1) {
                    let name = m.as_str().trim().to_string();
                    if !name.is_empty() {
                        symbols.push(Symbol { name, line: (i as i32) + 1, kind: kind.clone() });
                    }
                    break; // one symbol per line
                }
            }
        }
    }
    symbols
}

/// Markdown headings become symbols, indented by their level.
fn scan_markdown(text: &str) -> Vec<Symbol> {
    let re = Regex::new(r"^(#{1,6})\s+(.+?)\s*#*\s*$").unwrap();
    let mut symbols = Vec::new();
    for (i, line) in text.split('\n').enumerate() {
        if let Some(caps) = re.captures(line) {
            let level = caps.get(1).map(|m| m.as_str().len()).unwrap_or(1);
            let title = caps.get(2).map(|m| m.as_str().trim()).unwrap_or("");
            if !title.is_empty() {
                let indent = "  ".repeat(level.saturating_sub(1));
                symbols.push(Symbol {
                    name: format!("{}{}", indent, title),
                    line: (i as i32) + 1,
                    kind: SymbolKind::Heading,
                });
            }
        }
    }
    symbols
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(symbols: &[Symbol]) -> Vec<&str> {
        symbols.iter().map(|s| s.name.as_str()).collect()
    }

    #[test]
    fn rust_symbols() {
        let src = "pub fn foo() {}\nstruct Bar {}\n    async fn baz() {}\nenum E { A }\n";
        let syms = scan_symbols(src, "Rust");
        assert_eq!(names(&syms), vec!["foo", "Bar", "baz", "E"]);
        assert_eq!(syms[0].line, 1);
        assert_eq!(syms[2].line, 3);
        assert_eq!(syms[1].kind, SymbolKind::Class);
    }

    #[test]
    fn python_symbols() {
        let src = "class Animal:\n    def __init__(self):\n        pass\n    def speak(self):\n        pass\n";
        let syms = scan_symbols(src, "Python 3");
        assert_eq!(names(&syms), vec!["Animal", "__init__", "speak"]);
    }

    #[test]
    fn javascript_symbols() {
        let src = "export function run() {}\nconst add = (a, b) => a + b\nclass Widget {}\n";
        let syms = scan_symbols(src, "JavaScript");
        assert_eq!(names(&syms), vec!["run", "add", "Widget"]);
    }

    #[test]
    fn markdown_headings() {
        let src = "# Title\nintro\n## Section\n### Sub\n";
        let syms = scan_symbols(src, "Markdown");
        assert_eq!(syms.len(), 3);
        assert_eq!(syms[0].name, "Title");
        assert_eq!(syms[2].name, "    Sub");
        assert_eq!(syms[1].kind, SymbolKind::Heading);
    }

    #[test]
    fn generic_fallback() {
        let src = "def handler():\n    pass\nfunction other() {}\n";
        let syms = scan_symbols(src, "Plain Text");
        assert_eq!(names(&syms), vec!["handler", "other"]);
    }

    #[test]
    fn no_symbols_is_empty() {
        assert!(scan_symbols("just some prose\nwith no code\n", "Rust").is_empty());
    }
}
