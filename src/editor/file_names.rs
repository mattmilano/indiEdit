//! The name Save As suggests for a document that has never been saved:
//! "untitled" with the extension its language is usually saved with.

/// Languages whose usual name is not the first one GtkSourceView lists
/// (it puts `*.markdown` before `*.md`, `Containerfile` before `Dockerfile`).
const USUAL: &[(&str, &str)] = &[
    ("markdown", "untitled.md"),
    ("asciidoc", "untitled.adoc"),
    ("cpphdr", "untitled.hpp"),
    ("docker", "Dockerfile"),
    ("makefile", "Makefile"),
    ("changelog", "ChangeLog"),
    ("julia", "untitled.jl"),
];

/// The name to suggest for a document in `language` (a GtkSourceView id,
/// `None` for plain text), whose file-name patterns are `globs`.
pub fn suggested_name(language: Option<&str>, globs: &[String]) -> String {
    let Some(language) = language else {
        return "untitled.txt".to_string();
    };
    if let Some((_, name)) = USUAL.iter().find(|(id, _)| *id == language) {
        return name.to_string();
    }
    // The first pattern that is an extension ("*.py") or a whole name
    // ("CMakeLists.txt", "meson.build").
    let plain = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_alphanumeric() || "._+-".contains(c));
    globs
        .iter()
        .map(|glob| glob.trim())
        .find_map(|glob| match glob.strip_prefix("*.") {
            Some(extension) if plain(extension) => Some(format!("untitled.{extension}")),
            Some(_) => None,
            None if plain(glob) => Some(glob.to_string()),
            None => None,
        })
        .unwrap_or_else(|| "untitled.txt".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn globs(list: &str) -> Vec<String> {
        list.split(';').map(String::from).collect()
    }

    #[test]
    fn the_name_has_the_language_s_usual_extension() {
        assert_eq!(suggested_name(None, &[]), "untitled.txt");
        assert_eq!(suggested_name(Some("markdown"), &globs("*.markdown;*.md;*.mkd")), "untitled.md");
        assert_eq!(suggested_name(Some("python3"), &globs("*.py;*.py3;*.pyi")), "untitled.py");
        assert_eq!(suggested_name(Some("rust"), &globs("*.rs")), "untitled.rs");
        assert_eq!(suggested_name(Some("cpp"), &globs("*.cpp;*.cxx;*.cc")), "untitled.cpp");
        assert_eq!(suggested_name(Some("erb-html"), &globs("*.html.erb;*.rhtml")), "untitled.html.erb");
        assert_eq!(suggested_name(Some("docker"), &globs("Containerfile;Dockerfile")), "Dockerfile");
    }

    #[test]
    fn a_language_known_by_a_whole_name_gets_that_name() {
        assert_eq!(suggested_name(Some("cmake"), &globs("CMakeLists.txt;*.cmake")), "CMakeLists.txt");
        assert_eq!(suggested_name(Some("meson"), &globs("meson.build;meson_options.txt")), "meson.build");
        assert_eq!(suggested_name(Some("makefile"), &globs("[Mm]akefile;GNUmakefile;*.mk")), "Makefile");
        // Patterns that are not a name are passed over.
        assert_eq!(suggested_name(Some("gtkrc"), &globs(".gtkrc-*;gtkrc")), "gtkrc");
        assert_eq!(suggested_name(Some("sh"), &globs("*bashrc;*.sh")), "untitled.sh");
        assert_eq!(suggested_name(Some("todotxt"), &[]), "untitled.txt", "no patterns at all");
    }
}
