use std::path::Path;

#[allow(dead_code)] // helper surface kept for upcoming file-type features
pub struct FileUtils;

#[allow(dead_code)]
impl FileUtils {
    pub fn get_language_from_extension(path: &Path) -> Option<&'static str> {
        let ext = path.extension()?.to_str()?.to_lowercase();

        match ext.as_str() {
            "rs" => Some("rust"),
            "py" | "pyw" | "pyi" => Some("python3"),
            "js" | "mjs" | "cjs" => Some("javascript"),
            "ts" => Some("typescript"),
            "tsx" => Some("tsx"),
            "jsx" => Some("jsx"),
            "c" => Some("c"),
            "h" => Some("chdr"),
            "cpp" | "cc" | "cxx" | "c++" => Some("cpp"),
            "hpp" | "hh" | "hxx" | "h++" => Some("cpphdr"),
            "java" => Some("java"),
            "go" => Some("go"),
            "rb" | "ruby" => Some("ruby"),
            "php" => Some("php"),
            "html" | "htm" => Some("html"),
            "css" => Some("css"),
            "scss" => Some("scss"),
            "sass" => Some("sass"),
            "less" => Some("less"),
            "json" => Some("json"),
            "xml" => Some("xml"),
            "yaml" | "yml" => Some("yaml"),
            "toml" => Some("toml"),
            "md" | "markdown" => Some("markdown"),
            "sh" | "bash" => Some("sh"),
            "zsh" => Some("zsh"),
            "fish" => Some("fish"),
            "sql" => Some("sql"),
            "lua" => Some("lua"),
            "perl" | "pl" | "pm" => Some("perl"),
            "r" => Some("r"),
            "swift" => Some("swift"),
            "kt" | "kts" => Some("kotlin"),
            "scala" => Some("scala"),
            "groovy" => Some("groovy"),
            "clj" | "cljs" | "cljc" => Some("clojure"),
            "ex" | "exs" => Some("elixir"),
            "erl" | "hrl" => Some("erlang"),
            "hs" | "lhs" => Some("haskell"),
            "ml" | "mli" => Some("ocaml"),
            "fs" | "fsi" | "fsx" => Some("fsharp"),
            "cs" => Some("csharp"),
            "vb" => Some("vbnet"),
            "ps1" | "psm1" | "psd1" => Some("powershell"),
            "dockerfile" => Some("dockerfile"),
            "makefile" | "mk" => Some("makefile"),
            "cmake" => Some("cmake"),
            "nim" => Some("nim"),
            "zig" => Some("zig"),
            "v" => Some("vala"),
            "dart" => Some("dart"),
            "vue" => Some("vue"),
            "svelte" => Some("svelte"),
            "graphql" | "gql" => Some("graphql"),
            "proto" => Some("protobuf"),
            "tex" | "latex" => Some("latex"),
            "rst" => Some("rst"),
            "org" => Some("org"),
            "ini" | "conf" | "cfg" => Some("ini"),
            "diff" | "patch" => Some("diff"),
            "asm" | "s" => Some("asm"),
            "d" => Some("d"),
            "ada" | "adb" | "ads" => Some("ada"),
            "fortran" | "f90" | "f95" | "f03" => Some("fortran"),
            "cobol" | "cbl" => Some("cobol"),
            "lisp" | "lsp" | "cl" => Some("commonlisp"),
            "scm" | "ss" => Some("scheme"),
            "rkt" => Some("racket"),
            "tcl" => Some("tcl"),
            "awk" => Some("awk"),
            "sed" => Some("sed"),
            _ => None,
        }
    }

    pub fn is_binary_file(path: &Path) -> bool {
        if let Ok(content) = std::fs::read(path) {
            let check_bytes = content.len().min(8192);
            content[..check_bytes].iter().any(|&b| b == 0)
        } else {
            false
        }
    }

    pub fn format_file_size(bytes: u64) -> String {
        const KB: u64 = 1024;
        const MB: u64 = KB * 1024;
        const GB: u64 = MB * 1024;

        if bytes >= GB {
            format!("{:.2} GB", bytes as f64 / GB as f64)
        } else if bytes >= MB {
            format!("{:.2} MB", bytes as f64 / MB as f64)
        } else if bytes >= KB {
            format!("{:.2} KB", bytes as f64 / KB as f64)
        } else {
            format!("{} B", bytes)
        }
    }

    pub fn get_file_icon_name(path: &Path) -> &'static str {
        if path.is_dir() {
            return "folder-symbolic";
        }

        let ext = path.extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_lowercase();

        match ext.as_str() {
            "rs" => "text-x-rust-symbolic",
            "py" | "pyw" => "text-x-python-symbolic",
            "js" | "mjs" | "cjs" => "text-x-javascript-symbolic",
            "ts" | "tsx" => "text-x-typescript-symbolic",
            "c" | "h" => "text-x-c-symbolic",
            "cpp" | "hpp" | "cc" | "cxx" => "text-x-cpp-symbolic",
            "java" => "text-x-java-symbolic",
            "go" => "text-x-go-symbolic",
            "rb" => "text-x-ruby-symbolic",
            "php" => "text-x-php-symbolic",
            "html" | "htm" => "text-html-symbolic",
            "css" | "scss" | "sass" => "text-css-symbolic",
            "json" => "application-json-symbolic",
            "xml" => "text-xml-symbolic",
            "md" | "markdown" => "text-x-markdown-symbolic",
            "sh" | "bash" | "zsh" => "text-x-script-symbolic",
            "sql" => "text-x-sql-symbolic",
            "pdf" => "application-pdf-symbolic",
            "png" | "jpg" | "jpeg" | "gif" | "svg" | "webp" => "image-x-generic-symbolic",
            "mp3" | "wav" | "ogg" | "flac" => "audio-x-generic-symbolic",
            "mp4" | "mkv" | "avi" | "webm" => "video-x-generic-symbolic",
            "zip" | "tar" | "gz" | "xz" | "7z" | "rar" => "package-x-generic-symbolic",
            _ => "text-x-generic-symbolic",
        }
    }
}
