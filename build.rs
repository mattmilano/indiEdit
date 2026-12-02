//! Compile the resources (the application's icons) into the program, and
//! note the Git commit it is built from, for the About dialog.

fn main() {
    glib_build_tools::compile_resources(&["data"], "data/resources.gresource.xml", "indiedit.gresource");

    let commit = std::process::Command::new("git")
        .args(["rev-parse", "--short=7", "HEAD"])
        .output()
        .ok()
        .filter(|out| out.status.success())
        .map(|out| String::from_utf8_lossy(&out.stdout).trim().to_string())
        .unwrap_or_default();
    println!("cargo:rustc-env=INDIEDIT_COMMIT={}", commit);
    // Noted again when another commit is checked out, or made.
    if let Ok(head) = std::fs::read_to_string(".git/HEAD") {
        println!("cargo:rerun-if-changed=.git/HEAD");
        if let Some(branch) = head.strip_prefix("ref: ").map(str::trim) {
            for file in [format!(".git/{}", branch), ".git/packed-refs".to_string()] {
                if std::path::Path::new(&file).exists() {
                    println!("cargo:rerun-if-changed={}", file);
                }
            }
        }
    }
}
