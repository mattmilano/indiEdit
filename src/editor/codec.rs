//! Converting between a file's bytes and the text being edited.
//!
//! A document is edited with plain `\n` line breaks and saved back in the
//! format it was read in: the same character encoding, byte order mark, and
//! line endings. Opening and saving a file without editing it reproduces it
//! byte for byte. When that is not possible, for example because the file mixes
//! line endings or contains bytes that are not valid in its encoding, decoding
//! says so, so the user can be warned before anything is overwritten.
//!
//! Detection order: a byte order mark if there is one, then UTF-8 if the bytes
//! are valid UTF-8, then a statistical guess among legacy encodings (Windows-1252,
//! Shift_JIS, and so on) by `chardetng`, the detector Firefox uses.
//!
//! This module is UI-free and unit-tested.

use encoding_rs::Encoding;
use std::borrow::Cow;
use std::fmt;

/// How lines end in a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LineEnding {
    /// `\n`: Linux, macOS, and most source code.
    Lf,
    /// `\r\n`: Windows.
    CrLf,
    /// `\r`: classic Mac OS.
    Cr,
}

impl LineEnding {
    pub const ALL: [LineEnding; 3] = [LineEnding::Lf, LineEnding::CrLf, LineEnding::Cr];

    /// Short name for the status bar.
    pub fn label(self) -> &'static str {
        match self {
            LineEnding::Lf => "LF",
            LineEnding::CrLf => "CRLF",
            LineEnding::Cr => "CR",
        }
    }

    /// Name for menus.
    pub fn menu_label(self) -> &'static str {
        match self {
            LineEnding::Lf => "Unix and macOS (LF)",
            LineEnding::CrLf => "Windows (CRLF)",
            LineEnding::Cr => "Classic Mac OS (CR)",
        }
    }

    /// Stable identifier, used as a menu action target.
    pub fn id(self) -> &'static str {
        match self {
            LineEnding::Lf => "lf",
            LineEnding::CrLf => "crlf",
            LineEnding::Cr => "cr",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|e| e.id() == id)
    }

    fn chars(self) -> &'static str {
        match self {
            LineEnding::Lf => "\n",
            LineEnding::CrLf => "\r\n",
            LineEnding::Cr => "\r",
        }
    }
}

/// An encoding offered in the Document menu.
#[derive(Debug)]
pub struct EncodingChoice {
    /// Stable identifier, used as a menu action target.
    pub id: &'static str,
    /// Name for menus.
    pub menu_label: &'static str,
    pub encoding: &'static Encoding,
    pub bom: bool,
}

const fn choice(
    id: &'static str,
    menu_label: &'static str,
    encoding: &'static Encoding,
    bom: bool,
) -> EncodingChoice {
    EncodingChoice { id, menu_label, encoding, bom }
}

