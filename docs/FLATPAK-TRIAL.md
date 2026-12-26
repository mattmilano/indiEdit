# Trying the Flatpak

The question for the trial: used for real work for a week or two, would
anybody notice that indiEdit is a Flatpak? If not, it can take the place of
the package in IndomitusOS's image, and be updated without a restart. If so,
the package stays. The [README](../README.md#flatpak) says how to build and
install it; the package can stay installed beside it.

## What has been tried

In December 2026, with Flatpak 1.14 and a stand-in for GNOME's runtime made
of Ubuntu 24.04's libraries (GTK 4.14), as an ordinary user on X11:

- the manifest itself, built without the network;
- indiEdit's own tests of its window, all of them, run inside the Flatpak;
- building, stopping, running, terminals, Git, language servers, debugging
  (GDB, Delve), filters and a real Distrobox box, all outside the Flatpak,
  with nothing left running after Stop, after closing the window, or after
  quitting;
- opening files from a file manager and from the Open dialog;
- a desktop theme, which looked the same as in the package.

## What has not, so look at it first

- [ ] **GNOME 51's runtime itself**: does it build with it, start, and look
      right? It has GTK 4.24 where the tests had 4.14.
- [ ] **IndomitusOS**: does it install and start there? Is the theme the
      desktop's, and the icons and fonts?
- [ ] **Wayland**, if you use it.
- [ ] **SFTP**: File ▸ Open Location with one of your servers; save to it.
- [ ] **Preferences and projects** are those you had with the package.
- [ ] **Printing**, and Print Preview.
- [ ] **Help ▸ Check for Updates** gets an answer.
- [ ] **Spelling** finds the dictionaries you have installed.

## During the trial

- [ ] Your real projects build, run and debug, on this computer and in your
      boxes; Stop stops them.
- [ ] After closing indiEdit during a build, nothing of it is left:
      `pgrep -fa cargo`, say.
- [ ] `sudo`, `ssh` and Git asking for a passphrase work in the terminal.
- [ ] Drag and drop from the file manager, and copying to and from other
      programs, work.
- [ ] Updating it is easy: build or fetch the new one, close indiEdit, open
      it again.

## Known differences

- `tty` in its terminal says "not a tty".
- Files of the system (in `/etc` and `/usr`) are shown under `/run/host`, or
  under `/run/user/.../doc` when a file manager opens them.
- If indiEdit itself is killed (`flatpak kill`, or a crash), programs it was
  running go on, as they do with the package.
- Its command is `flatpak run com.indomitusgroup.indiedit`, not `indiedit`.
