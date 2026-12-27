# underleaf

With underleaf, you read the PDF of a LaTeX paper in a native pane inside the Zed editor, beside the source file. You compile, navigate with vim motions, and jump between source and PDF in one window without a separate viewer.

## Install

You need macOS on Apple silicon, Rust (`rustup`), and a TeX distribution with `latexmk` and `synctex`. Quit Zed before running the installer.

```bash
git clone https://github.com/ClouD-161803/underleaf
cd underleaf
./install
```

With `./install`, Zed `v1.33.0` is cloned into `build/zed`, patched from `patches/zed/`, and built with runtime shaders. Before `/Applications` is modified, the new binary is started in an isolated test folder to verify that it renders a first frame. If `/Applications/Zed.app` is a stock Zed and a backup does not exist at `/Applications/Zed.app.stock`, the stock app is moved to `/Applications/Zed.app.stock`. If `/Applications/Zed.app` is a stock Zed and `/Applications/Zed.app.stock` already exists, `./install` stops without changing either app. If `/Applications/Zed.app` is an earlier underleaf build, it is replaced and the existing backup is left untouched. The new app is placed at `/Applications/Zed.app` with the same name, bundle identifier, settings, and `zed` command. Pass `--applications <folder>` to install into another directory. The first build takes about 15 minutes, while later runs reuse the cached build tree and are fast.

Run `./install --restore` while Zed is closed to delete the underleaf app and move `/Applications/Zed.app.stock` back to `/Applications/Zed.app`, leaving the backup path empty.

Zed's built-in updater is turned off at build time to prevent automatic updates from overwriting this build. To update, run `git pull` and `./install` again.

## Usage

When you open a folder under `~/git/overleaf/`, the PDF pane opens automatically to the right of the source. In any other folder, run `underleaf: open pdf` from the command palette. When you switch to another `.tex` file, the PDF of the root document of this file is shown in the pane, and your reading position is saved per paper.

Press `Enter` in vim normal mode in a `.tex` file to jump to the matching character in the PDF, opening the PDF pane if it was closed. Press `Enter` in the PDF pane to jump back to the matching character in the source. Focus moves to the destination pane. Once the PDF pane is open, you can also double-click in either pane to make the same jump. By default, moving your cursor in the source also scrolls the PDF without moving focus, which you can turn off with `Follow the cursor` in the Paper options menu.

Every save or disk change in the paper folder starts a `latexmk` build. You can also click Recompile in the toolbar, or press `cmd-r` or `cmd-s` in the PDF pane, to save modified paper files and rebuild. While a build is running, the arrows on Recompile spin. If a build fails, the button becomes red and the last working PDF is kept in view.

As you type, one fast TeX pass runs in the background over your unsaved text after a short pause, only while the PDF pane is visible, and the result is not shown until you save. When you save with `cmd-s`, the page you edited is shown at once from this pass: the pages up to the edit are new, while the pages after it stay as they were. Until the `latexmk` build started on the same save finishes and replaces all pages, cross-references, citations, the table of contents, and page numbers may still be from the last build, and new labels or citations may appear as `??`. If you save another way (from the menu or through autosave), the page is shown after one fast pass over the saved files, a little later than with `cmd-s`. For edits to the preamble or a `.bib` file, the pane is not updated before `latexmk` finishes, and the Recompile arrows, the red button, diagnostics, and the kept PDF follow only the `latexmk` build.

Build files are written outside the paper folder, in `~/Library/Caches/underleaf/<paper>/` (or `$UNDERLEAF_CACHE` when set). If a paper cannot be built outside the paper folder, it is built in place and a notice is shown.

When you edit a figure file under `figures/`, the pane builds and shows this figure alone. Click `Show full paper` or press `cmd-alt-p` to return to the whole paper, or to reopen the PDF pane if it was closed.

In a Git repository with an upstream branch, lines changed by coauthors since your last pull are marked with change bars in the PDF margin.

Build errors, unbalanced delimiters and environments, undefined references and citations, and duplicate labels appear in Zed's diagnostics panel under the source `latexmk` (including source checks run by underleaf). When a paper is built in place, diagnostics are left to your LaTeX language server instead. Press `g l` in the PDF pane, or choose `Open build log` from the Paper options menu, to open the raw log file at the first error as a tab in the PDF pane.

Pinch on a trackpad, or scroll with `cmd` pressed, to zoom at the pointer. The toolbar has buttons to fit text to the pane width (the default on open, which refits on resize until you zoom manually) and to fit a whole page to the window.

Click the contrast button in the toolbar (or run `underleaf: toggle dark mode`) to switch the PDF pane between light and dark mode, remembered per paper. Text and vector figures are recolored while keeping hues, and raster images keep their original colors. In dark mode, right-click a figure to invert or restore its colors.

From the Paper options menu next to Recompile, you can toggle `Draft mode without images`, `Stop at the first error`, `Follow the cursor`, and `Open in a separate window` (for a second screen), or choose `Open build log`, `Save copy to Downloads`, and `Count words`.

