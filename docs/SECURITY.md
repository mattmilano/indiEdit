# indiEdit security

indiEdit is a text editor, so it opens files and folders from anywhere: a
download, an archive, a stranger's repository, a server. This page says
what indiEdit does to keep such a folder from running code or damaging
files, where each guard is in the source, and what it does not protect
against. The audit that set most of this up is
[AUDIT-2026-12.md](AUDIT-2026-12.md).

## Reporting a problem

Please report a security problem privately, through the repository's
**Security ▸ Report a vulnerability** page on GitHub, rather than in a
public issue.

## What indiEdit assumes

- **Your own settings are yours.** Your configuration folder
  (`~/.config/indiedit`), your scripts and plugins, your language server
  settings and your `$PATH` are trusted. Anything they run, runs.
- **Opening is not running.** Opening a file or folder, from anywhere,
  must not run anything that came with it, and must not change files
  outside what you edit. Running code is something you ask for: Build,
  Run, Debug, a script, or trusting a folder for its language server.
- **Saving keeps your data.** A save that fails part way (a full disk, a
  quota, a crash) leaves the file as it was.
- **Nothing leaves the computer unasked,** except the once-a-day update
  check, which can be turned off.

## Threats and what stops them

| A folder or file you open could... | What stops it |
|---|---|
| Make git run its programs (`core.fsmonitor`, filters, textconv, `gpg.program`, a fetch through `core.sshCommand` or `ext::`, a bare repository) | Every git command runs with overrides that outrank the repository's settings, and each filter it names switched off. |
| Make its language server run its code (rust-analyzer running `build.rs`, Gradle, MSBuild...) | Servers that can run project code start only in folders you trust. |
| Ship a project file whose Build command runs something | A project file indiEdit didn't write asks first, showing its commands. |
| Name a file `$(rm -rf ~).md`, or `-rf`, to break into a Build or Run command | Names are quoted for `/bin/sh` wherever they sit; names that can't be placed safely are refused. |
| Put a `json.py` beside your document for a `python3 -m json.tool` plugin | Python run with `-m`, `-c` or standard input gets `PYTHONSAFEPATH=1`. |
| Have its language server rewrite files elsewhere (`~/.bashrc`), or empty them | Server edits are confined to the server's folder and can't empty a file. |
| Hold an executable named `clangd`, found through a `.` in `$PATH` | Only absolute `$PATH` folders are searched for servers. |
| Link from its Markdown to `smb:`, a `.desktop` file or a custom scheme | Preview links open only web pages and files (as text). |
| Have a server ask indiEdit to show any URI | Only web pages and files are shown. |
| Freeze the editor (deep nesting, megabyte lines) | The preview draws 8 levels at most; very long lines aren't spell-checked. |
| Hide HTML or `javascript:` links in a rich-text copy | Copied HTML holds only what the preview shows. |
| Hide or rewrite the command shown in the Run tab with escape codes | Control characters are shown, not obeyed. |
| Choose the box its tools run in, or have them run on this computer instead | The choice is kept in your configuration folder; nothing in a project is read for it, and nothing falls back to this computer by itself. |
| Have a file name run as a command when it is passed to a box | Names and commands are arguments, never part of a shell's text; `distrobox enter`, which evaluates its arguments here, is never given any. |

| Something else could... | What stops it |
|---|---|
| A failed save could leave half a file, or none | Saves replace the file in one step, or back it up first when GIO writes in place. |
| A crash or full disk could empty your settings | indiEdit's own files are written the same way as documents. |
| Auto-save could resurrect a deleted file, or overwrite another program's change | Auto-save skips files deleted, moved or changed on disk. |
| A restored crash draft could silently undo another program's change | A draft records the file it was made against; a changed file is flagged. |
| Changes saved for a server that was unreachable could be lost | Unsent changes are kept, and offered to send on the next open. |
| Other users on the computer could read cached copies of remote files | Copies are 0600 in 0700 folders. |
| A password in an address could be written to disk or shown | Passwords are stripped from everything indiEdit records or shows. |
| A save could replace a newer version on a server that keeps no version tag | What the server has is compared with what it last had; if unknown, you're asked. |
| The update check could be redirected to plain HTTP | HTTPS on every hop; at most three redirects. |
| A release build's dependencies could steal a write token | The build job can only read; publishing is a separate job that runs nothing from the build. |

