# underleaf

With underleaf, you read the PDF of a LaTeX paper in a native pane inside the Zed editor, beside the source file. You compile, navigate with vim motions, and jump between source and PDF in one window without a separate viewer.

## Install

You need macOS on Apple silicon, Rust (`rustup`), and a TeX distribution with `latexmk` and `synctex`. Quit Zed before running the installer.

```bash
git clone https://github.com/ClouD-161803/underleaf
cd underleaf
./install
```

With `./install`, Zed `v1.33.0` is cloned into `build/zed`, patched from `patches/zed/`, and built with runtime shaders. Before `/Applications` is modified, the new binary is started in an isolated test folder to verify that it renders a first frame. If `/Applications/Zed.app` is a stock Zed and `/Applications/Zed.app.stock` does not exist yet, the stock app is moved to `/Applications/Zed.app.stock` and the new app is placed at `/Applications/Zed.app` with the same name, bundle identifier, settings, and `zed` command. If `/Applications/Zed.app` is a stock Zed and a backup already exists at `/Applications/Zed.app.stock`, `./install` stops without changing `/Applications`. If `/Applications/Zed.app` is an earlier underleaf build, this earlier build is replaced and the backup is left unchanged. Pass `--applications <folder>` to install into another folder. The first build takes about 15 minutes, while later runs reuse the cached build tree and are fast.

Run `./install --restore` while Zed is closed to verify `/Applications/Zed.app.stock`, move it back to `/Applications/Zed.app`, and remove the underleaf app. After a restore, a backup is no longer present at `/Applications/Zed.app.stock`.

The built-in updater of Zed is turned off at build time so automatic updates do not overwrite this build. To update, run `git pull` and `./install` again.

If you use `texlab`, set `build.onSave`, `build.forwardSearchAfter`, and `chktex.onOpenAndSave` to `false` under `lsp.texlab.settings.texlab` so `texlab` does not compete with underleaf. For spell checking in LaTeX source files, install an existing Zed extension (e.g. Codebook).

## Usage

When you open a folder under `~/git/overleaf/`, the PDF pane opens automatically to the right of the source. In any other folder, run `underleaf: open pdf` from the command palette. When you switch to another `.tex` file, the PDF of the root document of this file is shown in the pane. Your reading position is saved per paper across rebuilds and sessions, while a manual zoom level resets to fit text when a new session starts.

Press `Enter` in vim normal mode in a `.tex` file to jump to the matching character in the PDF, and press `Enter` in the PDF pane to jump back to the matching character in the source. Focus moves to the destination pane. Once the PDF pane is open, you can also double-click in either pane to make the same jump. When Follow source cursor is enabled in the Paper options menu, the PDF scrolls to follow your cursor in the source without moving focus, pausing briefly after a manual scroll or zoom.

Every save or disk change in the paper folder starts a `latexmk` build. You can also click Recompile in the toolbar or press `cmd-r` or `cmd-s` in the PDF pane. While a build is running, the arrows on Recompile spin. If a build fails, the button becomes red and the last working PDF is kept in view.

Build files are written outside the paper folder, in `~/Library/Caches/underleaf/<paper>/` (or `$UNDERLEAF_CACHE` when set). If a paper cannot be built outside its folder, it is built in place.

Build errors, unbalanced delimiters and environments, undefined references and citations, and labels defined more than once appear in the diagnostics panel of Zed under the source `latexmk` (combining `latexmk` log findings and source checks). When a paper is built in place, diagnostics are left to your LaTeX language server instead. Press `g l` in the PDF pane, or choose Open build log from the Paper options menu, to open the raw log file in an editor tab at its first error.

Pinch on a trackpad, or scroll with `cmd` pressed, to zoom at the pointer. The toolbar has buttons to fit text to the pane width (the default, which refits on resize until you zoom manually) and to fit a whole page to the window.

By default, the PDF pane is in the light or dark appearance of Zed. Click the contrast button in the toolbar to override this mode per paper with a circular reveal. In dark mode, text and vector figures are recolored while keeping their hues, and raster photos and screenshots keep their original colors. Right-click a figure in dark mode and choose Switch figure colors to flip an individual figure when the automatic choice is wrong.

When you edit a `.tex` file under `figures/`, the pane builds and shows this figure alone on save. Click Show full paper in the toolbar or press `cmd-alt-p` to return to the paper. In a Git repository with an upstream branch, lines changed by coauthors in the last pull are marked with change bars in the PDF margin until the next pull.

