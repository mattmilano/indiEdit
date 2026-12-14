# indiEdit 0.6.4 review handoff

Reviewed revision [`59d35c0`](https://github.com/mattmilano/indiEdit/tree/59d35c0585f5d3e3a76e3308d75fe16eb8831a23).
This is a snapshot of the review. The proposed changes and regression tests
below are open work.

**Start with the three operations that can write the wrong content or file.**
Fix remote save acknowledgements, split-pane command targeting and Replace
All before expanding the feature set. Also bound the memory used to draw Git
change bars. The current implementation used 246 MiB for a pair of files
under 30 KiB each.

## 1. Protect user edits

The review reproduced all five issues below with temporary files. Each
section gives an acceptance check to add to the existing test suite.

### High priority — remote saves can lose a newer revision

[Upload and acknowledgement](../src/editor/remote.rs#L425-L443) ·
[Reopen and recovery](../src/editor/remote.rs#L305-L326)

A successful upload records a hash of the cache file read **after** the
upload finishes. A newer local save can change that file while the upload is
in progress. In the review, the server received A, the cache held B, and
reopening the document replaced B with A.

- [x] Record the hash of the bytes submitted to GIO. Serialize uploads for
  each document and associate every completion with its revision. (c00a1cd)
- [x] In [remote tests](../src/ui/remote_tests.rs), pause the first upload,
  save B locally, complete A and reopen before B reaches the server. Expect
  B to survive with an offer to send it. Repeat with a failed second upload.

### High priority — Save targets the primary pane

[Tab selection](../src/ui/tabs.rs#L810-L852) ·
[Tab removal](../src/ui/tabs.rs#L676-L703) ·
[Save command](../src/ui/main_window.rs#L2791-L2797)

With edits in both panes and keyboard focus verified in the right editor,
Save wrote the left file and left the right file unchanged. The current
editor and path both come from the primary notebook. Closing a secondary tab
can also drop its tracking information while leaving the page visible.

- [x] Track the last focused editor across both notebooks, including when a
  menu takes focus. Use `notebook_of()` when removing or selecting a page. (2868251)
- [x] In [widget tests](../src/ui/widget_tests.rs), verify Save, Close, Undo
  and tab navigation from each pane. Check file contents, modified markers
  and tracked tabs. Include an empty primary pane.

### High priority — Replace All can use an obsolete filter

[Search completion](../src/ui/search.rs#L902-L946) ·
[Settings changes](../src/ui/search.rs#L1248-L1264)

Changing a filter clears completed results. An earlier search can still
finish and enable Replace All. In the review, changing the filter to
`*.rs` while a search was pending allowed replacement in a `.txt` file.
Closed files have no editor undo history.

- [x] Invalidate the running search whenever its query, options, filter or
  root changes. Check the search generation again before applying changes. (8465de8)
- [x] Delay worker completion, change the filter and deliver the old results.
  Verify Replace All stays disabled and the excluded file remains unchanged.

### Medium priority — remote drafts can be skipped on restart

[Draft restoration](../src/ui/main_window.rs#L2442-L2466) ·
[Asynchronous open](../src/ui/main_window.rs#L4847-L4867)

Startup looks for an editor immediately after requesting a remote open.
The editor arrives later. The review found the original text in a clean tab
while the unsaved draft remained on disk.

- [x] Apply the pending draft when its editor is ready. Offer a local recovery
  tab if the server is unavailable. Preserve the draft until save or discard. (04b3e0c)
- [x] Restart with a cached remote document and an unsaved draft. Check
  online, offline and changed-on-server cases with session restore on and off.

### Medium priority — search and replacement interpret text differently

[Search reader](../src/ui/search.rs#L587-L603) ·
[Replacement reader](../src/editor/replace.rs#L67-L83) ·
[Document decoder](../src/editor/codec.rs#L249-L286)

Find in Files reads UTF-8 directly. Replacement decodes and normalizes the
document. The following fixtures used `^old` with one occurrence per
matching line. The replacement engine was called separately on each fixture.
The UI only passes files that appeared in the search results to Replace All.

| Input | Lines shown by search | Matches recognized by replacement |
| --- | ---: | ---: |
| UTF-8 | 1 | 1 |
| UTF-16 with BOM | 0 | 1 |
| Windows-1252 | 0 | 1 |
| UTF-8 with BOM | 0 | 1 |
| CR-only line endings | 1 | 2 |

- [x] Share decoding and line splitting between the two paths. (accd880) Check that
  the preview and applied edits agree for all five fixtures. Keep the
  existing protection for files that cannot round-trip exactly.

## 2. Security and privacy

Follow the [security reporting guidance](SECURITY.md) for private reports.
Only the first row was reproduced in a focused test. The remaining rows
are recommendations from source inspection.

Done: folder trust (ab352ce), remote addresses and remote conflict
detection (1e1c43f), server selection (ecf0cab). Release builds: `Cargo.lock` is tracked,
Meson builds with `--locked`, the release actions are pinned to commits,
and a clean locked release build was checked to fetch the locked versions.

| Area | Work and acceptance check |
| --- | --- |
| [Folder trust](../src/ui/preferences.rs#L750-L755) | A test language server continued receiving edits after Forget. Recheck trust for active clients, detach affected documents and stop clients that lose permission. Verify no further edits arrive until trust is granted again. |
| [Remote addresses](../src/ui/main_window.rs#L4857-L4889) | Use a sanitized display address in tab tooltips, notices and errors. Test with a dummy password and verify it never appears in the UI. |
| [Remote conflict detection](../src/editor/remote.rs#L425-L443) | Where a backend supplies no version tag, compare against the last synchronized content and request confirmation if the version cannot be established. Test concurrent changes on a backend without etags. |
| [Server selection](../src/lsp/servers.rs#L103-L130) | Distinguish built-in server definitions from custom commands when deciding whether to require folder trust. Test custom commands that share a built-in program name. |
| [Release builds](../meson.build#L38-L51) | Track `Cargo.lock`, use `--locked` for CI and releases, and pin release actions to reviewed commits. Verify a clean build uses the reviewed dependency versions. |

## 3. Keep the editor responsive

These measurements used isolated, optimized Rust routines on one Linux
machine. They exclude GTK rendering. Ranking and counting times are medians
of five runs. The diff result is one run with peak process memory.

| Routine | Input | Result |
| --- | --- | ---: |
| Git change bars | 2,000 lines per version, all changed, 28,889 bytes each | 587 ms, 246 MiB peak |
| Go to File, `mwin` | 10,000 synthetic paths | 15 ms |
| Go to File, `mwin` | 100,000 synthetic paths | 145 ms |
| Go to File, `main_window` | 100,000 synthetic paths | 236 ms |
| Word count | 10 MiB of English text | 26 ms |

### High priority — bound Git diff memory

[Myers diff](../src/editor/git.rs#L105-L140) copies its full working vector
at each edit distance. The edit limit still allows large allocations before
the fallback runs. [Change bars](../src/editor/git_view.rs#L163-L192)
compute the diff on the GTK thread.

- [x] Set a memory budget before allocating history. Use a linear-space
  algorithm or fall back to a coarse diff when the budget would be exceeded.
  Run the comparison off the GTK thread and discard stale results. (6756752)
- [x] Repeat the benchmark with lines `let a0 = 1;` through `let a1999 = 1;`,
  replacing each value with `2` in the second version. Record elapsed time
  and peak memory. Also test identical files and a single changed line.

### Other performance work

- [ ] **[Go to File](../src/ui/go_to_file.rs#L133-L139)** — Cache normalized
  paths, rank on a worker and select the best 200 candidates before sorting.
  Test rapid typing at 100,000 paths and show only the latest query.
- [ ] **[Draft writes](../src/editor/drafts.rs#L75-L86)** — Move JSON
  serialization and disk synchronization off the GTK thread. Make sure a
  queued write cannot recreate a draft after save or discard.
- [ ] **[Word count](../src/ui/statusbar.rs#L147-L177) and
  [preview](../src/ui/main_window.rs#L6240-L6253)** — Update counts for
  changed lines and check the edit counter before copying preview text.
  Verify an idle preview does no repeated full-buffer reads.
- [ ] **[Language servers](../src/lsp/manager.rs#L608-L626)** — Use incremental
  updates when supported. Keep full synchronization for servers that need it.
- [ ] **[Find in Files](../src/ui/search.rs#L568-L612)** — Bound result
  excerpts and stream large files with encoding-aware decoding. Check
  cancellation during a large read.

## 4. Feature backlog

These are proposals for prioritization, with no release dates assigned.

1. **Finish session restoration.** The [session model](../src/config/session.rs#L7-L31)
   already represents splits and scrolling. [Saving](../src/ui/main_window.rs#L2541-L2556)
   writes zero for scroll position and omits the split layout. Restore pane
   orientation, divider position, active tab and scroll position on restart.
2. **Make bulk edits reviewable.** Add a per-file diff with selectable
   replacements and local history for recovering previous versions. Define
   retention, disk limits and privacy controls before storing extra copies.
3. **Add a large-file mode.** Let users defer expensive background features
   while retaining editing, search and crash recovery.
4. **Consider later additions.** Persistent undo, visual diff and merge,
   per-project preferences, a remote connection and pending-upload view,
   and writing goals were suggested during review.

## 5. Verification and test coverage

Run the [documented suite](../README.md#testing) with the GTK development
libraries installed. On a headless machine, use a virtual display so the
widget checks run.

```sh
xvfb-run -a cargo test --bin indiedit
```

The final review run on Debian 13 with GTK 4.18.6 reported **265 passed and
1 failed**. The [failed-save test](../src/editor/safe_write.rs#L242-L254)
confirmed the original bytes were intact, then expected two directory entries
and found only the original file. Assert which artifacts may remain instead
of assuming a cache directory exists. (Done: dea80ba.)

An earlier run with a session bus hit a duplicate GTK application registration
in [project tests](../src/ui/project_tests.rs#L135-L142). The widget suite
passed without a session bus. Give each test application a distinct ID and
repeat both configurations. (Done: dea80ba; the suite passes with and
without a session bus.) Debugger checks were skipped because GDB was
unavailable.

The six focused checks ran in a separate source copy. Remote checks used
local GIO files and resources. Live remote backends and a comprehensive
dependency audit remain unverified. Add the regression cases above to the
suite, run it on pull requests and require it before packaging releases.