## The controls

Each control has a test that fails if the control is removed (see
[AUDIT-2026-12.md](AUDIT-2026-12.md) for the measurements).

### Git

- `src/editor/git.rs`, `HARDENING` and `git()`: every git command runs
  with `-c core.fsmonitor=false`, `safe.bareRepository=explicit`,
  `protocol.allow=never` and each `protocol.<name>.allow=never`,
  `log.showSignature=false`, `core.hooksPath=/dev/null`, `diff.external=`,
  and `GIT_NO_LAZY_FETCH=1`. Command-line settings outrank the
  repository's and reach every git it starts.
- `filter_drivers()`: the filters a repository names are read from its
  configuration (which runs nothing), and each is switched off
  (`clean=`, `smudge=`, `process=`, `required=false`).
- `blame` and `show` take `--no-textconv` (and `--no-ext-diff`,
  `--no-show-signature`); `status` takes `--ignore-submodules=all`.
- Test: `repositories_cannot_make_git_run_their_programs` builds ten
  hostile repositories and runs every git function on each.

### Saving

- `src/editor/safe_write.rs`, `write()`: data goes through GIO's replace
  stream; on any error the stream is closed cancelled, so GIO deletes
  its temporary file instead of renaming it over the original. Links are
  followed first (`follow_links()`). Where GIO would write in place
  (`written_in_place()`: hard links, another user's file, a folder you
  can't write to), the file is first copied to a private backup in
  `~/.cache/indiedit/save-backups` and put back if the write fails.
- `src/config/mod.rs`, `write_file()`: indiEdit's own files (settings,
  session, shortcuts, projects and their approvals, trusted folders,
  macros, snippets, debug settings...) go through the same path.
- `src/ui/tabs.rs`, `auto_save()`: skips files changed, deleted or moved
  on disk, and says in the document's banner when a save fails.
- `src/editor/view.rs`, `restore_draft()`: a draft whose file changed
  since is restored with the "changed on disk" banner, not silently.
- Tests run the failing writes in a child process whose files can't grow
  past a limit, as a full disk stops them.

### Language servers

- `src/lsp/servers.rs`, `READS_WITHOUT_RUNNING` and
  `runs_project_code()`: only servers that read code without running it
  start in any folder: clangd, pyright, basedpyright, bash, PHP
  (intelephense), HTML, CSS, JSON, YAML, TOML (taplo), LaTeX (texlab),
  Markdown (marksman), CMake and Dockerfile, by indiEdit's own commands
  for them. Any other server, and any command you configure (even one
  naming a program on that list), starts only in a folder you trust.
- `src/config/trust.rs`: trusted folders, by their real path, in
  `trusted-folders.json`; a trusted folder covers the folders inside it.
  Preferences ▸ Files ▸ Trusted Folders lists them, each with Forget.
- `src/lsp/manager.rs`, `attach()`: the trust check and the Trust Folder
  / Not Now banner. `forget_folder()`: Forget stops the servers the folder
  allowed, and their documents wait for trust again. `show_document()`:
  only web pages and files.
- `src/lsp/actions.rs`, `WorkspaceChanges::from_edit()` and `inside()`:
  a server's edits and new files must be inside its own folder once
  links and `..` are followed; a server can't empty an existing file,
  and new files are made without following a link of the same name.
- `src/lsp/servers.rs`, `search_path_from()`: only absolute `$PATH`
  folders are searched.

### Project files, Build and Run

- `src/config/project.rs`, `needs_approval()` and `approve()`, and
  `src/ui/main_window.rs`, `ask_about_project()`: a project file indiEdit
  didn't write, naming commands or a folder other than its own, asks
  first (Cancel, Open Without Its Commands, Use Its Commands). Approval
  is kept in `approved-projects.json` with a fingerprint of the folder
  and commands, so a changed file asks again.
