# underleaf

With underleaf, you read the PDF of a LaTeX paper in a native pane inside the Zed editor, beside the source file. You compile, navigate with vim motions, and jump between source and PDF in one window without a separate viewer.

## Install

You need macOS on Apple silicon, Rust (`rustup`), and a TeX distribution with `latexmk` and `synctex`. Quit Zed before running the installer.

```bash
git clone https://github.com/ClouD-161803/underleaf
cd underleaf
./install
```

With `./install`, Zed `v1.33.0` is cloned into `build/zed`, patched from `patches/zed/`, and built with runtime shaders. Before `/Applications` is modified, the new binary is started in an isolated test folder to verify that it renders a first frame. Your stock app is moved to `/Applications/Zed.app.stock` if a backup does not already exist, and the new app is placed at `/Applications/Zed.app` with the same name, bundle identifier, settings, and `zed` command. The first build takes about 15 minutes, while later runs reuse the cached build tree and are fast.

Run `./install --restore` to put `/Applications/Zed.app.stock` back at `/Applications/Zed.app`.

Zed's built-in updater is turned off at build time so automatic updates do not overwrite this build. To update, run `git pull` and `./install` again.

## Usage

When you open a folder under `~/git/overleaf/`, the PDF pane opens automatically to the right of the source. In any other folder, run `underleaf: open pdf` from the command palette. When you switch to another `.tex` file, the PDF of the root document of this file is shown in the pane.

Press `Enter` in vim normal mode in a `.tex` file to jump to the matching character in the PDF, and press `Enter` in the PDF pane to jump back to the matching character in the source. Focus moves to the destination pane. Once the PDF pane is open, you can also double-click in either pane to make the same jump.

Every save or disk change in the paper folder starts a `latexmk` build. You can also click Recompile in the toolbar or press `cmd-r` in the PDF pane. While a build is running, the arrows on Recompile spin. If a build fails, the button becomes red and the last working PDF is kept in view.

Build files are written outside the paper folder, in `~/Library/Caches/underleaf/<paper>/` (or `$UNDERLEAF_CACHE` when set). If a paper cannot be built outside its folder, it is built in place.

Build errors, unbalanced delimiters and environments, undefined references and citations, and multiply defined labels appear in Zed's diagnostics panel under the source `latexmk`. When a paper is built in place, diagnostics are left to your LaTeX language server instead. Press `g l` in the PDF pane, or choose Open the log from the build menu, to open the raw log file in an editor tab.

Pinch on a trackpad, or scroll with `cmd` pressed, to zoom at the pointer. The toolbar has buttons to fit text to the pane width (the default, which refits on resize until you zoom manually) and to fit a whole page to the window. From the build menu next to Recompile, you can toggle draft mode without images, toggle stopping at the first error, open the log, or save a copy of the PDF to `~/Downloads`.

## Keys

| Key | Where | Action |
|---|---|---|
| `Enter` | `.tex` (vim normal) or PDF | Jump to the matching character on the other side |
| `ctrl-w l`, `ctrl-w h` | Anywhere | Focus the PDF pane, focus the source pane |
| `h`, `j`, `k`, `l`, arrows | PDF | Move the caret by character or line |
| `w`, `b`, `e` | PDF | Move by word |
| `0`, `$` | PDF | Move to the start or end of the line |
| `g g`, `G` | PDF | Move to the start or end of the document |
| `<n>G`, `<n>gg` | PDF | Go to page `n` |
| `ctrl-d`, `ctrl-u` | PDF | Move half a page down or up |
| `{`, `}` | PDF | Move to the previous or next paragraph |
| `v`, `y` or `cmd-c` | PDF | Toggle visual selection, copy the selection |
| `Escape` | PDF | Clear a pending count or selection |
| `cmd-r` | PDF | Save modified paper files and recompile |
| `g l` | PDF | Open the build log in an editor tab |
| `cmd-s` | PDF | Save a copy of the PDF to `~/Downloads` |

## Command line

The `underleaf` binary is installed at `/Applications/Zed.app/Contents/MacOS/underleaf` for scripts and agents to inspect or run builds.

```bash
underleaf status [path] [--json]
underleaf build [path] [--json] [--draft] [--stop-at-first-error]
```

| Exit code | Meaning |
|---|---|
| `0` | Build succeeded |
| `1` | Build failed |
| `2` | Not built yet, currently building, root document not found, or build failed to start |
| `64` | Usage error |

## Scope and license

Neither the underleaf crates nor `latexmk` make network requests. Zed's own network features (calls, sign-in, and extensions) are left unchanged. underleaf does not modify your `.tex` files.

underleaf is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
