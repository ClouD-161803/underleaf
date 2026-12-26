# underleaf

underleaf is Zed `v1.33.0` with the patch in `patches/zed/`, in which a PDF pane for LaTeX is added. The library `crates/underleaf` does not depend on gpui and is tested alone. The pane `crates/underleaf_pane` is built only inside the source tree of Zed, which is checked out to `build/zed`.

Verify: bin/check