- `src/editor/build.rs`, `expand()`, `place()` and `ShellReader`: a
  command is read as `/bin/sh` reads it. Outside quotes, a name is
  quoted; inside the command's own quotes or a comment, only names of
  letters, digits, spaces and `_-./+=:,@` are written, as they are, and
  others are refused. Commands that read their words again or in ways
  the reader doesn't follow (`eval`, backquotes, `${...}`,
  here-documents, `$'...'`, arithmetic, `case`) take only those names.
  `as_argument()` writes a name starting with punctuation as `./-name`.
- `src/ui/terminal.rs`: Run uses `/bin/sh -c`, as Build does, and
  `visible()` shows control characters in the echoed command.

### Scripts and plugins

- `src/scripts/run.rs`, `python_without_script()`: Python run with `-m`,
  `-c` or on standard input gets `PYTHONSAFEPATH=1`, so it doesn't import
  from the document's folder. A script file keeps its own folder.

### App Boxes

A box (a Distrobox container) is where a project's tools can come from. **It
is not a security barrier.** It has your home folder, your user's rights in
it, and your session (its display, sound and message bus), and Distrobox
gives it many of the computer's devices. Code that runs in a box can do to
your files what it could do outside. So nothing is allowed in a box that
isn't allowed on this computer: folder trust, project approvals, quoting and
the rest above apply to both, and are checked before anything is started in
either.

- `src/execution/`: the only place that starts or stops a project's
  programs, told where with each call. `boxes.rs`, `START` and `OWN_GROUP`:
  the lines that start one in a box are fixed text; the folder, the program
  and its arguments are passed to them as arguments.
- `boxes.rs`, `start_box()`: `distrobox enter` ends in an `eval` on this
  computer (a file named `$(touch PWNED)` ran `touch` here when it was
  measured), so it only ever gets a box's ID and the word `true`. It can't
  be made to create a box: the box is seen to exist first, and
  `DBX_NON_INTERACTIVE` is taken out of its environment.
- `boxes.rs`, `command()`: programs run as you, not as the container's root,
  which `podman exec` would use by itself. Variables are passed by name, so
  that their values aren't in the process list, and those that describe this
  computer (`PATH`, `LD_LIBRARY_PATH`, `GTK_*`...) aren't passed.
- `boxes.rs`, `get_ready()`: a box is known by its ID. Another one with the
  same name is used only once you agree.
- `src/config/tools.rs`: the choice, by the project folder's real path, in
  `project-tools.json` in the configuration folder.
- `src/ui/window_boxes.rs`, `when_ready()`: when a box can't be used, you
  are asked; running on this computer instead is a button, for that once.
- Programs are stopped from inside the box, by the process group each writes
  down in `$XDG_RUNTIME_DIR/indiedit` (0700, files 0600). Delve's socket is
  there too.
- `src/lsp/actions.rs`, `those_here()`, and `src/lsp/manager.rs`,
  `notification()`: a file only the box has (`/usr/include/...`) is never
  taken for this computer's file of that name.

### Markdown

- `src/editor/markup.rs`, `link_target()`, and `src/ui/main_window.rs`,
  `open_preview_link()`: a preview link opens in the browser only if it
  is http, https or mailto; a file opens in a tab, as text; anything else
  is refused. Each link's tooltip shows where it really leads.
- `MOST_NESTING_SHOWN`: the preview draws at most 8 levels of nesting.
- `markdown_to_html()` and `safe_address()`: Copy as Rich Text copies raw
  HTML as text and keeps only web, mail and relative addresses.

### Spelling

- `src/editor/spelling.rs`, `LONGEST_WORD`: runs of more than 60 letters
  aren't words to check.
- `src/editor/spell_view.rs`, `LONGEST_CHECKED_LINE`: lines longer than
  20,000 characters aren't spell-checked, and underlines are measured
  only where they show.

### Remote files

