# underleaf

Edit TeX at UNFORESEEN SPEED.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://github.com/ClouD-161803/underleaf/releases/download/readme-gif/underleaf-dark.gif">
  <img src="https://github.com/ClouD-161803/underleaf/releases/download/readme-gif/underleaf-light.gif" alt="A LaTeX paper in Zed, with the source on the left and its PDF on the right. A citation is followed and left again, an equation is edited and saved, and the contrast and fit buttons of the PDF are pressed.">
</picture>

## A few words

Looking at the code is becoming a thing of the past. Let alone editing it manually. But there is one exception...

LaTeX.

Underleaf is a minimal, vim-first, and ridiculously fast LaTeX editor.

Major features:

- millisecond recompiles;
- full support of vim motions, including on the PDF panel;
- fast switching between source and PDF with the `Enter` key, at the CHARACTER resolution (as opposed to LINE, sorry Overleaf);
- two default zoom levels for the PDF: text width and page width (why would you need anything else?);
- support for PDF in separate window;
- dynamic switching between light and dark themes for the PDF;
- a word count.

Optionally, also:

- spell checker;
- format-on-save.

Underleaf is built on top of [Zed](https://github.com/zed-industries/zed).

## Why Zed

Zed is (was?) by far my favorite IDE (especially with the "disable AI" toggle turned ON). Unfortunately their team does not seem to want to support PDF rendering, or extensions that are _not_ themes or language servers.

You can therefore think of underleaf as a Zed "LaTeX expansion pack".

This repo does not contain the source code for Zed, which is instead fetched at install time at a fixed stable release version. Installing underleaf does NOT create a second instance of Zed on your machine, it replaces it. Therefore, if you already use Zed and want the latest updates, I would NOT recommend using this tool, as I will NOT be updating it at every new Zed release.

## Install

You need macOS on Apple silicon, [Rust](https://rust-lang.org/tools/install/) (`rustup`), and a TeX distribution with `latexmk` and `synctex`. Quit Zed before running the installer if you already have it installed on your machine. Then:

```bash
git clone https://github.com/ClouD-161803/underleaf
cd underleaf
./install
```

With `./install`, the source code for Zed is cloned into `./build/zed`, then built with underleaf on top. The new Zed app instance is placed at `/Applications/Zed.app` (the standard location, so if you already have Zed locally, it gets moved to `/Applications/Zed.app.stock`; your settings and config are carried over; to revert to your stock Zed you can always run `./install --restore`).

Zed's built-in updater is turned off at build time to prevent automatic updates from overwriting this build.

To update underleaf, run `git pull` and `./install` again.

## Setup

1. Open Zed (Spotlight, cli `zed` command, and standard double click all work);
2. You will be prompted to enter your macOS password as this is a custom app. Enter it and press "Always allow";
3. If you have never set up Zed before, you will land on an "Onboarding" page. You can import your VS Code keymaps and settings under "Base Keymap" and "Import Settings". Don't forget to toggle the "Vim Mode" switch ON.
4. Open a LaTeX project (you can always clone an Overleaf project with their [Git integration](https://docs.overleaf.com/integrations-and-add-ons/git-integration-and-github-synchronization/git-integration));
5. Run `underleaf: open pdf` from the Zed command palette (`cmd-shift-p` if you have the VS Code keymaps).

You are good to go.

6. (Optional, recommended) By default, `j` and `k` jump the whole unwrapped line (and hence the whole paragraph). You _could_ press `g j` and `g k` to jump one wrapped line at a time, at each press. Better, remap `j` and `k` to `g j` and `g k` for LaTeX and Markdown only. Run `zed: open keymap file` from the Zed command palette and add this block inside the outer `[ ]` brackets:

```json
{
  "context": "VimControl && vim_mode != operator && !menu && !(extension == md || extension == markdown || extension == tex)",
  "bindings": {
    "j": ["workspace::SendKeystrokes", "g j"],
    "k": ["workspace::SendKeystrokes", "g k"]
  }
}
```

7. (Optional, recommended) Install the Zed `latex` extension (`cmd-shift-x` with the VS Code keymaps) to enable the spell checker and format-on-save (for the latter, also add this block to your Zed `settings.json`):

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

## Navigation

- `Enter` to switch between source and PDF (double click also works);
- `ctrl-w {h, l}` to toggle focus between `left, right` panels if you just want to switch focus without the cursor jumping at the character under it;
- `cmd-s` (or equivalently `cmd-r`) to save and recompile, don't blink or you might miss it;
- `/` to open "find". Yes, in either panel;
- `g d` to follow a hyperlink... `ctrl-o` to go back;
- the rest of vim motions work as usual

For the spell checker, on an underlined word, `cmd-.` opens the spell checking menu.

## License
 
[GPL-3.0-or-later](LICENSE).