For spell checking in `.tex` files, install a Zed spell-check extension that supports LaTeX (e.g. Codebook).

## Fix on save

Mechanical fixes on save are not enabled automatically. They run through `underleaf fix` as an external formatter for the `LaTeX` language in Zed's settings. Install Zed's `latex` extension first so Zed recognizes the `LaTeX` language, then add this block to your Zed `settings.json`:

```json
"languages": {
  "LaTeX": {
    "format_on_save": "on",
    "formatter": {
      "external": {
        "command": "/Applications/Zed.app/Contents/MacOS/underleaf",
        "arguments": ["fix", "--file", "{buffer_path}"]
      }
    }
  }
}
```

With this setting enabled, `underleaf fix` edits only lines you changed since the last Git commit (`HEAD`) in a tracked `.tex` or `.ltx` file. Untouched lines, coauthors' lines, untracked files, and folders without a Git history are not modified. On changed lines outside math, comments, URLs, and verbatim blocks, trailing spaces are removed, and a plain space before `\ref`, `\eqref`, `\pageref`, `\vref`, `\fref`, `\cite`, `\citep`, `\parencite`, or `\citeyearpar` is replaced with `~`. After a full stop, this tie is added only after a capitalized word of up to four letters (e.g. `Fig.`, `Eq.`, or `Sec.`). In addition, `\ ` is added after `e.g.` and `i.e.` followed by a space, and `...` is replaced with `\dots` (or `\dots{}` before a space). The toolbar shows the number of fixes made on the last save for 10 seconds, and `u` in the editor undoes them.

## Keys

| Key | Where | Action |
|---|---|---|
| `Enter` | `.tex` (vim normal) or PDF | Jump to the matching character on the other side, reopening a closed PDF pane |
| `ctrl-w l`, `ctrl-w h` | Vim normal/visual or PDF | Focus the pane to the right or left (Zed vim bindings) |
| `h`, `j`, `k`, `l`, arrows | PDF | Move the caret by character or line |
| `w`, `b`, `e` | PDF | Move by word |
| `0`, `$` | PDF | Move to the start or end of the line |
| `<n>` before a motion | PDF | Repeat a motion `n` times |
| `g g`, `G` | PDF | Move to the start or end of the document |
| `<n>G`, `<n>gg` | PDF | Go to page `n` |
| `ctrl-d`, `ctrl-u` | PDF | Move half a page down or up |
| `{`, `}` | PDF | Move to the previous or next paragraph |
| `/`, `cmd-f` | PDF | Open find (`Enter` accepts, `Escape` cancels) |
| `n`, `N` | PDF | Move to the next or previous search match |
| `g d` | PDF | Follow a reference, citation, or link under the caret |
| `ctrl-o` | PDF | Return to the previous location in the PDF |
| `v`, `y` or `cmd-c` | PDF | Toggle visual selection, copy the selection |
| `Escape` | PDF or find bar | Clear a pending count, selection, or search |
| `cmd-r`, `cmd-s` | PDF | Save modified paper files and recompile |
| `cmd-shift-s` | PDF | Save a copy of the PDF to `~/Downloads` |
| `g l` | PDF | Open the build log at the first error as a tab in the PDF pane |
| `cmd-alt-p` | `.tex` or PDF | Return to the full paper, or reopen a closed PDF pane |
| `cmd-w`, `cmd-shift-w` | Separate PDF window | Dock the PDF back in the main window |
| Right-click on figure | PDF (dark mode) | Invert or restore figure colors |

## Command line

The `underleaf` binary is installed at `/Applications/Zed.app/Contents/MacOS/underleaf` and is not added to `PATH` automatically. Scripts and agents can call it directly at this path.

```bash
/Applications/Zed.app/Contents/MacOS/underleaf status [path] [--json]
/Applications/Zed.app/Contents/MacOS/underleaf build [path] [--json] [--draft] [--stop-at-first-error]
/Applications/Zed.app/Contents/MacOS/underleaf fix --file <path>
/Applications/Zed.app/Contents/MacOS/underleaf words [path] [--json]
```

The first line of plain `status` and `build` output prints `ok` or `failed`, followed when applicable by `building`, `stale`, and `in place`. Here `building` means a build is running, `stale` means source files changed since the last build, and `in place` means the paper was built in the paper folder instead of the cache. The `fix --file <path>` subcommand reads the buffer from stdin and writes the fixed text to stdout.

| Exit code | Meaning |
|---|---|
| `0` | Build succeeded, `fix` finished, `words` succeeded, or `--help` printed |
| `1` | Build failed |
| `2` | Paper not built yet, currently building, root document not found, build failed to start, word count failed, or I/O error in `fix` |
| `64` | Usage error |

## Scope and license

The underleaf crates and `latexmk` do not make network requests. Zed's network features (calls, sign-in, and extensions) are left unchanged, and following an `http`, `https`, or `mailto` link with `g d` opens it in your browser. Unless you configure `underleaf fix` as the LaTeX formatter above, underleaf does not modify your `.tex` files.

underleaf is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