/// The encodings offered for saving and reopening, grouped by script. The
/// legacy encodings cover everything the detector can guess.
pub static ENCODINGS: &[EncodingChoice] = &[
    choice("utf-8", "Unicode (UTF-8)", encoding_rs::UTF_8, false),
    choice("utf-8-bom", "Unicode (UTF-8 with BOM)", encoding_rs::UTF_8, true),
    choice("utf-16le", "Unicode (UTF-16 LE)", encoding_rs::UTF_16LE, true),
    choice("utf-16be", "Unicode (UTF-16 BE)", encoding_rs::UTF_16BE, true),
    choice("windows-1252", "Western (Windows-1252, ISO-8859-1)", encoding_rs::WINDOWS_1252, false),
    choice("iso-8859-15", "Western (ISO-8859-15)", encoding_rs::ISO_8859_15, false),
    choice("windows-1250", "Central European (Windows-1250)", encoding_rs::WINDOWS_1250, false),
    choice("iso-8859-2", "Central European (ISO-8859-2)", encoding_rs::ISO_8859_2, false),
    choice("windows-1257", "Baltic (Windows-1257)", encoding_rs::WINDOWS_1257, false),
    choice("iso-8859-4", "Baltic (ISO-8859-4)", encoding_rs::ISO_8859_4, false),
    choice("iso-8859-13", "Baltic (ISO-8859-13)", encoding_rs::ISO_8859_13, false),
    choice("windows-1251", "Cyrillic (Windows-1251)", encoding_rs::WINDOWS_1251, false),
    choice("koi8-r", "Cyrillic (KOI8-R)", encoding_rs::KOI8_R, false),
    choice("koi8-u", "Cyrillic (KOI8-U)", encoding_rs::KOI8_U, false),
    choice("iso-8859-5", "Cyrillic (ISO-8859-5)", encoding_rs::ISO_8859_5, false),
    choice("ibm866", "Cyrillic (IBM 866)", encoding_rs::IBM866, false),
    choice("windows-1253", "Greek (Windows-1253)", encoding_rs::WINDOWS_1253, false),
    choice("iso-8859-7", "Greek (ISO-8859-7)", encoding_rs::ISO_8859_7, false),
    choice("windows-1254", "Turkish (Windows-1254)", encoding_rs::WINDOWS_1254, false),
    choice("windows-1255", "Hebrew (Windows-1255)", encoding_rs::WINDOWS_1255, false),
    choice("iso-8859-8", "Hebrew (ISO-8859-8)", encoding_rs::ISO_8859_8, false),
    choice("windows-1256", "Arabic (Windows-1256)", encoding_rs::WINDOWS_1256, false),
    choice("iso-8859-6", "Arabic (ISO-8859-6)", encoding_rs::ISO_8859_6, false),
    choice("windows-874", "Thai (Windows-874)", encoding_rs::WINDOWS_874, false),
    choice("windows-1258", "Vietnamese (Windows-1258)", encoding_rs::WINDOWS_1258, false),
    choice("shift_jis", "Japanese (Shift_JIS)", encoding_rs::SHIFT_JIS, false),
    choice("euc-jp", "Japanese (EUC-JP)", encoding_rs::EUC_JP, false),
    choice("iso-2022-jp", "Japanese (ISO-2022-JP)", encoding_rs::ISO_2022_JP, false),
    choice("gbk", "Chinese Simplified (GBK)", encoding_rs::GBK, false),
    choice("gb18030", "Chinese Simplified (GB18030)", encoding_rs::GB18030, false),
    choice("big5", "Chinese Traditional (Big5)", encoding_rs::BIG5, false),
    choice("euc-kr", "Korean (EUC-KR)", encoding_rs::EUC_KR, false),
];

pub fn encoding_choice(id: &str) -> Option<&'static EncodingChoice> {
    ENCODINGS.iter().find(|c| c.id == id)
}

/// How a file is stored on disk.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FileFormat {
    pub encoding: &'static Encoding,
    /// Whether the file starts with a byte order mark.
    pub bom: bool,
    pub line_ending: LineEnding,
}

impl Default for FileFormat {
    /// The format of a new document: UTF-8 without a byte order mark, LF.
    fn default() -> Self {
        FileFormat { encoding: encoding_rs::UTF_8, bom: false, line_ending: LineEnding::Lf }
    }
}

impl FileFormat {
    /// Identifier of the encoding and byte-order-mark combination, matching
    /// [`EncodingChoice::id`] for the encodings offered in menus.
    pub fn encoding_id(&self) -> String {
        ENCODINGS
            .iter()
            .find(|c| c.encoding == self.encoding && c.bom == self.bom)
            .map(|c| c.id.to_string())
            .unwrap_or_else(|| self.encoding.name().to_lowercase())
    }

    /// Short name for the status bar, such as "UTF-8" or "Windows-1252".
    pub fn encoding_label(&self) -> String {
        let name = self.encoding.name();
        let name = match name.strip_prefix("windows-") {
            Some(number) => format!("Windows-{}", number),
            None => name.to_string(),
        };
        if self.bom && self.encoding == encoding_rs::UTF_8 {
            format!("{} with BOM", name)
        } else {
            name
        }
    }
}

/// Why saving a document unchanged would not reproduce its file exactly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Inexact {
    /// The file mixes line endings; saving writes them all one way.
    MixedLineEndings,
    /// Some bytes are not valid in the encoding and were read as U+FFFD (�).
    /// Saving writes the replacement character, not the original bytes.
    InvalidBytes,
    /// The bytes decode, but encoding the text again gives different bytes
    /// (some legacy encodings spell a character more than one way).
    NotRoundTrip,
}

/// A file's contents, ready to edit.
#[derive(Debug)]
pub struct Decoded {
    /// The text, with every line break as `\n`.
    pub text: String,
    pub format: FileFormat,
    /// `None` when saving `text` in `format` reproduces the file exactly.
    pub inexact: Option<Inexact>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum DecodeError {
    /// The file contains NUL characters, which text files do not, and which
    /// the text editing widget cannot hold.
    Binary,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            DecodeError::Binary => write!(
                f,
                "This appears to be a binary file, not text, so indiEdit cannot open it without damaging it."
            ),
        }
    }
}

