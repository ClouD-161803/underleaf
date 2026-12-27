# Public test documents

This directory contains original public LaTeX documents used by the automated tests of underleaf for rendering, text extraction, SyncTeX synchronization, `latexmk` builds, log parsing, and fix-on-save rewrites.

## Documents

| Document | Purpose |
|---|---|
| `paper/main.tex` | Seven-page `pdflatex` and `bibtex` paper on ocean tides with `\input` sections (`sections/`) and `refs.bib`. Includes ligatures, accented words, math (`align`, matrix, sums, integrals, fractions), cross-references, citations, a table, footnotes, lists, internal links, a URL, a TikZ diagram (`figures/diagram.tex`), and a generated JPEG image (`figures/photo.jpg`). |
| `broken/undefined-ref/main.tex` | Single undefined reference warning for log-parser tests. |
| `broken/undefined-cite/main.tex` | Single undefined citation warning for log-parser tests. |
| `broken/duplicate-label/main.tex` | Single duplicate label warning for log-parser tests. |
| `broken/env-mismatch/main.tex` | Single mismatched environment error (`\begin{itemize}` closed by `\end{enumerate}`) for log-parser tests. |
| `broken/missing-brace/main.tex` | Single unclosed brace error (runaway argument to `\textbf`) for log-parser tests. |
| `broken/undefined-cmd-child/main.tex` | Single undefined control sequence error inside an `\input` child file (`child.tex`) for child-file diagnostic routing. |
| `broken/bad-bib/main.tex` | Single BibTeX syntax error in `refs.bib` (missing comma between fields) for bibliography failure parsing. |
| `fix/spacing/` | `before.tex` and `after.tex` pair for removing trailing spaces and replacing a plain space with `~` before `\ref` and `\cite`, while leaving already tied or unspaced commands unchanged. |
| `fix/punctuation/` | `before.tex` and `after.tex` pair for `\ ` after `e.g.` and `i.e.` followed by a space, and `...` to `\dots`. |
| `fix/unchanged/` | Identical `before.tex` and `after.tex` pair with already formatted text, a comment line, a `verbatim` block, a URL, and dots in a file path. |
| `fix/combined/` | `before.tex` and `after.tex` pair combining all fix-on-save rules and protected regions in one document. |

## Expected findings in `broken/`

| Document | File | Line | Kind | Expected log message |
|---|---|---|---|---|
| `broken/undefined-ref/` | `main.tex` | 7 | warning | `LaTeX Warning: Reference 'sec:missing' on page 1 undefined on input line 7.` |
| `broken/undefined-cite/` | `main.tex` | 7 | warning | `LaTeX Warning: Citation 'missing2026' on page 1 undefined on input line 7.` |
| `broken/duplicate-label/` | `main.tex` | 5, 9 | warning | `LaTeX Warning: Label 'sec:tide' multiply defined.` |
| `broken/env-mismatch/` | `main.tex` | 8 | error | `./main.tex:8: LaTeX Error: \begin{itemize} on input line 5 ended by \end{enumerate}.` |
| `broken/missing-brace/` | `main.tex` | 5 | error | `! File ended while scanning use of \textbf .` (after `Runaway argument?`) |
| `broken/undefined-cmd-child/` | `child.tex` | 3 | error | `./child.tex:3: Undefined control sequence.` |
| `broken/bad-bib/` | `refs.bib` | 6 | error | `I was expecting a ',' or a '}'---line 6 of file refs.bib` (in `main.blg`) |

Note that LaTeX writes backtick-apostrophe quotes around names in warning lines (such as `` `sec:missing' ``), and that `duplicate-label` and `missing-brace` are reported by `pdflatex` without a file-line prefix.
