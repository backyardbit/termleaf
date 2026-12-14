# termleaf

A live-reloading document viewer for the terminal, built for reading PDFs beside your editor.

Run it in a pane next to your editor while you write LaTeX. Every time your build tool (`latexmk -pvc`, texlab's build-on-save, `tectonic`, …) writes the PDF, termleaf redraws it and keeps you on the same page.

## Requirements

termleaf draws pages as real images, so it needs a terminal that can show them. It picks the protocol from what the terminal reports:

| Terminal | Protocol | Scrolling |
| --- | --- | --- |
| [Kitty](https://sw.kovidgoyal.net/kitty/) | Kitty graphics | smooth |
| [Rex](https://www.superlogical.com/rex) | Kitty graphics with direct tile placement | smooth |
| [Ghostty](https://ghostty.org/) | Kitty graphics | smooth |
| [herdr](https://github.com/herdrdev/herdr) inside Kitty or Ghostty (`terminal.kitty_graphics` is on by default) | Kitty graphics | smooth |
| [foot](https://codeberg.org/dnkl/foot), `xterm -ti vt340`, mlterm, Windows Terminal (from WSL or SSH) | Sixel | repaints the page area |
| [tmux](https://github.com/tmux/tmux) 3.6 or later built with Sixel, inside a Sixel terminal | Sixel | repaints the page area |
| [WezTerm](https://wezterm.org/), [iTerm2](https://iterm2.com/), Konsole | iTerm2 images | repaints the page area |

With Kitty graphics, each piece of a page is sent to the terminal once, and scrolling only moves it, so scrolling stays smooth even under herdr. Sixel and iTerm2 images are one picture of the whole page area, so every scroll, zoom and page change sends that picture again. That is slower, and over SSH it is much slower. iTerm2 images don't work inside tmux.

`--graphics kitty`, `--graphics sixel` or `--graphics iterm2` uses that protocol whatever the terminal reports. In a terminal with none of them, termleaf exits with an error. There is no text-block fallback.

termleaf runs on macOS and Linux.

## Install

With Homebrew on macOS or Linux:

```sh
brew install backyardbit/tap/termleaf
```

With the shell installer on macOS or Linux:

```sh
curl --proto '=https' --tlsv1.2 -LsSf https://github.com/backyardbit/termleaf/releases/latest/download/termleaf-installer.sh | sh
```

With Cargo:

```sh
cargo install termleaf
```

Building from source compiles MuPDF, which needs a C compiler, `make` and libclang. On Linux it also needs `pkg-config` and the fontconfig headers (`libfontconfig-dev` on Debian and Ubuntu). Prebuilt binaries and a shell installer are attached to each [GitHub release](https://github.com/backyardbit/termleaf/releases).

## Usage

```sh
termleaf thesis.pdf
termleaf figure.svg
termleaf README.md
```

The file must exist when termleaf starts. If a later build leaves the PDF broken or half-written, termleaf keeps showing the last good page and marks the status bar `✗ unreadable` until the next good build.

### Video playback

Open local MP4, M4V, MOV, WebM, MKV, AVI, MPG or MPEG files with `termleaf movie.mp4` or the file picker. Playback requires Kitty graphics and both `ffmpeg` and `ffprobe` on PATH. Install them with `brew install ffmpeg` on macOS or `sudo apt install ffmpeg` on Debian and Ubuntu. Documents and images work without FFmpeg.

Click the picture or press Space or `p` to pause and resume. Click the timeline to seek, use Left and Right to jump five seconds, or press `0` to rewind. At the end, play starts again. During a quick preview, Space returns to the previous file and `p` controls playback.

Video previews are silent and use up to 640 × 480 pixels at 15 frames per second to limit terminal bandwidth. The decoder streams frames from disk. Codec availability depends on your FFmpeg installation.

### Documents and previews

Open a PDF, image (including PNG, JPEG and SVG), EPUB, CBZ or XPS file directly. Markdown (`.md`, `.markdown`) renders as a document. Common UTF-8 source and text files such as `.tex`, `.rs`, `.py` and `.txt` display as preformatted text. Markdown shows image descriptions and omits raw HTML. Document stylesheets are disabled, so book layouts can differ from a desktop reader.

With Kitty graphics, termleaf draws the entire interface as images, including the toolbar, file picker, tabs, thumbnails, outline and status bar. At startup it asks the terminal for its background, foreground and blue palette color (OSC 11, 10 and 4). Missing colors use contrasting defaults. Restart termleaf after switching terminal themes. Click the toolbar to navigate, zoom, fit the document or search. Drag the right edge to scroll. Press **F2** to hide the controls and use the full pane width. The viewer works inside the terminal without a desktop window or a multiplexer extension. Sixel and iTerm2 keep the single-document interface.

If a terminal script reads the status bar or outline as plain text, set `TERMLEAF_TEXT_LABELS=1` to keep those two areas readable by the script.

| Kitty viewer | Action |
| --- | --- |
| `o` | Browse files in the current document’s folder. Use `j` / `k` or the arrows to move, Left to go up a folder, Enter or click to open, and Escape to cancel. Tab switches between the folder and open tabs. |
| Space in the file picker | Preview a document. Press Space or Escape to go back, or Enter to keep it. |
| `[` / `]` | Switch tabs. Click a tab to select it or its × to close it without selecting it. |
| `W` | Close the current tab when another tab is open. |
| `b` | Toggle page thumbnails. Scroll over the sidebar to browse and click to jump. The sidebar needs at least 25 columns. |
| `F2` | Toggle the toolbar, tabs, scrollbar and thumbnails. |

The active document reloads on changes. Switching back to a tab reads the file again and restores your zoom and position. If another file cannot open, the current document stays visible.

### Navigation

| Key | Action |
| --- | --- |
| `j` / `k` | next / previous page (takes a count, e.g. `5j`) |
| `Ctrl-D` / `Ctrl-U` | scroll down / up half a pane (takes a count) |
| `PgDn` / `PgUp` | scroll down / up a whole pane (takes a count) |
| `↓` / `↑` | scroll down / up three rows (takes a count) |
| `h` / `l`, `←` / `→` | pan left / right (takes a count) |
| `gg` / `G` | first / last page |
| `<n>G`, `<n>gg`, `:<n>` | go to page *n* |
| `:$` | last page |
| `+` / `-` | zoom in / out (`=` also zooms in; takes a count) |
| `s` / `a` | fit width / fit page |
| `i`, `:dark`, `:light` | toggle dark mode on / off ([Dark mode](#dark-mode)) |
| `e` | open the source line under the pointer in your editor ([SyncTeX](#synctex)) |
| `/`, then Enter | search PDF text |
| `n`, `N` | next / previous match, wrapping at the ends (counts work) |
| `v` / `V` | select text by character / by line, then `y` to copy ([Copying text](#copying-text)) |
| Escape | cancel a search prompt, or dismiss search results |
| `Ctrl-O` / `Ctrl-I` (or Tab) | jump back / forward through links followed, `gg`, `G`, `:<n>`, search matches and the table of contents (takes a count) |
| `t` | show / hide the [table of contents](#table-of-contents) |
| `F`, `:follow`, `:nofollow` | follow your editor on / off ([SyncTeX](#synctex)) |
| `q`, `:q`, `Ctrl-C` | quit |

Pages scroll continuously and open at fit width.

In a Rex shell pane, termleaf draws each visible part of a PDF tile as a single image. Scrolling crops and moves cached images. Zooming scales them immediately, then draws the page at full resolution once the gesture settles. Wheel input still moves in terminal rows.

| Mouse | Action |
| --- | --- |
| wheel | scroll |
| shift + wheel, sideways swipe | pan left / right |
| `Ctrl` + wheel | zoom at the pointer |
| drag | pan |
| click | follow a link (`\ref`, citations, table of contents), or open a web or mail link (`\url`, `\href`) in your browser |
| double-click | switch between fit width and fit page |
| `Alt` + click, `Ctrl` + click | open the source line under the click in your editor ([SyncTeX](#synctex)) |

### Dark mode

Press `i` to toggle dark mode on and off (or use `:dark` and `:light`), or start with `termleaf --dark thesis.pdf`. Dark mode flips page lightness while keeping hues (so links and coloured text stay readable) and leaves embedded photos and figures in their original colours. Full-page scanned paper and 1-bit scans are still inverted. Search highlights, visual selections, file reloads, and open tabs all follow dark mode across Kitty, Sixel and iTerm2 graphics.

### Table of contents

`t` shows the PDF's outline (its bookmarks, which `hyperref` writes for every `\section`) in place of the pages, with the heading you are reading selected and each heading's page on the right. `j` / `k` or the arrows move the selection (counts work), `gg` / `G` go to the first and last heading, and the wheel moves it too. Enter or a click jumps to the heading and closes the list; `Ctrl-O` jumps back. `t`, `q` or Escape close it without moving. The outline is reloaded with the PDF, and a PDF without bookmarks says so.

### Text search

Press `/`, type a phrase and press Enter. Matches are yellow, with the current match in orange; the status bar shows the query and current/total match count. `n` and `N` move forwards and backwards, wrapping at the ends. A count such as `3n` skips three matches. An empty prompt repeats the last submitted query. Escape cancels an unsubmitted prompt, keeping the previous search; Escape outside the prompt dismisses the search and its highlights. A query with no results says `no matches`.

Search is case-insensitive and uses the PDF's native text, including Unicode and phrases spanning lines. It does not perform OCR: scanned pages need an existing text layer. Search runs in the background a page at a time, behind pending rendering work. The status says `searching…` until it finishes. Results are limited to 10,000 matches, with an explicit limit notice; a text-extraction failure says `search failed`.

Highlights work with Kitty, Sixel and iTerm2 graphics and follow zooming and scrolling. A successful PDF rebuild reruns the query without moving your view; incomplete rebuilds keep the last good PDF and its matches. Search does not turn editor follow off; use `F` when you want to browse independently of editor movement.

### Copying text

Press `v` to start selecting at the first line at the top of the pane, or `V` to select whole lines. Move the end of the selection with the vim motions below, then press `y` to copy it and leave the selection. Escape, or the same `v` or `V` again, cancels; pressing the other one switches between character and line selection. The selection is tinted light blue and the status bar shows `-- VISUAL --` or `-- VISUAL LINE --`, then how many characters were copied.

| Key in a selection | Action |
| --- | --- |
| `h` / `l`, `←` / `→` | previous / next character, wrapping between lines |
| `j` / `k`, `↓` / `↑` | next / previous line, keeping the same place across the page |
| `w` / `b` / `e` | next word / previous word / end of word |
| `0` or `^` / `$` | start / end of the line |
| `{` / `}` | previous / next paragraph |
| `gg` / `G` | start / end of the document |
| `o` | move the other end of the selection |
| `y` | copy and leave the selection |

Motions take a count, like `3w`. `Ctrl-D`, `Ctrl-U`, `PgDn`, `PgUp`, zoom and fit keys work as usual, and the view follows the selection as it moves. Copied text joins the lines of a paragraph with spaces and starts each paragraph on a new line.

termleaf copies through the terminal with OSC 52, which works over SSH and in most terminals; inside tmux it needs `set-clipboard on`. When running locally it also hands the text to `pbcopy` on macOS, or to `wl-copy` or `xclip` on Linux, whichever matches your session. Selection uses the PDF's native text, like search: the first `v` reads it in the background, nearest pages first, and the status shows `reading text…` until the first page arrives. A rebuild of the PDF ends the selection.

### Pinch to zoom

Terminals never pass trackpad pinches to the programs running inside them, so termleaf reads pinches from the operating system itself. It zooms at the pointer while its pane has focus. It needs a broad permission, and until that is granted pinch simply does nothing:

- **macOS:** your terminal app (Ghostty, kitty, …) needs **Input Monitoring** in System Settings → Privacy & Security. macOS asks the first time termleaf starts. Restart the terminal after allowing it. The permission belongs to the terminal app, so every program you run in it could then watch keyboard and mouse input.
- **macOS, terminals that zoom on a pinch:** give the terminal app **Accessibility** as well. termleaf then keeps the pinches it zooms on away from the terminal, so the terminal's own text doesn't zoom too. Pinches while another pane or app has focus still reach it. Without Accessibility, termleaf only listens and both zoom.
- **Linux:** your user must be in the `input` group (`sudo usermod -aG input $USER`, then log in again). termleaf only opens devices that report themselves as touchpads, but the group gives read access to every input device.

Run `termleaf --pinch-check` in the terminal to see whether pinch works there and whether the terminal gets pinches too, with each pinch it sees printed for 20 seconds. Run `termleaf --no-pinch` to keep termleaf away from OS input entirely. Ctrl+wheel and `+`/`-` zoom without any permission.

### Coming back after a restart

In a terminal or multiplexer that supports the [Program Resume Protocol](https://www.superlogical.com/rex/docs/build/program-resume) (OSC 7577), such as Rex, termleaf tells the pane how to start it again: the same `termleaf` binary, the same options and the PDF's absolute path, from the same directory. If the terminal restarts or the machine reboots, the pane can then reopen the PDF on its own. Quitting with `q`, `:q` or Ctrl-C withdraws the command, so a pane you closed on purpose stays closed. termleaf only reports when the terminal hands it an `OSC7577_TOKEN`, and it removes the token from its environment, so the programs it starts (the browser opener, the clipboard tools, editor CLIs) never see it.

## SyncTeX

termleaf jumps from the PDF to the source line in your editor (inverse search), and follows your editor's cursor through the PDF (forward search). Both need SyncTeX data. Build with `-synctex=1` (for example `latexmk -pdf -synctex=1 -pvc`), which writes `thesis.synctex.gz` next to `thesis.pdf`. An uncompressed `thesis.synctex` works too. Without it, the status bar says `no SyncTeX data: build with -synctex=1`. If the data is older than the PDF, termleaf still uses it and adds `SyncTeX data is older than the PDF`.

### Inverse search

| Input | Action |
| --- | --- |
| `e` | open the source line under the pointer, or under the middle of the pane, in your editor |
| `Alt` + click | open the source line under the click |
| `Ctrl` + click | the same, where the terminal passes it on |

zellij (tested with 0.45.1) passes neither modifier-click on, so use `e` there.

termleaf looks for Neovim, Vim or Helix in the multiplexer it runs in (see [Editors and multiplexers](#editors-and-multiplexers)). An editor that has the file open wins over one that doesn't. Right before sending, termleaf checks that the pane's foreground process is still that editor, owned by you, with no `Press ENTER`, swap-file or yes/no prompt waiting. It never types into a shell or any other program. An editor opened by a program that waits for it, such as the yazi file manager, `git commit` or `sh -c`, counts when that program and the editor (with its own children, such as a language server) are all that run in the foreground, and the status bar names it `hx (via yazi)`. The status bar shows the outcome for 4 s:

- `→ nvim in tmux %3 · chapters/intro.tex:12`: sent;
- `chapters/intro.tex:12 · no editor found`: nothing to send to;
- `2 editors could take chapters/intro.tex:12`: a tie, so nothing is sent.

Neovim is told over its RPC socket. Otherwise termleaf types the jump into the pane: `Ctrl-\ Ctrl-N :drop <file> | <line>` for Vim, and `Esc`, then `:open <file>:<line>:1` for Helix, which opens it in the focused view. A path that contains any of ``$ ` ; & < > ( ) ' " | %`` can't be typed, so the status bar says `path needs RPC` and only Neovim's RPC is used.

### Follow

Follow is on by default. As you move through a `.tex` file, termleaf shows the page with your cursor's line.

| Key or flag | Action |
| --- | --- |
| `F` | follow on / off |
| `:follow`, `:nofollow` | follow on, follow off |
| `termleaf --no-follow thesis.pdf` | start with follow off |

When a source location maps to the PDF, the status bar shows `Follow on · nvim at chapters/intro.tex:12` or the corresponding editor and location. The indicator stays hidden when follow is off or waiting for its first match.

- termleaf scrolls only when the line is on another page, or off screen because you zoomed in. Moving within a page leaves the view alone.
- While termleaf has focus, editor moves are ignored, so they don't fight your own scrolling. Helix moves made meanwhile are caught up once termleaf loses focus.
- Turning follow on shows where the editor is, even while termleaf has focus. That's the newest position it sent while follow was off. Helix is read again, and a Neovim that termleaf connects to for the first time reports its cursor at once.
- A move that arrives during a reload is shown after the reload.
- A position in a file that isn't part of this PDF is ignored, so several termleafs can run side by side.

### Editors and multiplexers

| Editor | Inverse search | Follow | Setup |
| --- | --- | --- | --- |
| Neovim | over its RPC socket, in any multiplexer below or none. In a multiplexer below, typed keys if the socket can't be reached | over its RPC socket, in any multiplexer or none | none |
| Helix | typed keys, in a multiplexer below | reads its statusline through a multiplexer below | none |
| Vim | typed keys, in a multiplexer below | the [Vim snippet](#vim-snippet) | the snippet, for follow only |

| termleaf and the editor in | Inverse search and Helix follow | Needs |
| --- | --- | --- |
| tmux | ✓ | |
| [herdr](https://github.com/herdrdev/herdr) | ✓ | |
| zellij | ✓ | zellij 0.44 or later |
| GNU screen | ✓ | |
| kitty windows | ✓ | `allow_remote_control socket-only` and `listen_on unix:/tmp/kitty` in `kitty.conf`. Otherwise the status bar says `kitty remote control is off`. |
| WezTerm panes | ✓ | `wezterm cli` (tested with `wezterm-mux-server`) |
| Rex blocks | ✓ | the `rex` CLI, found through `REX_BIN_DIR` that Rex sets |
| anything else (a plain terminal, Konsole, Ghostty, …) | Neovim only | |

The editor has to run in the same multiplexer as termleaf, as your user, on the same machine.

**Neovim** needs no config. Every 2 s termleaf looks for your Neovims that have a swap file for one of the document's files. Over each one's RPC socket, it adds an autocommand that reports the cursor 150 ms after the last move. The autocommand removes itself once termleaf has quit. A Neovim without swap files (`noswapfile`, `nvim -n`) isn't found.

**Helix** has no plugin API yet, so termleaf reads its statusline through the multiplexer. The limits:

- It needs a multiplexer from the table: not a plain terminal, Konsole, Ghostty, or kitty without remote control.
- It reads the default statusline: a `NOR`, `INS` or `SEL` label, then the file name, with `line:col` last on the right. Custom mode labels, or a statusline without the mode, file name or position, aren't read.
- A file name cut short in a narrow pane, or a statusline covered by the `:` prompt, moves nothing.
- Panes are read only while follow is on and termleaf doesn't have focus: every 500 ms, slowing to every 2 s while nothing changes. A Helix started later is found within about 2 s.
- Only the innermost multiplexer that has a Helix is read. With several Helix panes, the latest change wins.

Where the statusline can't be read, a Helix (25.07 or later) key can send the position with `termleaf --follow`:

```toml
# ~/.config/helix/config.toml
[keys.normal.space]
F = ":sh termleaf --follow %{buffer_name}:%{cursor_line}:%{cursor_column}"
```

`Space F` then shows Helix's cursor line in termleaf.

### Vim snippet

Vim has no socket termleaf can reach, so follow needs [`contrib/termleaf.vim`](contrib/termleaf.vim), which the end-to-end tests also use:

```sh
curl -fLo ~/.vim/plugin/termleaf.vim --create-dirs https://raw.githubusercontent.com/backyardbit/termleaf/master/contrib/termleaf.vim
```

In `.tex` buffers, it sends the cursor position to every termleaf 150 ms after the last move, and only when the position changed. `:TermleafFollowToggle`, or `let g:termleaf_follow = 0`, stops it sending. It needs a Vim with `+channel` whose `ch_open()` takes `unix:` addresses (tested with Vim 9.1). Inverse search needs no snippet.

### termleaf --follow

```sh
termleaf --follow chapters/intro.tex:12
termleaf --follow chapters/intro.tex:12:5
```

This shows that line in every running termleaf whose PDF was built from the file, then exits. A relative path is taken from the current directory. It exits 0 even when no termleaf took the position, so an editor hook never shows an error. It is meant for scripts, editor hooks and the Helix key above.

### Socket directory

Each termleaf listens on `$XDG_RUNTIME_DIR/termleaf/<pid>.sock`, or on `${TMPDIR:-/tmp}/termleaf-$USER/<pid>.sock` when `XDG_RUNTIME_DIR` isn't set (as on macOS). termleaf creates the directory and sets it to mode 0700. At startup it removes sockets that nobody listens on, and it removes its own socket on exit, SIGTERM and SIGHUP. `termleaf --follow` sends nothing unless the directory is a real directory, not a symlink, with no group or other permissions. The protocol is one line per connection: `follow <line> <column> <absolute path>`.

SyncTeX's editor features are tested end to end on Linux. On macOS only the unit tests run.

## License

AGPL-3.0-or-later, matching [MuPDF](https://mupdf.com/), which termleaf uses to render pages.