impl std::error::Error for DecodeError {}

/// A character the chosen encoding has no way to write.
#[derive(Debug, PartialEq, Eq)]
pub struct EncodeError {
    pub character: char,
    /// 1-based position of the character.
    pub line: usize,
    pub column: usize,
    pub encoding: String,
}

impl fmt::Display for EncodeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "The character \u{201c}{}\u{201d} (line {}, column {}) cannot be written in {}. \
             Choose an encoding that includes it, such as Unicode (UTF-8), from Document \u{25b8} Encoding.",
            self.character, self.line, self.column, self.encoding
        )
    }
}

impl std::error::Error for EncodeError {}

/// How much of a large file to show the encoding detector. A few megabytes
/// is plenty to tell encodings apart.
const DETECTION_LIMIT: usize = 4 * 1024 * 1024;

/// Read `bytes` as text. With `forced`, decode with that encoding instead of
/// detecting one (for "Reopen with Encoding").
pub fn decode(bytes: &[u8], forced: Option<&'static Encoding>) -> Result<Decoded, DecodeError> {
    let (raw, encoding, bom_len, invalid) = read(bytes, forced)?;
    let (line_ending, mixed) = detect_line_ending(&raw);
    let text = normalize_newlines(&raw).into_owned();
    let format = FileFormat { encoding, bom: bom_len > 0, line_ending };

    let inexact = if invalid {
        Some(Inexact::InvalidBytes)
    } else if mixed {
        Some(Inexact::MixedLineEndings)
    } else if encode(&text, &format).ok().as_deref() != Some(bytes) {
        Some(Inexact::NotRoundTrip)
    } else {
        None
    };

    Ok(Decoded { text, format, inexact })
}

/// The text of `bytes` exactly as [`decode`] reads it (in the same
/// encoding, without a byte order mark, every line break as `\n`), without
/// checking that it could be written back: for reading only, as Find in
/// Files does, so that it sees what Replace All will change.
pub fn decode_text(bytes: &[u8]) -> Result<String, DecodeError> {
    let (raw, ..) = read(bytes, None)?;
    Ok(normalize_newlines(&raw).into_owned())
}

/// `bytes` decoded, before line breaks are touched: the text, its
/// encoding, the length of its byte order mark, and whether some bytes
/// were not valid in the encoding.
fn read(bytes: &[u8], forced: Option<&'static Encoding>) -> Result<(String, &'static Encoding, usize, bool), DecodeError> {
    let (encoding, bom_len) = match forced {
        Some(encoding) => (encoding, bom_length(bytes, encoding)),
        None => match Encoding::for_bom(bytes) {
            Some((encoding, len)) => (encoding, len),
            None => (detect(bytes), 0),
        },
    };
    let body = &bytes[bom_len..];

    let (raw, invalid) = match encoding.decode_without_bom_handling_and_without_replacement(body) {
        Some(text) => (text, false),
        None => (encoding.decode_without_bom_handling(body).0, true),
    };
    if raw.contains('\0') {
        return Err(DecodeError::Binary);
    }
    Ok((raw.into_owned(), encoding, bom_len, invalid))
}

/// Turn edited text back into bytes for `format`. Line breaks of any kind are
/// written as the format's line ending, so text pasted in with other endings
/// is saved consistently. Fails, rather than writing a substitute, if the
/// encoding cannot represent a character.
pub fn encode(text: &str, format: &FileFormat) -> Result<Vec<u8>, EncodeError> {
    let normalized = normalize_newlines(text);
    let text: Cow<str> = match format.line_ending {
        LineEnding::Lf => normalized,
        ending => Cow::Owned(normalized.replace('\n', ending.chars())),
    };

    let encoding = format.encoding;
    let mut out = Vec::with_capacity(text.len() + 3);
    if encoding == encoding_rs::UTF_16LE || encoding == encoding_rs::UTF_16BE {
        // encoding_rs only decodes UTF-16, so write it directly.
        let little = encoding == encoding_rs::UTF_16LE;
        let unit = |u: u16| if little { u.to_le_bytes() } else { u.to_be_bytes() };
        if format.bom {
            out.extend_from_slice(&unit(0xFEFF));
        }
        for u in text.encode_utf16() {
            out.extend_from_slice(&unit(u));
        }
        return Ok(out);
    }
    if encoding == encoding_rs::UTF_8 {
        if format.bom {
            out.extend_from_slice(b"\xEF\xBB\xBF");
        }
        out.extend_from_slice(text.as_bytes());
        return Ok(out);
    }

    // encoding_rs writes an HTML character reference (`&#26085;`) for a
    // character the encoding lacks; for a text file that would be corruption.
    let (bytes, _, had_errors) = encoding.encode(&text);
    if had_errors {
        return Err(first_unencodable(&text, encoding));
    }
    out.extend_from_slice(&bytes);
    Ok(out)
}

