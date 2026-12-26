# underleaf

underleaf puts the PDF of a LaTeX paper in a pane inside the Zed editor, beside the source, so that a separate PDF viewer is not needed. It works offline.

## Install

```bash
git clone https://github.com/ClouD-161803/underleaf
cd underleaf
./install
```

This needs macOS on Apple silicon, Rust (rustup), and a TeX distribution with latexmk and synctex. The script replaces `/Applications/Zed.app` and keeps the stock app as a backup. The first build takes about 15 minutes.

## Keys

| Key | Where | What |
|---|---|---|
| Enter | source and PDF | jump to the same character on the other side |
| ctrl-w l, ctrl-w h | anywhere | focus the PDF pane, focus the source |
| vim motions | PDF | move the caret |
