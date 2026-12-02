//! Compile the resources (the application's icons) into the program.

fn main() {
    glib_build_tools::compile_resources(&["data"], "data/resources.gresource.xml", "indiedit.gresource");
}