/// Locate the first character of `text` that `encoding` cannot write.
fn first_unencodable(text: &str, encoding: &'static Encoding) -> EncodeError {
    let label = FileFormat { encoding, bom: false, line_ending: LineEnding::Lf }.encoding_label();
    let (mut line, mut column) = (1, 1);
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        if encoding.encode(ch.encode_utf8(&mut buf)).2 {
            return EncodeError { character: ch, line, column, encoding: label };
        }
        if ch == '\n' {
            line += 1;
            column = 1;
        } else {
            column += 1;
        }
    }
    // Unreachable in practice: the whole text failed, so some character does.
    EncodeError { character: '\u{FFFD}', line, column, encoding: label }
}

/// Whether `bytes` starts with the byte order mark for `encoding`, and if so
/// how long it is.
fn bom_length(bytes: &[u8], encoding: &'static Encoding) -> usize {
    match Encoding::for_bom(bytes) {
        Some((found, len)) if found == encoding => len,
        _ => 0,
    }
}

/// Pick an encoding for bytes without a byte order mark.
fn detect(bytes: &[u8]) -> &'static Encoding {
    if std::str::from_utf8(bytes).is_ok() {
        return encoding_rs::UTF_8;
    }
    let sample = &bytes[..bytes.len().min(DETECTION_LIMIT)];
    let mut detector = chardetng::EncodingDetector::new(chardetng::Iso2022JpDetection::Deny);
    detector.feed(sample, sample.len() == bytes.len());
    detector.guess(None, chardetng::Utf8Detection::Deny)
}

/// The line ending used most in `text`, and whether more than one kind
/// appears. Text without line breaks counts as LF.
pub fn detect_line_ending(text: &str) -> (LineEnding, bool) {
    let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
    let bytes = text.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' if bytes.get(i + 1) == Some(&b'\n') => {
                crlf += 1;
                i += 1;
            }
            b'\r' => cr += 1,
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }
    let kinds = [lf, crlf, cr].iter().filter(|&&n| n > 0).count();
    let ending = if crlf > lf && crlf >= cr {
        LineEnding::CrLf
    } else if cr > lf && cr > crlf {
        LineEnding::Cr
    } else {
        LineEnding::Lf
    };
    (ending, kinds > 1)
}