From the Paper options menu next to Recompile, you can toggle Draft mode without images, Stop at the first error, Follow source cursor, and Open in a separate window (for a second screen). From the same menu, you can also choose Open build log, Save copy to Downloads, and Count words.

You can set `/Applications/Zed.app/Contents/MacOS/underleaf` with arguments `["fix", "--file", "{buffer_path}"]` as the external LaTeX formatter in Zed, with `remove_trailing_whitespace_on_save` set to `false`. Saving a Git-tracked `.tex` file then applies mechanical fixes only on lines you changed since `HEAD`, leaving coauthor lines and untracked files untouched. These rules remove trailing spaces, insert `\ ` after `e.g.` and `i.e.`, and replace `...` with `\dots`. They also insert `~` before `\ref` and `\cite` after a space, and after a full stop only for a capitalized word of up to four letters (e.g. `Fig.`, `Eq.`, or `Sec.`). The toolbar shows the fix count briefly after a save, and `u` in the source undoes the fixes.

## Keys

| Key | Where | Action |
|---|---|---|
| `Enter` | `.tex` (vim normal) or PDF | Jump to the matching character on the other side |
| `ctrl-w l`, `ctrl-w h` | Vim normal or visual mode, or any pane other than an editor | Focus the pane on the right or left (the PDF or source pane in the default layout) |
| `h`, `j`, `k`, `l`, arrows | PDF | Move the caret by character or line |
| `w`, `b`, `e` | PDF | Move by word |
| `0`, `$` | PDF | Move to the start or end of the line |
| `g g`, `G` | PDF | Move to the start or end of the document |
| `<n>G`, `<n>gg` | PDF | Go to page `n` (digits before other motions repeat them as a count) |
| `ctrl-d`, `ctrl-u` | PDF | Move half a page down or up |
| `{`, `}` | PDF | Move to the previous or next paragraph |
| `/` or `cmd-f` | PDF | Open the find bar (`cmd-f` again selects the query) |
| `Enter`, `Escape` | Find bar | Jump to the match and close the bar, or cancel find |
| `n`, `N` | PDF | Go to the next or previous search match |
| `g d` | PDF | Follow a reference, citation, or link at the caret |
| `ctrl-o` | PDF | Return to the previous position in the jump list |
| `v`, `y` or `cmd-c` | PDF | Toggle visual selection, copy the selection (mouse drag also selects) |
| `Escape` | PDF | Clear a pending count, selection, or active search |
| `cmd-r`, `cmd-s` | PDF | Save modified paper files and recompile |
| `cmd-shift-s` | PDF | Save a copy of the PDF to `~/Downloads` |
| `g l` | PDF | Open the build log in an editor tab at its first error |
| `cmd-alt-p` | PDF or `.tex` editor | Show the full paper when viewing a single figure |
| `cmd-w`, `cmd-shift-w` | Separate PDF window | Put the PDF back in the main window |
| Right-click on a figure | PDF (dark mode) | Open the menu to switch the colors of a figure |

## Command line

The `underleaf` binary is installed at `/Applications/Zed.app/Contents/MacOS/underleaf` and is not added to `PATH` automatically. Scripts and agents can call it directly to inspect builds, run builds, format changed lines, or count words.

```bash
/Applications/Zed.app/Contents/MacOS/underleaf status [path] [--json]
/Applications/Zed.app/Contents/MacOS/underleaf build [path] [--json] [--draft] [--stop-at-first-error]
/Applications/Zed.app/Contents/MacOS/underleaf fix --file <path>
/Applications/Zed.app/Contents/MacOS/underleaf words [path] [--json]
```

The first line of `status` and `build` prints `ok` or `failed`. The word `building` is added while a build is running, `stale` when a source file has changed since the last build, and `in place` when the paper was built inside the paper folder. The `fix` subcommand reads the buffer from standard input and writes the fixed buffer to standard output.

| Exit code | Meaning |
|---|---|
| `0` | Build succeeded, or `fix` or `words` completed |
| `1` | Build failed |
| `2` | Paper not built yet, build running, root document not found, words could not be counted, or I/O error |
| `64` | Usage error |

## Scope and license

Neither the underleaf crates nor `latexmk` (which runs in a macOS sandbox with network access denied) make network requests. Following an `http`, `https`, or `mailto` link with `g d` opens it in your default browser or mail app, and the network features of Zed (calls, sign-in, and extensions) are left unchanged. Unless you configure `underleaf fix` as the external LaTeX formatter, underleaf does not modify your `.tex` files.

underleaf is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
