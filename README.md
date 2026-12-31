# indiEdit

A high-performance text editor for Linux, built with GTK4 and Rust.

## Features

- **Large Files**: multi-megabyte files open in well under a second, and the
  editor stays responsive while GTK finishes laying out very large ones in the
  background
- **Syntax Highlighting**: Support for 50+ programming languages via GtkSourceView 5.
  Click the language in the status bar (or Document ▸ Language...) for a
  searchable list of them to highlight the document as; its last row makes
  that language the one new documents start in (also Preferences ▸ Files).
  A new document saved as `notes.py` is highlighted as Python, unless you
  chose its language yourself; and Save As offers a new document a name with
  its language's extension (`untitled.md` for Markdown, `untitled.txt` for
  plain text)
- **Word Count**: the status bar counts the words and characters of the
  document, or of the selection out of the document's ("12 of 1,234
  words"). Its tooltip adds characters without spaces and lines. A word is
  text between spaces or dashes with a letter or digit in it, so a lone
  dash or bullet is not counted; characters leave out line breaks
- **Tabbed Interface**: Multiple document editing with tab support. A tab
  shows its document's whole name up to 50 characters, then ends in "…"
  (its tooltip has the rest); the "•" of unsaved changes always shows
- **Split Panes**: View multiple files side by side
- **File Browser**: Integrated project sidebar for easy navigation, on the
  left or right of the window (Preferences ▸ Window), shown and hidden with
  F9 or the button at its end of the header bar
- **Compact Window**: Preferences ▸ Window can hide the header bar (the
  buttons above the menus), leaving the window your desktop's own title bar
- **Focus Mode** (View ▸ Focus Mode, Ctrl+Alt+F): for writing. The window
  goes full screen with the document alone: no header bar, menus, tabs,
  sidebar, terminal, preview or status bar. The text sits in a column about
  seventy characters wide in the middle of the screen, in your desktop's
  font at the editor's size, with room between the lines, wrapped at words
  and without line numbers or the current-line highlight. Find (Ctrl+F) and
  the other shortcuts still work, and a new document opens the same way.
  Escape (or Ctrl+Alt+F again) puts everything back as it was; in Vi mode,
  Escape stays Vi's, so use Ctrl+Alt+F
