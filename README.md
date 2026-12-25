# ANGRYsearch 2 (rewrite, beta)

Instant full-path file search for Linux, with a desktop and a terminal version.

Packages for Arch are among the [releases](https://github.com/DoTheEvo/ANGRYsearch/releases):
`angry` is the terminal version, for the desktop version take `angrysearch` too.
Install the downloaded files with `sudo pacman -U`.

To build it yourself:

    cargo build --release
    target/release/angry

The desktop version needs Qt 6 and CMake:

    cmake -S gui -B target/gui
    cmake --build target/gui
    target/release/angrysearch

Arch package of the last commit:

    cd dist/arch && makepkg -si

First start indexes the disk, later ones load the saved index. `F5` updates it,
[hourly updates](#updates) are optional.

## Search

* words match anywhere in the full path, in any order
* case and accents are ignored
* `-word` excludes, `"two words"` keeps the space, `x/books/d` works across folders
* `/` on its own shows only folders, `-/` only files: `books /`
* `//word` or `word//` has to be in the name itself, not just in the path: `books //dune`
* `//` on its own does that for all words: `dune epub //`. Those with a slash in them,
  like `x/books`, stay about the path
* `F8` switches: full path, names only, regex for names. Names only is remembered.
  The title of the searched column, Path or Name, is in color
* filter buttons go by file extension. `.ts` is not video, most are TypeScript
* click a column to sort, again to reverse, the order is remembered. Folders come
  first, except by size, where files do

## Terminal keys

| Key | Does |
|---|---|
| typing | search |
| `Up` `Down` `PgUp` `PgDn` `Ctrl+Home` `Ctrl+End` | move in results |
| `Left` `Right` `Home` `End`, `Ctrl+Left` `Ctrl+Right` by word | move in search text |
| `Enter` | go to the folder, see below |
| `Ctrl+R`, double-click name | open |
| `Ctrl+O`, `Alt+Enter`, double-click path | show in file manager |
| `Ctrl+Y` | copy full path, terminal must support OSC 52 |
| `Ctrl+W` `Ctrl+U` `Ctrl+A` `Ctrl+E` | edit search text |
| `F1` to `F4`, click a column | sort by name, path, size, date |
| `F5` | update index |
| `F8` | search full path, name, regex |
| `F12` | status: hourly updates, config file, index, drives |
| `Esc` `Ctrl+Q` `Ctrl+C` | quit |

`Shift+Enter` also shows the file manager, if the terminal reports it. Hold
`Shift` to select text with the mouse.

### Enter

Goes to the selected folder, or the one the file is in:

* started from yazi: in that yazi
* `file_manager` set under `[terminal]`: in that file manager. Terminal ones, like
  yazi, take over until you quit them
* with the setup below: quits, and your shell is in that folder, like after `cd`
* otherwise it just opens what is selected, which needs `xdg-open`

For the `cd`, there is a one-time setup. A program cannot change the folder of the
shell it was started from, only the shell itself can. So a small shell function, also
named `angry`, runs the program, then does the `cd`. Add this line to `~/.zshrc`,
`~/.bashrc` or `~/.config/fish/config.fish`:

    eval "$(angry --shell)"

Open a new terminal, and start `angry` as before. Another name: `alias s=angry`.

### In yazi

Search with `F3`, in `~/.config/yazi/keymap.toml`:

    [[mgr.prepend_keymap]]
    on = "<F3>"
    run = "shell --block 'angry --yazi'"
    desc = "Search with ANGRYsearch"

`Enter` returns to yazi at that file or in that folder, `Esc` to where you were.

## Desktop keys

| Key | Does |
|---|---|
| `Tab`, `Enter`, `Down` in search box | go to results; typing there still searches |
| `Tab` in results | back to search box |
| `Enter`, double-click name | open |
| `Shift+Enter`, `Ctrl+O`, double-click path | show in file manager |
| `Ctrl+C` / `Ctrl+Y` | copy file / full path |
| `Ctrl+1` to `Ctrl+6` | all, folders, video, audio, images, documents |
| `Alt+Left` `Alt+Right` | previous, next of these |
| `F6` `Ctrl+L` `Alt+D` | go to search box |
| `F1` to `F4`, click a column | sort by name, path, size, date |
| `F5` | update index |
| `F8` | search full path, name, regex |
| `F12` `Ctrl+,` | settings |
| `Esc` `Ctrl+Q` | quit |

Right-click: open, open folder, copy path, copy file. Dragging files to other
programs always copies.

### Global hotkey

Set it in your desktop or window manager, i3 for example:

    bindsym $mod+s exec angrysearch

If already open, the window comes to the front with the search text selected.

## Settings

`~/.config/angrysearch/angrysearch.toml`, created at first start.

* desktop: `F12` or the gear. Changes apply at once, except what is indexed, which
  waits for `Apply and update`. Comments in the file are kept
* terminal: `F12`, then `E` opens the file in `$VISUAL`, `$EDITOR`, `nano` or `vi`.
  Applies once the editor closes. On a mistake the old settings stay in use

```toml
[index]
root = "/"                # index from here
exclude = []              # ["name", "parent/name", "/full/path"]
network = []              # include specific network mounts, ["/mnt"]
include_network = false   # include all network drives

[desktop]
style = "ember"           # ember, soft, terminal, monokai
theme = "system"          # system, dark, light
text_size = 0             # 0 = system size
file_manager = ""         # opens folders, "dolphin", empty = system default
close_on_open = false     # quit after opening a file or folder

[terminal]
file_manager = ""         # opens folders, "yazi", empty = cd there
close_on_open = false     # quit after opening a file or folder
```

The index is `~/.cache/angrysearch/index`. Version 1 files are not touched.

## Updates

Hourly updates are off by default, a short notice at start says so. To turn on:

* desktop: `F12`, `Turn on`
* terminal: `F12`, `F7`
* script: `angry --hourly on`, or `off`
* built from this folder, not installed: `dist/enable-timer.sh`
* cron: `angrysearch-update --background`

It is a systemd user timer, no root. It runs even when logged out, using
`loginctl enable-linger`. `off` leaves lingering on, other services may need it.

What gets updated:

* local disks every hour, network drives once a day. `F5` does both at once
* `F5` wakes automounts, hourly updates let them sleep
* only folders with a changed modification time are read. Everything is, once a
  week and after changing `exclude`
* files modified in the last two days before an update get their size checked, as a
  growing download does not change its folder. Rows on screen always show the
  current size and date
* network drives and disks below `/mnt` are scanned separately. One that is silent
  for a minute is skipped, the others are not held up

What stays in the index:

* unmounted or dead drives: files stay, in gray. Below `/media` and `/run/media` they
  are dropped
* locked fscrypt folders: skipped, known files stay, in gray. Their names are in the
  index in plain text, use `exclude` to prevent that
* gray clears up with the next search once the drive is mounted or the folder unlocked
* unreadable folders, like on a damaged disk: known files stay, `F5` reports how many

The last problems of an update are under `F12`, with their age.

To forget all that, rebuild the index: `F12`, then `R` in the terminal or
`Rebuild index` on the desktop, or `angrysearch-update --rebuild`. Whatever is
unlocked at that moment gets indexed again.

    angrysearch-update --status                 # drives, file counts, last problems
    angrysearch-update --forget /mnt/oldnas     # drop one drive

## Servers

No terminal or menu needed. Ansible example:

    - name: ANGRYsearch settings
      become: true
      become_user: "{{ search_user }}"
      block:
        - file: { path: ~/.config/angrysearch, state: directory }
        - copy: { src: angrysearch.toml, dest: ~/.config/angrysearch/angrysearch.toml }
        - command: angry --hourly on
          changed_when: false
        - command: angrysearch-update

* `search_user` is whoever will search, the index holds what they can read
* the config file only needs what differs from the defaults
* the last command makes the first index right away
* without polkit, first run `loginctl enable-linger USER` as root

## Layout

* `crates/core` - scanner, in-memory index, search, index file, settings
* `crates/engine` - shared by both versions: searching, loading, opening files
* `crates/tui` - terminal version
* `gui` - desktop version, C++ on top of `crates/ffi`
* `crates/update` - `angrysearch-update`
* `dist` - systemd timer, menu entry, icon, Arch package
* `crates/bench` - timings: `target/release/angrysearch-bench run /`

Tests: `cargo test --release`, desktop: `ctest --test-dir target/gui`, nothing shows
on the desktop.

License: GPL-2.0-only, see `LICENSE`.