/// Convert every `\r\n` and lone `\r` to `\n`.
pub fn normalize_newlines(text: &str) -> Cow<'_, str> {
    if !text.contains('\r') {
        return Cow::Borrowed(text);
    }
    Cow::Owned(text.replace("\r\n", "\n").replace('\r', "\n"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn round_trip(bytes: &[u8]) -> Decoded {
        let decoded = decode(bytes, None).expect("decodes");
        assert_eq!(decoded.inexact, None, "expected an exact round trip");
        assert_eq!(encode(&decoded.text, &decoded.format).unwrap(), bytes);
        decoded
    }

    #[test]
    fn utf8_lf_is_the_default_and_round_trips() {
        let decoded = round_trip("caf\u{e9}\nna\u{ef}ve\n".as_bytes());
        assert_eq!(decoded.format, FileFormat::default());
        assert_eq!(decoded.text, "caf\u{e9}\nna\u{ef}ve\n");
    }

    #[test]
    fn empty_and_ascii_files_are_utf8() {
        assert_eq!(round_trip(b"").format, FileFormat::default());
        assert_eq!(round_trip(b"plain ascii").format, FileFormat::default());
    }

    #[test]
    fn crlf_is_edited_as_lf_and_saved_as_crlf() {
        let decoded = round_trip(b"one\r\ntwo\r\n");
        assert_eq!(decoded.text, "one\ntwo\n");
        assert_eq!(decoded.format.line_ending, LineEnding::CrLf);

        // Lines added while editing are written with the file's ending.
        let edited = format!("{}three\n", decoded.text);
        assert_eq!(encode(&edited, &decoded.format).unwrap(), b"one\r\ntwo\r\nthree\r\n");
    }

    #[test]
    fn classic_mac_line_endings() {
        let decoded = round_trip(b"one\rtwo\r");
        assert_eq!(decoded.text, "one\ntwo\n");
        assert_eq!(decoded.format.line_ending, LineEnding::Cr);
    }

    #[test]
    fn pasted_line_breaks_are_saved_in_the_file_ending() {
        let format = FileFormat { line_ending: LineEnding::CrLf, ..FileFormat::default() };
        assert_eq!(encode("a\r\nb\rc\n", &format).unwrap(), b"a\r\nb\r\nc\r\n");
        assert_eq!(encode("a\r\nb\rc\n", &FileFormat::default()).unwrap(), b"a\nb\nc\n");
    }

    #[test]
    fn mixed_line_endings_are_flagged_and_use_the_most_common() {
        let decoded = decode(b"a\r\nb\r\nc\nd\r\n", None).unwrap();
        assert_eq!(decoded.format.line_ending, LineEnding::CrLf);
        assert_eq!(decoded.inexact, Some(Inexact::MixedLineEndings));
        assert_eq!(decoded.text, "a\nb\nc\nd\n");
        assert_eq!(encode(&decoded.text, &decoded.format).unwrap(), b"a\r\nb\r\nc\r\nd\r\n");
    }

    #[test]
    fn line_ending_detection() {
        assert_eq!(detect_line_ending("no breaks"), (LineEnding::Lf, false));
        assert_eq!(detect_line_ending("a\nb\n"), (LineEnding::Lf, false));
        assert_eq!(detect_line_ending("a\r\nb\r\n"), (LineEnding::CrLf, false));
        assert_eq!(detect_line_ending("a\rb\r"), (LineEnding::Cr, false));
        assert_eq!(detect_line_ending("a\nb\r\n"), (LineEnding::Lf, true));
        assert_eq!(detect_line_ending("a\r\nb\r\nc\n"), (LineEnding::CrLf, true));
    }

    #[test]
    fn latin1_file_opens_as_windows_1252_and_round_trips() {
        // "Café crème brûlée" in ISO-8859-1: not valid UTF-8.
        let bytes = b"Caf\xe9 cr\xe8me br\xfbl\xe9e\n";
        let decoded = round_trip(bytes);
        assert_eq!(decoded.format.encoding, encoding_rs::WINDOWS_1252);
        assert_eq!(decoded.text, "Caf\u{e9} cr\u{e8}me br\u{fb}l\u{e9}e\n");
        assert_eq!(decoded.format.encoding_label(), "Windows-1252");
    }

    #[test]
    fn every_windows_1252_byte_round_trips() {
        // Every byte but NUL and CR (a lone CR beside LF would be a mixed line
        // ending, tested separately).
        let bytes: Vec<u8> = (1u8..=255).filter(|&b| b != b'\r').collect();
        let decoded = decode(&bytes, Some(encoding_rs::WINDOWS_1252)).unwrap();
        assert_eq!(decoded.inexact, None);
        assert_eq!(encode(&decoded.text, &decoded.format).unwrap(), bytes);
    }

    #[test]
    fn cyrillic_and_japanese_files_are_detected() {
        let russian = "Съешь же ещё этих мягких французских булок, да выпей чаю.\n".repeat(4);
        let (bytes, _, _) = encoding_rs::WINDOWS_1251.encode(&russian);
        let decoded = round_trip(&bytes);
        assert_eq!(decoded.format.encoding, encoding_rs::WINDOWS_1251);
        assert_eq!(decoded.text, russian);

        let japanese = "いろはにほへと ちりぬるを わかよたれそ つねならむ\n".repeat(4);
        let (bytes, _, _) = encoding_rs::SHIFT_JIS.encode(&japanese);
        let decoded = round_trip(&bytes);
        assert_eq!(decoded.format.encoding, encoding_rs::SHIFT_JIS);
        assert_eq!(decoded.text, japanese);
    }

    #[test]
    fn byte_order_marks_are_kept() {
        let decoded = round_trip(b"\xEF\xBB\xBFhello\n");
        assert!(decoded.format.bom);
        assert_eq!(decoded.text, "hello\n");
        assert_eq!(decoded.format.encoding_label(), "UTF-8 with BOM");
        assert_eq!(decoded.format.encoding_id(), "utf-8-bom");

        let le = b"\xFF\xFEh\x00i\x00\r\x00\n\x00";
        let decoded = round_trip(le);
        assert_eq!(decoded.format.encoding, encoding_rs::UTF_16LE);
        assert_eq!(decoded.text, "hi\n");
        assert_eq!(decoded.format.line_ending, LineEnding::CrLf);

        let be = b"\xFE\xFF\x00h\x00i";
        let decoded = round_trip(be);
        assert_eq!(decoded.format.encoding, encoding_rs::UTF_16BE);
        assert_eq!(decoded.text, "hi");
    }

    #[test]
    fn utf16_is_written_directly() {
        let format = FileFormat { encoding: encoding_rs::UTF_16LE, bom: true, line_ending: LineEnding::Lf };
        assert_eq!(encode("h\u{20ac}", &format).unwrap(), b"\xFF\xFEh\x00\xAC\x20");
        // A character outside the Basic Multilingual Plane becomes a surrogate pair.
        let format = FileFormat { encoding: encoding_rs::UTF_16BE, bom: false, ..format };
        assert_eq!(encode("\u{1F600}", &format).unwrap(), b"\xD8\x3D\xDE\x00");
    }

    #[test]
    fn forcing_an_encoding_reinterprets_the_bytes() {
        // Valid UTF-8 ("é"), reopened as Windows-1252, reads as two characters.
        let decoded = decode("\u{e9}".as_bytes(), Some(encoding_rs::WINDOWS_1252)).unwrap();
        assert_eq!(decoded.text, "\u{c3}\u{a9}");
        assert_eq!(decoded.format.encoding, encoding_rs::WINDOWS_1252);
        assert_eq!(decoded.inexact, None);

        // A forced encoding keeps a matching byte order mark.
        let decoded = decode(b"\xEF\xBB\xBFx", Some(encoding_rs::UTF_8)).unwrap();
        assert!(decoded.format.bom);
        assert_eq!(decoded.text, "x");
    }

    #[test]
    fn invalid_bytes_are_flagged() {
        // 0xFF is never valid UTF-8; forced UTF-8 replaces it with U+FFFD.
        let decoded = decode(b"ok \xFF here", Some(encoding_rs::UTF_8)).unwrap();
        assert_eq!(decoded.inexact, Some(Inexact::InvalidBytes));
        assert_eq!(decoded.text, "ok \u{FFFD} here");
    }

    #[test]
    fn binary_files_are_refused() {
        assert_eq!(decode(b"\x7fELF\x02\x01\x00\x00", None).unwrap_err(), DecodeError::Binary);
        assert_eq!(decode(b"text\0more", None).unwrap_err(), DecodeError::Binary);
    }

    #[test]
    fn unencodable_characters_are_refused_not_replaced() {
        let format = FileFormat { encoding: encoding_rs::WINDOWS_1252, ..FileFormat::default() };
        assert_eq!(encode("caf\u{e9} \u{20ac}5\n", &format).unwrap(), b"caf\xe9 \x805\n");

        let err = encode("fine\nalso \u{65e5}\n", &format).unwrap_err();
        assert_eq!(err.character, '\u{65e5}');
        assert_eq!((err.line, err.column), (2, 6));
        assert_eq!(err.encoding, "Windows-1252");
        assert!(err.to_string().contains("Unicode (UTF-8)"));
    }

    #[test]
    fn encoding_ids_match_the_menu() {
        for c in ENCODINGS {
            let format = FileFormat { encoding: c.encoding, bom: c.bom, line_ending: LineEnding::Lf };
            assert_eq!(format.encoding_id(), c.id, "{}", c.menu_label);
            assert!(encoding_choice(c.id).is_some());
        }
        for ending in LineEnding::ALL {
            assert_eq!(LineEnding::from_id(ending.id()), Some(ending));
        }
    }

    #[test]
    fn every_offered_encoding_round_trips_ascii() {
        for c in ENCODINGS {
            let format = FileFormat { encoding: c.encoding, bom: c.bom, line_ending: LineEnding::CrLf };
            let bytes = encode("plain text\nline two\n", &format).unwrap();
            let decoded = decode(&bytes, Some(c.encoding)).unwrap();
            assert_eq!(decoded.text, "plain text\nline two\n", "{}", c.menu_label);
            assert_eq!(decoded.format, format, "{}", c.menu_label);
        }
    }
}