- **Terminal**: Built-in terminal emulator
- **App Boxes**: a project's compilers, language servers and debuggers can
  come from one of your Distrobox containers instead of this computer (see
  [App Boxes](#app-boxes))
- **Global Search**: Search across all files with regular expression support
- **Unsaved Work Kept Safe**: while a document has unsaved changes (an
  untitled one too), indiEdit keeps a copy of it, written within two seconds
  of each change, in `~/.config/indiedit/drafts` (readable by you alone). If
  indiEdit ends without asking about them (a crash, a power cut, being
  killed at logout), the next start gives the documents back with their
  changes, still unsaved. Saving a document, or closing it (Save or Don't
  Save), lets its copy go. With Preferences ▸ "Keep unsaved documents on
  exit without asking", closing indiEdit asks nothing: the next start gives
  the documents back just the same (closing a single tab still asks)
- **Session Management**: Optionally restore previous session on startup.
  Documents reopen in the order of their tabs. The window opens at the size
  it last had, maximized if it was, and (on X11 desktops such as Cinnamon,
  MATE and Xfce) where it was on the screen; closed tiled to half the
  screen, it reopens covering that half
- **Keyboard-Driven**: Extensive keyboard shortcuts for efficient editing
- **Update Check**: once a day, and with Help ▸ Check for Updates, indiEdit
  looks for a newer version and offers it with a link to its download page
  (see [Updates](#updates))

### Working with Files

indiEdit changes nothing in a file that you did not edit: opening a file and
saving it reproduces it byte for byte. (The one exception is a project whose
`.editorconfig` asks for trailing whitespace to be trimmed or a final line
break added on saving; see below.)

- **Encodings**: opens UTF-8, UTF-16, and legacy encodings such as
  Windows-1252 (Latin-1), ISO-8859, KOI8-R, Shift_JIS, GBK, and Big5, detecting
  which one a file uses, and saves it back the same way. Document ▸ Encoding
  chooses the encoding to save in; Document ▸ Reopen with Encoding reads a file
  again when its encoding was guessed wrong.
- **Line Endings**: keeps a file's LF, CRLF, or CR line endings, including on
  the lines you add. Document ▸ Line Endings converts a file to another style.
  The status bar shows each document's encoding and line ending.
- **Honest Saving**: when a file cannot be reproduced exactly (it mixes line
  endings, or has bytes that are not valid in its encoding), a notice explains
  what saving will do, and saving asks first if it would alter bytes you did
  not edit. Saving refuses an encoding that cannot represent the text rather
  than writing substitutes. Binary files are refused rather than opened in a
  damaged form.
- **Changes on Disk**: when another program changes an open file, a document
  without unsaved changes reloads to show the new version. One with unsaved
  changes is left alone, with a notice offering to reload (Undo brings your
  text back) or keep your version. Saving never silently overwrites another
  program's changes, and a file that is deleted or moved is flagged.
  Document ▸ Reload from Disk reads a file again at any time.
- **Open and Save As**: the Open dialog starts in the folder you last opened
  a file from with it (before there is one, the current document's folder);
  Save As starts in the document's own folder, or there for a new one.
  Hidden files show in them as you last left them (Ctrl+H in the dialog):
  a dialog that starts inside a hidden folder such as `~/.config` doesn't
  change that.
- **Unsaved Work**: closing a tab or window, or quitting, offers to save every
  document with unsaved changes first. Saves replace the file in a single step,
  so a failure part way through leaves the previous version intact.
- **Remote Files**: File ▸ Open Location (Ctrl+L) opens a file on a server:
  `sftp://user@example.org/srv/www/index.html` (or simply
  `user@example.org:/srv/www/index.html`), and `ftp://`, `smb://`, `dav://`
  and the other locations GNOME's GVfs reaches, asking for a password when
  the server needs one. A folder opens in a file chooser to pick documents
  from (and in the sidebar too, where GVfs offers it as a folder). The
  document is edited in a copy on this computer, and saving sends it back;
  if it changed on the server meanwhile, nothing is overwritten unasked:
  replace the server's version, or take it instead of yours. If sending
  fails, the document stays marked as unsaved with a way to try again.
  Remote files also come from the Open dialog's other locations, the
  command line (`indiedit sftp://host/path`), Open Recent and the last
  session. Language servers and Git stay out of remote documents.

### Editing

- **Word Completion**: suggests words from every open document as you type,
  or on Ctrl+Space. Enter or Tab accepts a suggestion, as does clicking it;
  Escape, or a click anywhere else (in the text, the sidebar, another
  application), dismisses the list.
- **Closing Brackets and Quotes**: typing `(`, `[`, `{`, `"`, `'` or a
  backquote adds its closing one after the cursor, and typing that closing
  one steps over it. Preferences ▸ Editor chooses which do, or none. A quote
  typed just after a letter is an apostrophe (`don't`) and closes nothing,
  nor does one that ends a string; and in plain text and prose (Markdown,
  reStructuredText, AsciiDoc, LaTeX) quotes close nothing unless that is
  turned on, while brackets still do. Typed with text selected, an opening
  one puts the pair around the text instead (quotes too, in prose as well),
  leaving it selected so another can go around it; this can be turned off.
- **Indentation**: each file is edited with the indentation it already uses,
  tabs or spaces and how wide, detected from its contents. Tab types that at
  the cursor, or indents the selected lines (Shift+Tab unindents).
  Document ▸ Indentation overrides it for a document, and the status bar
  shows what is in effect.
- **EditorConfig**: follows a project's `.editorconfig` files. Indentation,
  tab width, and maximum line length (shown as the right margin) apply when a
  file opens; trimming trailing whitespace and ending with a line break apply
  when it is saved, as one undoable step; line endings and encoding apply to
  new files, while existing files keep their own. These settings take
  precedence over detected indentation.
- **Snippets** (BBEdit's clippings): type a snippet's trigger and press Tab
  to insert it (`for`, `if`, `main`, `fn`, `def`, `html5`, `lorem`, `date`
  and some 40 others are built in), or pick one from Edit ▸ Snippets ▸
  Insert Snippet (Ctrl+Shift+J), or from the completion list as you type a
  trigger. Tab and Shift+Tab move between the places to type in a snippet;
  a place used twice repeats what you type. Snippets keep the document's
  indentation, and one inserted over a selection can wrap it (`$SELECTION`).
  Edit ▸ Snippets ▸ New Snippet from Selection makes the selected text a
  snippet, for one language or all; Edit Snippets opens `snippets.toml` in
  the configuration folder, the built-in snippets included, and saving it
  puts changes to use at once. Snippets use the TextMate and language server
  syntax (`$1`, `${1:text}`, `${1|one,two|}`, `$0`) with variables for the
  selection, file name, date, your name, and the language's comment start;
  the file explains them. Preferences ▸ Editor turns Tab expansion and
  completion of snippets off.
- **Multiple Cursors**: Shift+Alt+Down and Shift+Alt+Up add a cursor on the
  line below or above; Ctrl+Shift+click adds one anywhere (or takes it
  away); Alt+J adds a cursor selecting the next place the selected word
  appears (the first press selects the word at the cursor), and
  Shift+Alt+J selects every place at once; Shift+Alt+I puts a cursor at the
  end of each selected line. Typing, Backspace and Delete, Return (indenting
  like each line), Tab, the arrows, Home and End (with Shift to select, Ctrl
  to go by word) then work at every cursor together, as one change that
  Undo takes back. Copy gives a line per cursor, and pasting as many lines
  as there are cursors gives one to each. Escape, or a click, goes back to
  one cursor. The status bar shows how many there are.
- **Column Selection**: drag with the middle mouse button to select a
  rectangle: a cursor on each line, selecting across (a plain middle click
  still pastes). Typing then replaces the column.
- **Macros**: Edit ▸ Macros ▸ Record Macro (Ctrl+Alt+R) records what you
  type and do in a document, until you press it again; the status bar shows
  when it is recording. Play Macro (Ctrl+Alt+K) plays it back at the
  cursor, and Play Macro Repeatedly plays it a number of times or down to
  the end of the document, as one change that Undo takes back. A macro
  records typing (closing brackets as typing does), editing and movement
  keys (Return, Tab, Backspace, Delete, arrows, Home, End, Page Up and Down,
  with Shift to select and Ctrl to go by word), and the editing commands of
  the Edit, Text and Markup menus, pasting included. Save Macro names it and
  keeps it, to play from Saved Macros; Edit Macros opens `macros.toml`, a
  plain list of steps that can be written by hand. Completion stays out of
  the way while recording, so a macro plays back as it was recorded.
- **Bookmarks**: Ctrl+F2 bookmarks the current line (or click the gutter), F2
  and Shift+F2 move to the next and previous bookmark. Bookmarks follow their
  lines as you edit.
- **Vi Mode**: View ▸ Vi Mode turns on Vim key bindings (normal, insert,
  visual and replace modes, motions, counts, registers, `:s` and more), with
  a command bar under the text. `:w`, `:e`, `:q`, `:wq`, `:x`, `:wa`, `:qa`
  and their `!` forms work on files, tabs, and the window. While it is on,
  Vim's own Ctrl keys take priority over the menu shortcuts that share them
  (Ctrl+A, B, D, E, F, I, O, R, U, V, W, X, Y and Ctrl+[); those commands
  remain in the menus.
- **Printing**: prints with syntax colours, line numbers, and wrapped lines,
  with the document's name and page numbers in the header and footer.

### Text Transformations

A BBEdit-inspired **Text** menu for working on the selection, or the whole
document when nothing is selected. Every transformation is a single undo step.

- **Change Case**: UPPERCASE, lowercase, Title Case, Toggle Case
- **Lines**: sort (ascending/descending, with a dialog for case-insensitive
  and de-duplicating sorts), remove duplicate lines, reverse lines,
  add/remove line numbers, prefix/suffix lines
- **Whitespace**: hard wrap, remove line breaks, trim trailing whitespace,
  entab, detab, zap gremlins (control characters, and the invisible ones
  that come with text copied from email and web pages: zero-width spaces
  and joiners, direction marks, soft hyphens... but not the joiners that
  hold emoji together). Pasting (by any means: Ctrl+V, the menus, the
  middle button, several carets) leaves invisible characters out of the
  start of a line, where they would stop a "> quote" or "- item" from
  being one, and says so in the status bar
- **Quotes**: straighten quotes, educate (smart) quotes
- **Process Lines**: grep-style line processing (literal or regular
  expression) to remove matching lines, keep only matching lines, or copy
  matching lines into a new document
- **Columns**: extract, cut, or delete a column of delimited text (CSV, TSV,
  and similar formats)
- **Text Factory**: chain transformations into a reusable pipeline, apply it in
  one step, and save or load named factories

### Code Navigation

- **Go to Symbol** (Ctrl+Shift+O): the current document's outline. With a
  language server (see below) it is the server's: nested (a class's
  methods under it), with each symbol's kind and signature, starting at the
  symbol the cursor is in. Otherwise indiEdit finds functions, classes, and
  Markdown headings itself, in Rust, Python, Go, JavaScript/TypeScript,
  C-family languages, Ruby, and Markdown, with a generic fallback for
  everything else; the window says which it shows, and why. Typing narrows
  the list (names starting with what you type first); Up and Down choose,
  Enter goes there, and Go Back (Alt+Left) returns.
- **Code Folding**: collapse and expand brace-delimited blocks

### Language Servers

indiEdit speaks the Language Server Protocol, so it understands code the way
VS Code, Kate, and Neovim do, using the same servers. When a document's
language has a server installed, indiEdit starts it for the document's
project (the folder with its `Cargo.toml`, `go.mod`, `package.json`,
`compile_commands.json`, or similar, or else its Git checkout) and keeps it
up to date as you type. One server serves every open file of a project.

- **Problems** the server finds are underlined as you type (red for errors,
  orange for warnings) and marked in the gutter; the status bar counts them
  and shows what the server is doing (such as indexing).
- **Problems panel** (Ctrl+Shift+M, or click the count in the status bar)
  lists every problem the servers report, in every file, open or not (such
  as those `cargo check` finds when you save). F8 and Shift+F8 go to the
  next and previous one, opening its file; while the Build tab is in front,
  or the servers report nothing, they go through the build's errors
  instead.
- **Completion** offers the server's suggestions as you type or after `.`
  and similar characters, ahead of word completion, with icons, types, and
  documentation. Functions are inserted as snippets: Tab moves between their
  arguments. Ctrl+Space asks at any time.
- **Signature hints**: typing a call shows the function's parameters above
  it, the one being typed in bold, with its documentation. They follow the
  arguments as you type and go when the call is closed or on Escape;
  Ctrl+Shift+Space shows them on request.
- **Hover** over a name to see its type and documentation, together with any
  problem there, and a Quick Fix button when the server can fix it.
- **Quick Fix** (Ctrl+.) lists the server's fixes for the problems at the
  cursor (its recommended one first, in bold), then its refactorings and
  other changes (such as "add explicit type", "fill struct", "organize
  imports", or "add a test"), for the selection if there is one. Choose one
  to make it; files it changes or creates are opened so the change can be
  checked before saving. Ctrl+. replaces GTK's emoji shortcut, which is still
  on Ctrl+;.
- **Go to Symbol** (Ctrl+Shift+O) shows the server's outline of the
  document (see Code Navigation above).
- **Go to Symbol in Project** (Ctrl+T) finds a function, type, or other
  name anywhere in the project, in files open or not, as you type: matches
  of the whole name first, then names starting with what you typed. Up and
  Down choose, Enter opens it. Every running language server is searched,
  so a project in several languages is searched in all of them. (clangd
  searches the files in `compile_commands.json` once it has indexed them.)
- **Go to Definition** (F12, or Ctrl+click) and **Go Back** (Alt+Left).
- **Find References** (Shift+F12) lists every use in the References tab of the
  bottom panel.
- **Rename Symbol** (Ctrl+Shift+R) renames a name everywhere it is used.
  Files that are not open are opened, so the changes can be checked before
  saving, and one Undo reverses them in each document.
- **Format Document** (Ctrl+Shift+I) applies the server's formatter (rustfmt,
  clang-format, gofmt, and so on).

These are also in the Code menu, and the main ones in the text's
right-click menu.

Servers indiEdit finds by itself, on `PATH` or in `~/.cargo/bin`,
`~/go/bin`, `~/.local/bin`, and similar folders:

| Language | Server | Install with |
|----------|--------|--------------|
| Rust | rust-analyzer | `rustup component add rust-analyzer` |
| C, C++, Objective-C | clangd | `sudo apt install clangd` |
| Python | pyright, basedpyright, pylsp, or jedi-language-server | `pipx install pyright` |
| Go | gopls | `go install golang.org/x/tools/gopls@latest` |
| JavaScript, TypeScript | typescript-language-server | `npm install -g typescript-language-server typescript` |

Others are recognised too, among them Java (jdtls), C# (OmniSharp), Ruby
(ruby-lsp, solargraph), PHP (intelephense), shell (bash-language-server),
Lua, Zig, Haskell, OCaml, Elixir, Kotlin, Dart, Swift, YAML, JSON, HTML,
CSS, TOML, LaTeX, and Markdown. When a document's language has no server
installed, the status bar says what to install.

To use a different server for a language, or none, use Code ▸ Configure
Language Servers, which opens `~/.config/indiedit/language_servers.toml`:

```toml
# Use pylsp for Python instead of pyright.
[python3]
command = ["pylsp"]

# No language server for C++.
[cpp]
enabled = false

# A server for a language indiEdit does not know.
[brainfuck]
command = ["bf-lsp", "--stdio"]
```

Languages are named as indiEdit names them (`rust`, `c`, `cpp`, `python3`,
`go`, `js`, `typescript`, and so on). Code ▸ Restart Language Server applies
the change. Language servers can be turned off altogether in Preferences.

### Projects

- **Projects**: Project ▸ New Project makes a project of a folder: its name,
  files and folders to leave out (`target`, `node_modules`, `*.min.js`,
  `docs/api`), and its build and run commands, kept in a
  `.indiedit-project` file in the folder that can be committed and shared.
  Opening the project (Project ▸ Open Project, Open Recent Project, or simply
  opening the file) shows its folder in the sidebar, puts the title in the
  window, and brings back the documents that were open in it, cursors and
  all; the documents open before are put away (after asking about unsaved
  changes) and come back on Close Project. A project open at quitting opens
  again next time.
- Within a project, Find in Files and Go to File leave out what it leaves
  out, and Build and Run use its commands, for its documents (Build ▸
  Configure Build Commands sets them for the project). Project ▸ Project
  Settings changes any of it.
- **Go to File** (Ctrl+E): open a file in the project, or the sidebar's
  folder, by typing a few letters of its name or path (`mwin` for
  `main_window.rs`, `ui/tabs` for `src/ui/tabs.rs`). Recent files come first
  before anything is typed. In a Git checkout it lists what Git knows of,
  leaving out what Git ignores.

### Search and Compare

- **Live Highlighting**: every match highlights as you type, with a match count
- **Search History**: recall previous searches with the Up and Down arrows in
  the find field
- **Find in Files**: searches the folder open in the sidebar (or, with none
  open, the current document's folder), skipping hidden files such as `.git`.
  Double-click a result, or select it and press Enter, to open the file at that
  line. The results window stays open while you work through them. The search
  runs in the background, so the editor stays responsive and results appear as
  they are found; Stop ends a search early. A search stops at 10,000 matches,
  past which the list is more useful narrowed down.
- **Replace in Files**: after a search, Replace All replaces the matches it
  found. Open documents are changed in the editor, as one step that Undo
  reverses; other files are changed on disk, keeping their encoding and line
  endings. A confirmation says which changes cannot be undone, and a file that
  could not be written back exactly (mixed line endings, say) is left alone and
  listed. In a regular-expression search the replacement can use groups
  (`$1`, `${name}`).
- **Find Differences**: compare the current document against another file and
  open the result as a syntax-highlighted unified diff

### Build and Run

- **Build** (Ctrl+Shift+B) saves the open documents and runs the project's
  build in the Build tab of the bottom panel, in the background. Errors and
  warnings are recognised in the formats of GCC, Clang, Go, javac, make,
  rustc, TypeScript, and Python; click one, or press F8 and Shift+F8, to open
  the file at that line and column. When the build ends, problems are marked
  in the gutter of each document they concern, with the message as a tooltip.
  Stop (Shift+F5) ends the build and everything it started.
- **Run** (F5) runs the program in the Run tab, a terminal, so programs that
  read input work.
- **Commands** come from the project: the nearest folder above the document
  with a `Cargo.toml`, `go.mod`, `package.json`, `meson.build`,
  `CMakeLists.txt`, or `Makefile`. A lone source file gets commands for its
  language (C, C++, Rust, Go, Python, Java, JavaScript, shell, and more).
  Build ▸ Configure Build Commands sets a project's own commands, where `%f`
  is the current file, `%d` its folder, `%e` the file without its extension,
  `%n` its name, and `%p` the project folder. Commands run with `/bin/sh`,
  and indiEdit quotes the names itself, so leave placeholders unquoted:
  inside your own quotes, a name with characters other than letters,
  digits, spaces and `_-./+=:,@` is refused rather than risk it being read
  as part of the command. A name starting with punctuation is written
  `./-name`, so no program takes it for an option.

### Debugging

- **Debug** ▸ Start Debugging (F6) builds the project, and if the build
  succeeds runs the program under its debugger: GDB for programs built from
  C, C++, Rust and the like (GDB 14 or later, which speaks the Debug Adapter
  Protocol itself; lldb-dap is used if GDB is too old), debugpy for Python,
  and Delve for Go.
- **Breakpoints**: Shift+click in the gutter, or Ctrl+F9 on the line (a
  plain click there is still a bookmark). They follow their lines as you
  edit, can be added and removed while the program runs, and are kept for
  files that are closed.
- When the program stops, at a breakpoint or a step, its line is marked and
  shown, and the Debug tab of the bottom panel shows where it is: the call
  stack (choose a call to go to it and see its variables), the variables,
  opened out as deep as you like, and the program's output, with a line to
  evaluate expressions (or give the debugger commands, such as GDB's
  `print`). Continue (F6), Step Over (F10), Step Into (F11), Step Out
  (Shift+F11), Pause, and Stop (Shift+F6) are in the menu and the tab.
- **Debug Settings** say what to run: the program (guessed from the project:
  Cargo's debug build, the program the Run command starts, the Python file,
  the Go package), its arguments, the folder it runs in, whether to build
  first, and whether to stop at the start. They are kept for each project.

### App Boxes

With Podman and Distrobox installed, a project's tools can run in one of
your [Distrobox](https://distrobox.it) containers ("boxes"): its builds, the
program Run starts, terminals, language servers, debuggers, scripts and
filters. The compilers and tools installed in the box are then the ones
used, and this computer needs none of them. indiEdit itself, your documents
and Git stay where they are. Without Podman and Distrobox, nothing here
shows and everything runs as before.

- **Tools** in the status bar says where the current project's tools run
  ("Tools: This Computer"). Click it to choose a box. The choice is yours,
  not the project's: it is kept in your configuration folder, for the
  project's folder and the folders inside it, and no file in a project can
  make it. Two projects open at once can use two boxes.
- **Starting a box**: opening a file never starts one; its language server
  waits, and the status bar says so. The first build, program, debugging
  session, script or terminal does, or the Start button in the Tools list.
  The first start of a new box can take a few minutes, as Distrobox sets it
  up. indiEdit doesn't make boxes: `distrobox create --name my-box` does.
- **The Build panel, the terminal tabs** and the debugger say which box they
  use. Stop ends a build in the box and everything it started, and so does
  closing the window.
- **Terminals** open in the box with your shell there, in the project's
  folder.
- **Something missing?** The status bar says when the box has no language
  server for a document ("No language server in my-box"). Click that to open
  a terminal in the box and install one, then use Code ▸ Restart Language
  Server. A missing debugger offers the same. Nothing is installed by
  itself.
- **If the box can't be used** (it was removed or won't start, or Podman is
  missing), nothing runs until you say where: Try Again, or Run on This
  Computer, for this once. A box that was made again under the same name is
  used only after you agree.

The project has to be in your home folder, which boxes share with this
computer (or in another folder the box was made with). Documents opened from
a server (SFTP) use this computer's tools. Go to Definition stays in the
project: a definition in the box's own system headers is named in the
status bar, not opened. A box isn't a sandbox: what runs in it can read and
change your home folder, so the same checks apply as without one (see
[docs/SECURITY.md](docs/SECURITY.md)).

### Spelling

Misspelled words are underlined, with a bold red wavy line, as you type: everywhere in prose (plain
text, Markdown, LaTeX...), but in code only in comments and strings, and
never in code spans, web addresses, file names, or names like
`snake_case`, `camelCase`, and `ALLCAPS`. The word you are typing is left
alone until you move on (a word you click into stays underlined).
Right-click one for a menu of spellings to choose from (the likeliest first:
Enter takes it), to
add it to your dictionary (kept in `~/.config/indiedit/dictionary.txt`), or
to ignore it until indiEdit quits.

Document ▸ Check Spelling (Shift+F7) turns it off for a document, and
Preferences for all of them. Document ▸ Spelling Language chooses the
dictionary; by default it is your own language's. indiEdit uses the Hunspell
dictionaries LibreOffice and Firefox use: if none is installed, install one
for your language, such as `hunspell-en-us` or `hunspell-en-gb`.

### Git

In a Git checkout (indiEdit runs the `git` program):

- **Change bars** in the gutter mark lines added (green) or changed (blue)
  since the last commit, and a red notch where lines were removed. They
  follow your typing. Git ▸ Next Change and Previous Change go through them;
  Revert Change puts the change at the cursor back as it was committed, as
  one step that Undo reverses. They can be turned off in Preferences.
- **Compare with Last Commit** opens the document's changes as a diff.
- **Show Blame** adds a column saying who last changed each line, in which
  commit, and when (lines you have changed say "Not committed yet"). Hover
  over it for the commit's message; click it to see the whole commit.
- **The sidebar** colours changed files, and marks them M (modified),
  A (added), U (untracked), or ! (conflicted); ignored files are dimmed, and
  folders holding changes are coloured too.
- **The status bar** shows the current branch.

All of this updates when you save, and when you come back to indiEdit from
another program (after committing or switching branch in a terminal, say).

### Scripts, Plugins and the Command Palette

- **Command Palette** (Ctrl+Shift+P): every command in the menus, the
  scripts and plugins included, found by typing a few letters of its name
  (`tog com` for Toggle Comment), with its shortcut shown.
- **Apply Filter** (Tools menu): run any shell command on the selection (or
  the whole document), and put what it prints in its place: `sort -u`,
  `column -t`, `jq .`, `fmt -w 72`. Recent commands are offered again, and
  Undo takes the change back.
- **Scripts**: any executable file in the `scripts` folder of the
  configuration folder (`~/.config/indiedit/scripts`; Tools ▸ Open Scripts
  Folder opens it in your file manager, making it the first time with an
  example script) is a command in Tools ▸ Scripts and the palette, written
  in any language. It is given the selection (or the
  document) on its input, and what it prints goes where it says. Comments
  near its top say so:

  ```sh
  #!/bin/sh
  # indiedit-name: Sort Lines
  # indiedit-input: selection     (selection, document, or none)
  # indiedit-output: replace      (replace, document, insert, new, notice,
  #                                panel, clipboard, or nothing)
  # indiedit-shortcut: <Control><Alt>o
  # indiedit-languages: python, sh
  # indiedit-on: save             (run after the document is saved)
  sort
  ```

  Scripts run in the document's folder, with `INDIEDIT_FILE`,
  `INDIEDIT_FILE_NAME`, `INDIEDIT_FILE_DIR`, `INDIEDIT_LANGUAGE`,
  `INDIEDIT_LINE`, `INDIEDIT_COLUMN`, `INDIEDIT_WORD`, `INDIEDIT_SELECTION`
  and `INDIEDIT_PROJECT` in their environment, in the background, so the
  editor stays responsive. A script that fails changes nothing; what it
  said is shown in the Output tab. Scripts run on saving (linters, uploads,
  notifications) report in the status bar or the Output tab rather than
  change the document. Python started with `-m`, `-c` or on standard
  input (as in `python3 -m json.tool`) is given `PYTHONSAFEPATH=1`, so it
  does not import modules from the document's folder, which may be someone
  else's (Python 3.11 or later; older versions ignore it).
- **Plugins**: a folder in `~/.config/indiedit/plugins` (Tools ▸ Open
  Plugins Folder opens it, with a README the first time) with a
  `plugin.toml` naming its commands, so a set of them can be shared, or
  cloned with Git, as one:

  ```toml
  name = "JSON"
  [[command]]
  name = "Format JSON"
  run = "python3 -m json.tool --indent 2"
  output = "replace"
  languages = ["json"]
  shortcut = "<Control><Alt>j"
  ```

  Programs named by a path are run from the plugin's folder. Scripts and
  plugins are read again as soon as their folders change. A shortcut that
  another command already has is not given; Preferences ▸ Shortcuts can
  still give it, or any other, to a script or plugin command.

### Web Authoring

- **Live Preview**: a side pane that renders Markdown and HTML as you type,
  in the colours of the editor's colour scheme. Markdown is read as
  CommonMark (by pulldown-cmark), with GitHub's tables, strikethrough and
  task lists, and footnotes; its links can be clicked
- **Copy as Rich Text** (Edit menu, Ctrl+Shift+C): copies the selection, or
  the whole document, rendered as HTML, so pasting into a word processor,
  mail or a web editor (WordPress, Google Docs...) keeps its headings,
  emphasis, links, quotes and lists; what takes only plain text gets the
  Markdown as written
- **Markup Menu**: wrap the selection in common HTML tags (bold, italic, code,
  anchor, paragraph, headings, lists, blockquote, preformatted), insert line
  breaks and horizontal rules, and close the current tag. In a Markdown
  document, Bold (Ctrl+B) and Italic (Ctrl+I) are Markdown's: each
  paragraph, list item, quote line and heading in the selection gets its
  own `**` or `*` (inside its `- `, `> ` or `## `), and pressing them again
  takes it off. Link (Ctrl+K) makes the selection a link's words,
  `[words]()`, with the cursor between the parentheses for the address
  (Tab then moves past the link); a selected address becomes
  `[](address)`, the cursor in the brackets for the words. With nothing
  selected it writes `[]()` to fill in, and in a link it takes the link off,
  leaving its words. Elsewhere it writes `<a href="">` around the selection
- **HTML Entities**: a filterable palette for inserting entities

## Requirements

### Build Dependencies

- Rust 1.88+
- Meson 1.0+
- GTK 4.14+
- GtkSourceView 5.10+
- VTE 0.74+ (GTK4 version)
- gettext (`msgfmt`, for translations)
- desktop-file-utils (`update-desktop-database`, for the desktop entry)

The last two are needed by `meson setup`, which configures the translations
and the desktop entry. They are not needed for a plain `cargo build`.

### Fedora

```bash
sudo dnf install gtk4-devel gtksourceview5-devel vte291-gtk4-devel meson cargo \
  gettext desktop-file-utils
```

### Ubuntu/Debian

```bash
sudo apt install libgtk-4-dev libgtksourceview-5-dev libvte-2.91-gtk4-dev meson cargo \
  gettext desktop-file-utils
```

For spell checking, a Hunspell dictionary for your language (most desktops
have one already): `sudo apt install hunspell-en-us`.

For remote files, GVfs with its backends (part of GNOME, Cinnamon and most
desktops already): `sudo apt install gvfs-backends`.

### Arch Linux

```bash
sudo pacman -S gtk4 gtksourceview5 vte4 meson rust gettext desktop-file-utils
```

## Building

```bash
meson setup build
meson compile -C build
```

If `meson compile` reports `Current directory is not a meson build directory`,
it means `meson setup` did not finish, so no build directory was produced. The
real error is in the output of `meson setup` itself; scroll back to the first
`ERROR:` line, which usually names a missing dependency. Start over with:

```bash
rm -rf build
meson setup build
```

For day-to-day development you can skip Meson and build with Cargo directly.
The binary has no runtime dependency on installed schemas or resources, so it
runs straight from the target directory:

```bash
cargo run
```

`Cargo.lock` is committed, and the Meson build (which the packages use)
runs `cargo build --locked`: a package is built from exactly the library
versions in it, or not at all. After adding, changing or updating a
dependency (`cargo update -p NAME`), run the tests and `cargo audit`,
regenerate the notices (`build-aux/third-party-notices.py`), and commit
`Cargo.lock` with the change.

## Running

```bash
./build/indiedit
```

Or after installation:

```bash
indiedit
```

Files named on the command line open in tabs; a folder opens in the sidebar,
and a `.indiedit-project` file opens that project:

```bash
indiedit notes.txt ~/code/app ~/code/site/site.indiedit-project
```

## Testing

```bash
cargo test --bin indiedit
```

The text transformations, symbol scanner, folding, diff engine, markup
renderer, file encoding and line-ending handling, on-disk change detection,
indentation detection, EditorConfig handling, Vim command parsing, Git
(line changes, blame and status parsing), spelling (which words are
checked, dictionaries), build
commands and error parsing, Replace in Files, and the language server
protocol (messages, positions, and results) are implemented as UI-free
modules under `src/editor/` and `src/lsp/` so they can be tested without a display. The suite also checks that every shortcut advertised in the
keyboard-shortcuts window is actually bound to an action, and that no
accelerator is bound twice.

One test (`ui::widget_tests`) builds the real widgets (the sidebar file tree,
the find-in-files results table, editor tabs) in a window and checks both what
they show and what they write to disk: unsaved changes being tracked and saved
to the right files, encodings and line endings surviving an edit and a save,
the response to files that other programs change, delete, and restore,
bookmarks, indentation and `.editorconfig` rules, printing to PDF, vi mode,
builds (output, links, Stop) and the Run tab, Replace in Files, and language
server support (run against a small fake server, `src/lsp/testdata/fake_server.py`,
when Python 3 is installed). It needs a
display: from a desktop session it runs as part of the normal command
above, and without one it skips. On a headless machine, run the suite under a
virtual display instead:

```bash
xvfb-run -a cargo test --bin indiedit
```

`INDIEDIT_CHECKS` runs some of that test's checks: a part of them (`2/4`),
to run all of them in several processes at once, or those with a word in
their name (`boxes`). App Boxes are tested with stand-ins for Podman and
Distrobox. To test them with a real box as well, name one of yours that has
`tcc`, `gcc`, `clangd` and `gdb` (and `python3` with debugpy, and Go with
Delve, to try those); it is used, not changed:

```bash
INDIEDIT_TEST_BOX=my-box INDIEDIT_CHECKS=real cargo test --bin indiedit widgets
```

## Installation

```bash
meson setup build --prefix=/usr
meson compile -C build
sudo meson install -C build
```

### Packages: .deb, .rpm and AppImage

`build-aux/package.sh` builds all three on your own machine, as
`tauri build` would: a `.deb` for Debian, Ubuntu and Linux Mint, an `.rpm`
for Fedora and openSUSE, and an AppImage that runs on most other
distributions without installing. Besides the build dependencies above, the
`.deb` needs `dpkg-dev` and the `.rpm` needs `rpm` (for `rpmbuild`); the
AppImage needs nothing more, as its tool, linuxdeploy, is downloaded the
first time (and checked against its checksum) into
`~/.cache/indiedit-packaging`.

```bash
sudo apt install dpkg-dev rpm      # on Debian, Ubuntu or Mint
build-aux/package.sh               # all three, into dist/
build-aux/package.sh deb           # or only the ones named
build-aux/package.sh --out ~/pkgs rpm appimage
```

It builds the commit checked out, so it first fetches the branch from GitHub
and, if there are newer commits, says so and asks whether to build anyway:
`git pull` first to build the newest. `--as-is` builds without asking (and
is needed to build an older commit when not run from a terminal);
`--no-fetch` skips the check, for building offline.

They are named for the version in `meson.build`, as in
`indiEdit_0.7.2_amd64.deb`, `indiEdit-0.7.2-1.x86_64.rpm` and
`indiEdit_0.7.2_amd64.AppImage`. Built from a commit other than the
version's tag, the version inside the `.deb` and `.rpm` also has the
commit's time and hash (`0.7.2+git202612080441.ce840f5`), so installing a
newer build upgrades an older one, though the file names are the same.

Then, on the machine they are for:

```bash
sudo apt install ./dist/indiEdit_VERSION_amd64.deb          # Debian, Ubuntu, Mint
sudo dnf install ./dist/indiEdit-VERSION-1.x86_64.rpm       # Fedora
chmod +x dist/indiEdit_VERSION_amd64.AppImage && dist/indiEdit_VERSION_amd64.AppImage
```

The `.deb` and `.rpm` name the libraries they need, so the package manager
fetches any that are missing; the `.deb` also recommends Git, the GVfs
backends (for remote files) and a spelling dictionary, and suggests GDB,
clangd, python3-pylsp and debugpy. Uninstall with `sudo apt remove indiedit`
or `sudo dnf remove indiedit`. The AppImage brings its libraries with it
(GTK, GtkSourceView, VTE and theirs), its languages and its icons, so it
needs nothing installed.

Each needs at least the system libraries of the machine that built it (the
AppImage, at least its C library), so build on the oldest system they are to
run on: built on LMDE 7 or Ubuntu 25.04, they will not run on Ubuntu 24.04.
Ubuntu 24.04, the oldest with GTK 4.14, makes packages that run on it and
everything newer. A container works for that, or a CI service such as
GitHub Actions, but neither is needed. `build-aux/build-deb.sh` still builds
the `.deb` alone.

### Releases

Pushing a version tag has GitHub build the three packages, on Ubuntu 24.04,
and publish them as that version's release, with a `SHA256SUMS` file and
the version's notes from `data/com.indomitusgroup.indiedit.metainfo.xml.in`
(`.github/workflows/release.yml`):

1. Set the version in `meson.build` and `Cargo.toml`, run
   `cargo update --workspace --offline` (so `Cargo.lock` names it too; the
   locked build refuses otherwise), and add a `<release>` with its notes to
   the metainfo file.
2. Commit and push, then tag that commit and push the tag:

   ```bash
   git tag v0.7.2
   git push origin v0.7.2
   ```

3. Put the release's files in `downloads.indomitusgroup.com/indiedit/`: the
   three packages first, then `latest.json`, which is what tells everyone's
   indiEdit the new version is out (see [Updates](#updates)).

The build takes five minutes or so; follow it in the repository's Actions
tab. A tag that isn't the version in `meson.build` stops it before anything
is built. Running the Release workflow by hand (Actions ▸ Release ▸ Run
workflow) builds the packages without publishing anything: they are kept
with the run, under Artifacts, for two weeks.

`build-aux/release-notes.py --latest-json VERSION` writes a version's
`latest.json` from its notes, if you build the packages yourself.

## Flatpak

indiEdit is also made as a Flatpak, for Indomitus Group's Flatpak
repository. On a system made of an image (Fedora Atomic, IndomitusOS), that
lets it be updated by itself, without a new image or a restart. This is on
trial: [docs/FLATPAK-TRIAL.md](docs/FLATPAK-TRIAL.md) says what to try.

To build and install it for yourself, or to update it after a `git pull`:

```bash
sudo apt install flatpak flatpak-builder      # or dnf
flatpak remote-add --user --if-not-exists flathub https://dl.flathub.org/repo/flathub.flatpakrepo
flatpak-builder --user --install --force-clean --install-deps-from=flathub \
    build-dir flatpak/com.indomitusgroup.indiedit.yml
flatpak run com.indomitusgroup.indiedit
```

The first time, it also downloads GNOME 51's runtime and what builds
programs for it.

GitHub builds it too, as one file for x86-64 computers
(`indiEdit-0.7.2.flatpak`):
for each version tag, when what it is made of changes, and by hand (Actions ▸
Flatpak ▸ Run workflow). It is kept with the run, under Artifacts, for two
weeks, and the run fails if indiEdit's tests of its window don't pass inside
it. Unpacked, `flatpak install --user indiEdit-0.7.2.flatpak` installs it, or
updates it; close indiEdit and open it again to have the new one.
`flatpak uninstall --user com.indomitusgroup.indiedit` removes it, and leaves
your settings.

What to know about it:

- **It isn't a sandbox.** It can read and write all your files and run any
  program on your computer, as an ordinary package can. An editor with a
  terminal needs that.
- **Your tools are your computer's**: compilers, Git, language servers,
  debuggers, scripts, your shell, and Podman and your boxes. Nothing has to
  be installed in the Flatpak. Stop and closing end them as usual.
- **Settings, projects, drafts and unsaved changes** are the same as an
  installed package's (in `~/.config/indiedit`), so you can go back and
  forth. If both are installed, the menu starts the Flatpak and `indiedit`
  in a terminal starts the package. Close one before trying the other:
  while one is open, starting either opens your file in that one.
- **Updates come from Flatpak**: your software center, or `flatpak update`.
  indiEdit doesn't look for them itself then.
- **Your theme** is looked for in `/usr/share/themes` and `~/.themes`, and
  your own color schemes and languages in `~/.local/share/gtksourceview-5`,
  as for a package.
- **System files** are your computer's too: a definition in a system header
  opens it as `/run/host/usr/include/...`, the name it has in a Flatpak.
- **In its terminal**, `tty` says "not a tty". What needs a terminal
  (`sudo`, `ssh`, `tmux`, Ctrl-Z) works.

It is built without the network, from sources with fixed checksums. After
changing dependencies (`Cargo.lock`), run
`build-aux/flatpak-cargo-sources.py`, or a test fails. How the parts outside
the Flatpak are reached is described in `src/execution/host.rs`.

### Publishing it

`flatpak/release-flatpak.sh` publishes it to Indomitus Group's repository, as
for the other applications: it checks the version, builds the Flatpak,
installs it here, opens it for you to try, and asks before publishing.
`--no-publish` stops before that. `--file` takes one GitHub built instead:

```bash
flatpak/release-flatpak.sh --file ~/Downloads/indiEdit-0.7.2.flatpak
```

People then get it, and its updates, with:

```bash
flatpak remote-add --if-not-exists indomitus https://downloads.indomitusgroup.com/flatpak/indomitus.flatpakrepo
flatpak install indomitus com.indomitusgroup.indiedit
```

## Keyboard Shortcuts

Every command in the menus can be given shortcuts of your choosing in
Preferences ▸ Shortcuts: find the command (by name, or by a shortcut it
has), click it, and press the new shortcut, which takes the place of those
it has (Backspace takes them away; Escape leaves them as they are). A
command can have several: its + button adds another, and clicking one of
its shortcuts takes that one away. If another command has that shortcut,
indiEdit says which and offers to reassign it. A plain letter needs Ctrl,
Alt or Super with it, so typing keeps working; function keys can be used
alone. Ctrl+Shift+U is no command's either: it is how you type a character
by its number (Ctrl+Shift+U, then 2014, then Space types an em dash), so
indiEdit leaves it to your input method. Each command's undo button, or Reset All Shortcuts, gives back the
usual ones. Changes apply at once and are kept in
`~/.config/indiedit/shortcuts.toml`; the menus (the text's right-click menu
too), Help ▸ Keyboard Shortcuts, tooltips and the command palette show the
shortcuts as they are now. A menu shows one shortcut per command: one you
gave it rather than its usual one. While vi mode is on, Vim keeps its Ctrl
keys whatever they are bound to.

The usual shortcuts are:

### File Operations
| Shortcut | Action |
|----------|--------|
| Ctrl+N | New file |
| Ctrl+O | Open file |
| Ctrl+L | Open location (a remote file) |
| Ctrl+S | Save |
| Ctrl+Shift+S | Save as |
| Ctrl+W | Close tab |
| Ctrl+Q | Quit |
| Ctrl+Shift+P | Command palette |

### Editing
| Shortcut | Action |
|----------|--------|
| Ctrl+Z | Undo |
| Ctrl+Shift+Z | Redo |
| Ctrl+X | Cut |
| Ctrl+C | Copy |
| Ctrl+V | Paste |
| Ctrl+A | Select all |
| Ctrl+D | Duplicate line |
| Ctrl+Shift+K | Delete line |
| Alt+Up | Move line up |
| Alt+Down | Move line down |
| Ctrl+/ | Toggle comment |
| Shift+F7 | Check spelling (on or off) |
| Ctrl+Shift+J | Insert snippet |
| Shift+Alt+Down / Up | Add a cursor below / above |
| Alt+J | Add a cursor at the next occurrence |
| Shift+Alt+J | Select all occurrences |
| Shift+Alt+I | Split the selection into lines (a cursor on each) |
| Escape | Back to one cursor |
| Ctrl+Alt+R | Record macro (again to stop) |
| Ctrl+Alt+K | Play macro |
| Tab / Shift+Tab | After a snippet's trigger: insert it; in a snippet: next / previous place |
| Tab / Shift+Tab | Indent / unindent selected lines |
| Ctrl+] | Indent lines |
| Ctrl+[ | Unindent lines |

### Search
| Shortcut | Action |
|----------|--------|
| Ctrl+F | Find |
| Ctrl+H | Find and replace |
| F3 | Find next (Enter in the search bar) |
| Shift+F3 | Find previous (Shift+Enter in the search bar) |
| Ctrl+Shift+F | Find in files |
| Ctrl+Shift+H | Replace in files |
| Ctrl+G | Go to line |
| Ctrl+E | Go to file |
| Ctrl+Shift+O | Go to symbol in this file |
| Ctrl+Shift+D | Find differences |

In the find field, Up and Down recall previous searches.

### Build
| Shortcut | Action |
|----------|--------|
| Ctrl+Shift+B | Build |
| F5 | Run |
| Shift+F5 | Stop |
| F8 | Next problem (the build's, or the language servers') |
| Shift+F8 | Previous problem |

### Debug
| Shortcut | Action |
|----------|--------|
| F6 | Start debugging, or continue |
| Shift+F6 | Stop debugging |
| F10 | Step over |
| F11 | Step into |
| Shift+F11 | Step out |
| Ctrl+F9 | Toggle breakpoint |
| Shift+click in the gutter | Toggle breakpoint |

### Code
| Shortcut | Action |
|----------|--------|
| Ctrl+Space | Show completions |
| Ctrl+Shift+Space | Show signature hints |
| Ctrl+. | Quick fix |
| Ctrl+Shift+M | Problems |
| Ctrl+T | Go to symbol in project |
| F12 or Ctrl+click | Go to definition |
| Shift+F12 | Find references |
| Alt+Left | Go back |
| Ctrl+Shift+R | Rename symbol |
| Ctrl+Shift+I | Format document |

### Bookmarks
| Shortcut | Action |
|----------|--------|
| Ctrl+F2 | Toggle bookmark |
| F2 | Next bookmark |
| Shift+F2 | Previous bookmark |

### Text
| Shortcut | Action |
|----------|--------|
| Ctrl+Shift+L | lowercase |
| Ctrl+Shift+T | Title Case |
| Ctrl+Alt+S | Sort lines |
| Ctrl+Alt+P | Process lines |
| Ctrl+Alt+C | Columns |
| Ctrl+Alt+T | Text factory |
| Ctrl+Alt+W | Trim trailing whitespace |
| Ctrl+Alt+Q | Hard wrap |

### Markup
| Shortcut | Action |
|----------|--------|
| Ctrl+B | Bold |
| Ctrl+I | Italic |
| Ctrl+K | Link |
| Ctrl+Shift+. | Close current tag |
| Ctrl+Shift+E | HTML entities |

### View
| Shortcut | Action |
|----------|--------|
| F9 | Show or hide the sidebar |
| F4 | Toggle terminal |
| F7 | Toggle preview |
| Ctrl+Alt+F | Focus mode (Escape leaves it) |
| Ctrl+Shift+C | Copy as rich text (HTML) |
| Ctrl+Alt+Right | Split horizontally |
| Ctrl+Alt+Down | Split vertically |
| Ctrl+Shift+[ | Fold current block |
| Ctrl+Shift+] | Unfold all |
| Ctrl++ | Zoom in |
| Ctrl+- | Zoom out |
| Ctrl+0 | Reset zoom |

### Tabs
| Shortcut | Action |
|----------|--------|
| Ctrl+Page Down | Next tab |
| Ctrl+Page Up | Previous tab |

In vi mode, Vim's own Ctrl keys (Ctrl+A, B, D, E, F, I, O, R, U, V, W, X, Y
and Ctrl+[) replace the shortcuts above that use the same keys.

## License

GPL-3.0-or-later: the GNU General Public License, version 3 or (at your
option) any later version. Its text is in [`COPYING`](COPYING).

indiEdit is built with open-source libraries under their own licenses
(MIT, Apache-2.0, MPL-2.0 and others). Their notices are in About ▸ License
and in `data/THIRD-PARTY-NOTICES.txt` (installed in
`/usr/share/doc/indiedit/`), written by `build-aux/third-party-notices.py`:
run it again after changing dependencies. The AppImage also carries the
copyright files of the system libraries it bundles, under
`usr/share/doc/`.

## Updates

A few seconds after it starts, once a day, indiEdit reads
`https://downloads.indomitusgroup.com/indiedit/latest.json`: a few lines
saying which version is the newest, where to get it and what's new, in the
form all of Indomitus Group's applications use:

```json
{
  "version": "0.7.2",
  "url": "https://www.indomitusgroup.com/indiedit#download",
  "notes": "What's new, in a sentence or two."
}
```

When there's a newer version, a strip under the menus says so, with its
notes, Download (its page, in your web browser), Skip This Version (not
offered by the daily check again, though a later one is) and × (not now).
Help ▸ Check for Updates looks straight away, and says so when you have the
newest or the check fails. Preferences ▸ Files ▸ Updates turns the daily
check off.

Nothing is downloaded or installed by itself; a `.deb` or `.rpm` is updated
by installing the new one, and a Flatpak by Flatpak (in one, indiEdit
doesn't look). Nothing about you or your documents is sent: the
request names only indiEdit and its version (`indiEdit/0.7.2`), and the
server sees what any web page sees, the computer's network address. The
certificate is checked against the system's own, and a proxy set in
`HTTPS_PROXY` is used. This and opening files on servers are the only times
indiEdit itself uses the network (programs you have it run, such as language
servers, scripts and builds, do as they do).

When the last check was, and a skipped version, are kept in
`~/.config/indiedit/update-check.json`. To try a `latest.json` out before
publishing it, point indiEdit at it:

```bash
INDIEDIT_UPDATE_URL=http://localhost:8000/latest.json indiedit
```

## Security

Opening a file or folder, from anywhere, doesn't run anything that came
with it: git is kept from running a repository's programs, language
servers that run project code wait until you trust the folder, and a
project file from elsewhere asks before its commands are used. Saves
that fail leave the file as it was. [docs/SECURITY.md](docs/SECURITY.md)
says what is protected and what isn't, and how to report a problem;
[docs/AUDIT-2026-12.md](docs/AUDIT-2026-12.md) is the audit behind it.

## Supporting indiEdit

indiEdit is free, with nothing held back. Help ▸ Support indiEdit opens a
page where you can give any amount by card, once or as often as you like;
[indiEdit's web page](https://indomitusgroup.com/indiedit#donate) also takes
PayPal.

## Author

[Indomitus Group](https://indomitusgroup.com/indiedit)
