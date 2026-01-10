# indiText

A high-performance text editor for Linux, built with GTK4 and Rust.

## Features

- **High Performance**: Handle large files (100+ MB) without performance degradation using rope data structures and memory-mapped file loading
- **Syntax Highlighting**: Support for 50+ programming languages via GtkSourceView 5
- **Tabbed Interface**: Multiple document editing with tab support
- **Split Panes**: View multiple files side by side
- **File Browser**: Integrated project sidebar for easy navigation
- **Terminal**: Built-in terminal emulator
- **Global Search**: Search across all files with regular expression support
- **Session Management**: Optionally restore previous session on startup
- **Keyboard-Driven**: Extensive keyboard shortcuts for efficient editing

## Requirements

### Build Dependencies

- Rust 1.70+
- Meson 1.0+
- GTK 4.14+
- libadwaita 1.5+
- GtkSourceView 5.10+
- VTE 0.74+ (GTK4 version)

### Fedora

```bash
sudo dnf install gtk4-devel libadwaita-devel gtksourceview5-devel vte291-gtk4-devel meson cargo
```

### Ubuntu/Debian

```bash
sudo apt install libgtk-4-dev libadwaita-1-dev libgtksourceview-5-dev libvte-2.91-gtk4-dev meson cargo
```

### Arch Linux

```bash
sudo pacman -S gtk4 libadwaita gtksourceview5 vte4 meson rust
```

## Building

```bash
meson setup build
meson compile -C build
```

## Running

```bash
./build/inditext
```

Or after installation:

```bash
inditext
```

## Installation

```bash
meson setup build --prefix=/usr
meson compile -C build
sudo meson install -C build
```

## Flatpak

```bash
flatpak-builder --user --install build-dir flatpak/org.inditext.IndiText.json
```

## Keyboard Shortcuts

### File Operations
| Shortcut | Action |
|----------|--------|
| Ctrl+N | New file |
| Ctrl+O | Open file |
| Ctrl+S | Save |
| Ctrl+Shift+S | Save as |
| Ctrl+W | Close tab |
| Ctrl+Q | Quit |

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

### Search
| Shortcut | Action |
|----------|--------|
| Ctrl+F | Find |
| Ctrl+H | Find and replace |
| Ctrl+Shift+F | Find in files |
| Ctrl+G | Go to line |

### View
| Shortcut | Action |
|----------|--------|
| F9 | Toggle sidebar |
| F4 | Toggle terminal |
| Ctrl+Alt+Right | Split horizontally |
| Ctrl+Alt+Down | Split vertically |
| Ctrl++ | Zoom in |
| Ctrl+- | Zoom out |
| Ctrl+0 | Reset zoom |

### Tabs
| Shortcut | Action |
|----------|--------|
| Ctrl+Page Down | Next tab |
| Ctrl+Page Up | Previous tab |

## License

GPL-3.0-or-later

## Author

Matt Milano