- `src/editor/remote.rs`, `write_copy()`: copies are 0600 in 0700
  folders, written beside the old copy and renamed over it.
  `record_synced()` and `offer_unsent()`: `synced.json` records what the
  server last had, so a copy with unsent changes is kept and offered,
  never fetched over. `send()` records exactly what it sent, and
  `send_and_report()` sends one save of a document at a time. With no
  version tag from the server, `send()` compares what the server has now
  with what it last had before replacing it, and asks when it can't tell.
  `without_password()`, `shown()` and `cache_path()`: no password is
  stored or shown, and a server named `.` or `..` is refused.

### Update check

- `src/updates.rs`, `fetch()`: HTTPS only on every hop, at most three
  redirects, 64 KiB and 20 seconds at most, certificates checked by the
  system's verifier (rustls with ring). Plain HTTP only to this computer
  (for testing), from where redirects aren't followed.

### Releases

- `.github/workflows/release.yml`: the build job has `contents: read`,
  checks out with `persist-credentials: false`, and fails if a token is
  in `.git/config` anyway. The publish job, the only one that can write,
  runs nothing from the build: it downloads the packages and hands them
  to GitHub. Run by hand, it does everything but publish. Its actions are
  pinned to the commits of the versions named beside them.
- `Cargo.lock` is committed, and `meson.build` builds with
  `cargo build --locked`: packages are built from exactly the library
  versions that were tested and audited, or not at all.

## Known limitations

- **Your own commands are yours.** A Build or Run command, plugin or
  filter that hands a file name to another shell (`ssh host cat %f`,
  `sh -c "..."` with `%f` outside quotes) has the name read twice;
  indiEdit quotes for one shell. Apply Filter runs what you type.
- **Trusting a folder trusts everything in it,** including folders added
  to it later.
- **The "reads without running" list is a judgement.** clangd and pyright
  were measured not to run project code; the others are on the list by
  their documentation and design, not by measurement. A future version
  of one could change that.
- **A box isn't a sandbox** (see App Boxes above). Choosing one is choosing
  where tools come from, not containing them.
- **If indiEdit crashes or is killed,** what it was running in a box goes on
  until it ends by itself or the box is stopped (`distrobox stop`). Closing
  the window or quitting stops it.
- **What boxes were tested with:** Podman 4.9 and Distrobox 1.7, rootless.
  Boxes made with `distrobox create --root` belong to another Podman and
  aren't listed.
- **Debugging runs the program.** Debug ▸ Start Debugging runs the
  project's program and its debugger in the project's folder, as asked.
- **`PYTHONSAFEPATH` needs Python 3.11 or later;** older Pythons ignore
  it.
- **Extended attributes and ACLs** are not kept when GIO replaces a file
  through a temporary file.
- **Two of the save rules are untested:** "another user's file" and "a
  folder you can't write to" take the same backup path as hard links
  (which is tested), but the tests run as root, which can write anywhere.
- **Sending a remote file** checks the server's version (its tag, or with
  none, its content) and then writes; a change on the server in that
  moment is not caught.
- **The Run tab's `/bin/sh` test** proves it only where `$SHELL` is not
  `/bin/sh` itself (it is bash on the test machine).
- **Very large files** (hundreds of megabytes) are loaded whole; GTK's
  layout of an enormous single line takes seconds.
- **The Flatpak** (`flatpak/`, on trial, not a release) isn't a sandbox:
  it has all the user's files (`--filesystem=host`) and may run any program
  outside (`--talk-name=org.freedesktop.Flatpak`), which an editor with a
  terminal needs. What applies to the package applies to it. Programs
  outside are started and stopped by the same code as in a box; the
  variables given to them are passed in memory, not among the arguments
  other users can see. It is built without the network, from commits and
  checksums written in the manifest. `flatpak/release-flatpak.sh` publishes
  it, from the maintainer's own computer: GitHub builds and tests it, but
  holds nothing that could publish it.
- **Dependencies** are only as current as `Cargo.lock`, which changes
  only when updated on purpose. `cargo audit` on 2026-12-14: no
  vulnerabilities and nothing yanked; `chrono` is unmaintained
  (RUSTSEC-2026-0543, used for dates in blame and snippets). The pinned
  release actions are updated by hand too.
- **No outside review and no fuzzing.** The audit was done by reading
  the code and measuring; nobody else has looked.
