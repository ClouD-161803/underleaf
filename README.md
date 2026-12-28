# underleaf

With underleaf, you read the PDF of a LaTeX paper in a native pane inside the Zed editor, beside the source file. You compile, navigate with vim motions, and jump between source and PDF in one window without a separate viewer.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://github.com/ClouD-161803/underleaf/releases/download/readme-gif/underleaf-dark.gif">
  <img src="https://github.com/ClouD-161803/underleaf/releases/download/readme-gif/underleaf-light.gif" alt="A LaTeX paper in Zed, with the source on the left and its PDF on the right. A citation is followed and left again, an equation is edited and saved, and the contrast and fit buttons of the PDF are pressed.">
</picture>

## Install

You need macOS on Apple silicon, Rust (`rustup`), and a TeX distribution with `latexmk` and `synctex`. Quit Zed before running the installer.

```bash
git clone https://github.com/ClouD-161803/underleaf
cd underleaf
./install
```

With `./install`, Zed is cloned into `build/zed`, patched from `patches/zed/`, and built. If `/Applications/Zed.app` is a stock Zed, the stock app is moved to `/Applications/Zed.app.stock`. The new app is placed at `/Applications/Zed.app` with the same name, bundle identifier, settings, and `zed` command.

Run `./install --restore` while Zed is closed to delete the underleaf app and move `/Applications/Zed.app.stock` back to `/Applications/Zed.app`.

Zed's built-in updater is turned off at build time to prevent automatic updates from overwriting this build. To update, run `git pull` and `./install` again.

## Usage

When you open a folder under `~/git/overleaf/`, the PDF pane opens automatically to the right of the source. In any other folder, run `underleaf: open pdf` from the command palette.

Press `Enter` in vim normal mode in a `.tex` file to jump to the matching character in the PDF. Press `Enter` in the PDF pane to jump back to the matching character in the source. You can also double-click in either pane to make the same jump.

Every save or disk change in the paper folder starts a `latexmk` build. If a build fails, the last working PDF is kept in view. When you save with `cmd-s`, the page you edited is shown at once. Until the `latexmk` build finishes and replaces all pages, cross-references, citations, the table of contents, and page numbers may still be from the last build.

Build files are written in the paper folder. In a Git repository they are listed in `.git/info/exclude`, hence they are ignored without a change to your `.gitignore`.

When you edit a figure file under `figures/`, the pane builds and shows this figure alone. Press `cmd-alt-p` to return to the whole paper.

In a Git repository with an upstream branch, lines changed by coauthors since your last pull are marked with change bars in the PDF margin.

Build errors, unbalanced delimiters and environments, undefined references and citations, and duplicate labels appear in Zed's diagnostics panel.

With Zed's `latex` extension installed, misspelled words and errors of grammar, e.g. a doubled word, are underlined in the text of a `.tex` file while you type. Press `cmd-.` on an underlined word to choose a correction. Words are looked up in the American and British dictionaries of macOS, and sentences are read by its grammar checker, with which not every error is found. Both run on your machine, and nothing is sent over the network. Names that appear in the `.bib` files of the paper are accepted. Names of people are also accepted when they are written in full, e.g. Gabriel Melka, after an initial, or in a chain, e.g. Karush–Kuhn–Tucker. For any other word, choose "Add … to the dictionary" in the same menu. This dictionary is shared by all apps on your Mac. The preamble, tables, algorithms, and math are not checked.

Click the contrast button in the toolbar to switch the PDF pane between light and dark mode. Text and vector figures are recolored while keeping hues, and raster images keep their original colors.

## Keys

| Key | Where | Action |
|---|---|---|
| `Enter` | `.tex` (vim normal) or PDF | Jump to the matching character on the other side |
| `ctrl-w l`, `ctrl-w h` | Vim normal/visual or PDF | Focus the pane to the right or left |
| `/` | PDF | Open find |
| `g d` | PDF | Follow a reference, citation, or link under the caret |
| `ctrl-o` | PDF | Return to the previous location in the PDF |
| `v`, `y` | PDF | Toggle visual selection, copy the selection |
| `cmd-r` | PDF | Save modified paper files and recompile |
| `cmd-alt-p` | `.tex` or PDF | Return to the full paper |

## Fix on save

Mechanical fixes on save are not enabled automatically. Install Zed's `latex` extension first, then add this block to your Zed `settings.json`:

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

With this setting enabled, `underleaf fix` edits only lines you changed since the last Git commit. Trailing spaces are removed, a plain space before `\ref` or `\cite` is replaced with `~`, `\ ` is added after `e.g.` and `i.e.`, and `...` is replaced with `\dots`.

## Command line

Scripts and agents can call the `underleaf` binary directly.

```bash
/Applications/Zed.app/Contents/MacOS/underleaf status [path]
/Applications/Zed.app/Contents/MacOS/underleaf build [path]
/Applications/Zed.app/Contents/MacOS/underleaf words [path]
```

The exit code is `0` when a build succeeded and `1` when it failed.

## Scope and license

The underleaf crates and `latexmk` do not make network requests. Zed's network features (calls, sign-in, and extensions) are left unchanged.

underleaf is licensed under GPL-3.0-or-later. See [LICENSE](LICENSE).
