use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

pub(super) fn fold(ch: char, mut push: impl FnMut(char, bool)) {
    if ch.is_ascii() {
        if ch == '`' {
            push('\'', false);
        } else if !ch.is_ascii_whitespace() && !ch.is_ascii_control() {
            push(ch.to_ascii_lowercase(), ch.is_ascii_uppercase());
        }
        return;
    }
    match ch {
        '\u{b4}' | '\u{a8}' | '\u{af}' | '\u{b8}' | '\u{2dc}' => return,
        '\u{2b0}'..='\u{2ff}' | '\u{ad}' | '\u{200b}'..='\u{200f}' | '\u{feff}' => return,
        '⋯' => {
            for _ in 0..3 {
                push('·', false);
            }
            return;
        }
        _ => {}
    }
    for part in ch.nfkd() {
        if is_combining_mark(part) || part.is_whitespace() || part.is_control() {
            continue;
        }
        let mapped = match part {
            '\u{2010}'..='\u{2015}' | '−' => '-',
            '‘' | '’' | '‚' | '′' | '‛' | '`' => '\'',
            '“' | '”' | '„' | '″' => '"',
            '∗' | '⋆' | '★' => '*',
            '∣' | '❘' | 'ǀ' => '|',
            '∥' => '‖',
            '○' | '∘' | '◯' => '◦',
            '∼' => '~',
            '∑' => 'σ',
            '∏' => 'π',
            '∆' => 'δ',
            '⋅' | '•' | '∙' | '●' => '·',
            '〈' | '⟨' | '‹' => '⟨',
            '〉' | '⟩' | '›' => '⟩',
            '⩽' => '≤',
            '⩾' => '≥',
            '∖' | '⧵' => '\\',
            '⁄' | '∕' => '/',
            '∶' => ':',
            'ϑ' => 'θ',
            'ϖ' => 'π',
            'ϱ' => 'ρ',
            'ς' => 'σ',
            'ı' => 'i',
            'ȷ' => 'j',
            '⟶' => '→',
            '⟵' => '←',
            '⟹' => '⇒',
            '⟺' => '⇔',
            '⟼' => '↦',
            '∅' | 'ø' | 'Ø' | '⌀' => 'ø',
            '≜' => '=',
            '□' | '■' | '◻' | '◼' | '▢' | '∎' => '□',
            other => other,
        };
        match mapped {
            'ß' => {
                push('s', false);
                push('s', false);
            }
            'æ' | 'Æ' => {
                push('a', mapped == 'Æ');
                push('e', mapped == 'Æ');
            }
            'œ' | 'Œ' => {
                push('o', mapped == 'Œ');
                push('e', mapped == 'Œ');
            }
            _ => {
                let upper = mapped.is_uppercase();
                let lower = mapped.to_lowercase().next().unwrap_or(mapped);
                push(if lower == 'ς' { 'σ' } else { lower }, upper);
            }
        }
    }
}

pub(super) fn symbol(name: &str) -> Option<&'static str> {
    Some(match name {
        "alpha" => "α",
        "beta" => "β",
        "gamma" => "γ",
        "delta" => "δ",
        "epsilon" | "varepsilon" => "ε",
        "zeta" => "ζ",
        "eta" => "η",
        "theta" | "vartheta" => "θ",
        "iota" => "ι",
        "kappa" | "varkappa" => "κ",
        "lambda" => "λ",
        "mu" => "μ",
        "nu" => "ν",
        "xi" => "ξ",
        "pi" | "varpi" => "π",
        "rho" | "varrho" => "ρ",
        "sigma" | "varsigma" => "σ",
        "tau" => "τ",
        "upsilon" => "υ",
        "phi" | "varphi" => "φ",
        "chi" => "χ",
        "psi" => "ψ",
        "omega" => "ω",
        "Gamma" | "varGamma" => "Γ",
        "Delta" | "varDelta" | "triangle" | "bigtriangleup" => "Δ",
        "Theta" | "varTheta" => "Θ",
        "Lambda" | "varLambda" => "Λ",
        "Xi" | "varXi" => "Ξ",
        "Pi" | "varPi" => "Π",
        "Sigma" | "varSigma" => "Σ",
        "Upsilon" | "varUpsilon" => "Υ",
        "Phi" | "varPhi" => "Φ",
        "Psi" | "varPsi" => "Ψ",
        "Omega" | "varOmega" => "Ω",
        "sum" => "∑",
        "prod" => "∏",
        "coprod" => "∐",
        "int" | "smallint" => "∫",
        "iint" => "∬",
        "iiint" => "∭",
        "oint" => "∮",
        "partial" => "∂",
        "nabla" => "∇",
        "infty" => "∞",
        "ell" => "ℓ",
        "hbar" | "hslash" => "ℏ",
        "Re" => "ℜ",
        "Im" => "ℑ",
        "wp" => "℘",
        "aleph" => "ℵ",
        "imath" | "i" => "i",
        "jmath" | "j" => "j",
        "emptyset" | "varnothing" => "∅",
        "forall" => "∀",
        "exists" => "∃",
        "nexists" => "∄",
        "neg" | "lnot" => "¬",
        "top" | "intercal" => "⊤",
        "bot" | "perp" => "⊥",
        "angle" => "∠",
        "le" | "leq" | "leqslant" => "≤",
        "ge" | "geq" | "geqslant" => "≥",
        "ne" | "neq" => "=",
        "ll" => "≪",
        "gg" => "≫",
        "lt" => "<",
        "gt" => ">",
        "equiv" => "≡",
        "sim" | "thicksim" => "∼",
        "simeq" => "≃",
        "approx" | "thickapprox" => "≈",
        "cong" => "≅",
        "propto" | "varpropto" => "∝",
        "asymp" => "≍",
        "doteq" => "≐",
        "triangleq" => "≜",
        "prec" => "≺",
        "succ" => "≻",
        "preceq" | "preccurlyeq" => "⪯",
        "succeq" | "succcurlyeq" => "⪰",
        "in" => "∈",
        "notin" => "∉",
        "ni" | "owns" => "∋",
        "subset" => "⊂",
        "supset" => "⊃",
        "subseteq" | "subseteqq" => "⊆",
        "supseteq" | "supseteqq" => "⊇",
        "subsetneq" => "⊊",
        "supsetneq" => "⊋",
        "sqsubseteq" => "⊑",
        "sqsupseteq" => "⊒",
        "cup" | "bigcup" => "∪",
        "cap" | "bigcap" => "∩",
        "setminus" | "smallsetminus" | "backslash" | "textbackslash" => "\\",
        "uplus" | "biguplus" => "⊎",
        "sqcup" | "bigsqcup" => "⊔",
        "sqcap" => "⊓",
        "wedge" | "land" | "bigwedge" => "∧",
        "vee" | "lor" | "bigvee" => "∨",
        "pm" => "±",
        "mp" => "∓",
        "times" => "×",
        "div" => "÷",
        "cdot" | "cdotp" | "bullet" | "textbullet" | "textperiodcentered" => "⋅",
        "ast" | "star" | "bigstar" | "textasteriskcentered" => "∗",
        "circ" | "bigcirc" => "◦",
        "oplus" | "bigoplus" => "⊕",
        "ominus" => "⊖",
        "otimes" | "bigotimes" => "⊗",
        "odot" | "bigodot" => "⊙",
        "oslash" => "⊘",
        "to" | "rightarrow" | "longrightarrow" | "textrightarrow" => "→",
        "gets" | "leftarrow" | "longleftarrow" => "←",
        "leftrightarrow" | "longleftrightarrow" => "↔",
        "Rightarrow" | "Longrightarrow" | "implies" => "⇒",
        "Leftarrow" | "Longleftarrow" | "impliedby" => "⇐",
        "Leftrightarrow" | "Longleftrightarrow" | "iff" => "⇔",
        "mapsto" | "longmapsto" => "↦",
        "uparrow" => "↑",
        "downarrow" => "↓",
        "updownarrow" => "↕",
        "Uparrow" => "⇑",
        "Downarrow" => "⇓",
        "nearrow" => "↗",
        "searrow" => "↘",
        "swarrow" => "↙",
        "nwarrow" => "↖",
        "hookrightarrow" => "↪",
        "rightharpoonup" => "⇀",
        "rightleftharpoons" => "⇌",
        "rightrightarrows" => "⇉",
        "leadsto" | "rightsquigarrow" => "⇝",
        "langle" => "⟨",
        "rangle" => "⟩",
        "lvert" | "rvert" | "vert" | "mid" | "textbar" | "shortmid" => "|",
        "lVert" | "rVert" | "Vert" | "|" | "parallel" => "‖",
        "lfloor" => "⌊",
        "rfloor" => "⌋",
        "lceil" => "⌈",
        "rceil" => "⌉",
        "lbrace" | "{" | "textbraceleft" => "{",
        "rbrace" | "}" | "textbraceright" => "}",
        "lbrack" => "[",
        "rbrack" => "]",
        "vdash" => "⊢",
        "dashv" => "⊣",
        "models" | "vDash" => "⊨",
        "prime" => "′",
        "dagger" | "dag" | "textdagger" => "†",
        "ddagger" | "ddag" | "textdaggerdbl" => "‡",
        "dots" | "ldots" | "dotsc" | "dotso" | "textellipsis" => "...",
        "cdots" | "dotsb" | "dotsm" | "dotsi" => "···",
        "vdots" => "⋮",
        "ddots" => "⋱",
        "therefore" => "∴",
        "because" => "∵",
        "colon" | "vcentcolon" => ":",
        "coloneqq" | "coloneq" | "defeq" => ":=",
        "eqqcolon" => "=:",
        "surd" | "sqrt" => "√",
        "square" | "Box" | "blacksquare" | "qedsymbol" | "qed" => "□",
        "lozenge" | "Diamond" | "diamond" => "⋄",
        "clubsuit" => "♣",
        "checkmark" => "✓",
        "complement" => "∁",
        "ltimes" => "⋉",
        "rtimes" => "⋊",
        "rightarrowtail" => "↣",
        "twoheadrightarrow" => "↠",
        "lesssim" => "≲",
        "gtrsim" => "≳",
        "lessgtr" => "≶",
        "arccos" => "arccos",
        "arcsin" => "arcsin",
        "arctan" => "arctan",
        "arg" => "arg",
        "cos" => "cos",
        "cosh" => "cosh",
        "cot" => "cot",
        "csc" => "csc",
        "deg" => "deg",
        "det" => "det",
        "dim" => "dim",
        "exp" => "exp",
        "gcd" => "gcd",
        "hom" => "hom",
        "inf" => "inf",
        "ker" => "ker",
        "lg" => "lg",
        "lim" | "varlim" => "lim",
        "liminf" => "liminf",
        "limsup" => "limsup",
        "ln" => "ln",
        "log" => "log",
        "max" => "max",
        "min" => "min",
        "Pr" => "Pr",
        "sec" => "sec",
        "sin" => "sin",
        "sinh" => "sinh",
        "sup" => "sup",
        "tan" => "tan",
        "tanh" => "tanh",
        "bmod" | "pmod" | "mod" => "mod",
        "TeX" => "TEX",
        "LaTeX" => "LATEX",
        "LaTeXe" => "LATEX2ε",
        "S" | "textsection" => "§",
        "P" | "textparagraph" => "¶",
        "copyright" | "textcopyright" => "©",
        "textregistered" => "®",
        "texttrademark" => "™",
        "pounds" | "textsterling" => "£",
        "euro" | "texteuro" => "€",
        "degree" | "textdegree" => "°",
        "ss" => "ß",
        "ae" => "æ",
        "AE" => "Æ",
        "oe" => "œ",
        "OE" => "Œ",
        "o" => "ø",
        "O" => "Ø",
        "l" => "ł",
        "L" => "Ł",
        "aa" => "å",
        "AA" => "Å",
        "dh" => "ð",
        "DH" => "Ð",
        "th" => "þ",
        "TH" => "Þ",
        "textendash" | "textemdash" => "-",
        "textquoteleft" | "textquoteright" | "textquotesingle" | "lq" | "rq" => "'",
        "textquotedblleft" | "textquotedblright" | "textquotedbl" => "\"",
        "textasciitilde" => "∼",
        "textless" => "<",
        "textgreater" => ">",
        "textunderscore" | "_" => "_",
        "%" => "%",
        "&" => "&",
        "#" => "#",
        "$" | "textdollar" => "$",
        "leftarrowtail" => "↢",
        _ => return None,
    })
}

pub(super) fn hidden(name: &str) -> Option<&'static str> {
    Some(match name {
        "label" | "vspace" | "hspace" | "bibliographystyle" | "bibliography" | "addbibresource"
        | "usetikzlibrary" | "pagestyle" | "thispagestyle" | "color" | "input" | "include"
        | "pagenumbering" | "graphicspath" | "hypersetup" | "pgfplotsset" | "tikzset"
        | "captionsetup" | "allowdisplaybreaks" | "nocite" | "bibliographyunit" | "includeonly"
        | "hyphenation" | "geometry" | "theoremstyle" | "vskip" | "hskip" | "stepcounter"
        | "refstepcounter" | "usecounter" | "phantom" | "hphantom" | "vphantom" | "href"
        | "hypertarget" | "hyperlink" | "colorbox" | "scalebox" | "selectlanguage" | "ead"
        | "mathversion" | "fontfamily" | "fontseries" | "fontshape" | "urlstyle" | "cline"
        | "index" | "glsreset" | "pdfbookmark" | "bibinfo" | "bibfield" | "foreignlanguage"
        | "crefalias" | "setlist" | "sisetup" | "lstset" | "setminted" | "usemintedstyle"
        | "excludecomment" | "includecomment" | "tikzexternalize" | "newcounter" | "newlength" => {
            "oh"
        }
        "textcolor"
        | "documentclass"
        | "usepackage"
        | "RequirePackage"
        | "includegraphics"
        | "includestandalone"
        | "includepdf"
        | "ProvidesPackage"
        | "PassOptionsToPackage"
        | "bibitem"
        | "natexlab" => "oh",
        "setlength" | "addtolength" | "setcounter" | "addtocounter" | "multicolumn"
        | "fcolorbox" | "resizebox" | "fontsize" | "numberwithin" | "counterwithin"
        | "labelformat" | "colorlet" | "addtocontents" => "ohh",
        "definecolor" | "addcontentsline" | "crefname" | "Crefname" => "hhh",
        "newtheorem" => "hoho",
        "DeclareMathSymbol" => "hhhh",
        "rule" => "ohh",
        "raisebox" => "hoo",
        "parbox" => "oooh",
        "rotatebox" => "oh",
        "multirow" => "ohoh",
        "makebox" | "framebox" | "section" | "subsection" | "subsubsection" | "paragraph"
        | "subparagraph" | "chapter" | "part" | "caption" | "footnote" | "footnotetext"
        | "hyperref" | "\\" | "linebreak" | "nolinebreak" | "pagebreak" | "nopagebreak"
        | "sqrt" | "todo" | "centering" | "author" | "title" | "address" | "institute"
        | "affil" | "listoftodos" | "thanks" | "footnotemark" | "printbibliography" => "oo",
        "cmidrule" | "specialrule" => "ph",
        "addlinespace" | "midrule" | "toprule" | "bottomrule" => "o",
        _ => return None,
    })
}

pub(super) fn environment(name: &str) -> &'static str {
    match name {
        "tabular" | "array" | "longtable" | "supertabular" => "oh",
        "tabular*" | "tabularx" | "tabulary" => "hoh",
        "minipage" => "oooh",
        "wrapfigure" | "wraptable" => "ohoh",
        "figure" | "figure*" | "table" | "table*" | "algorithm" | "algorithm*" | "algorithmic"
        | "enumerate" | "itemize" | "description" | "tikzpicture" | "axis" | "groupplot"
        | "semilogyaxis" | "semilogxaxis" | "loglogaxis" | "aligned" | "gathered" | "split"
        | "listing" | "scope" | "matrix" | "tcolorbox" | "mdframed" => "o",
        "thebibliography" | "alignat" | "alignat*" | "multicols" | "adjustbox" | "spacing"
        | "frame" | "otherlanguage" | "adjustwidth" => "oh",
        "subfigure" | "subtable" => "ooh",
        _ => "",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn folded(text: &str) -> String {
        let mut out = String::new();
        for ch in text.chars() {
            fold(ch, |ch, _| out.push(ch));
        }
        out
    }

    #[test]
    fn a_command_and_its_glyph_fold_to_the_same_character() {
        for (name, glyph) in [
            ("circ", "\u{25cb}"),
            ("circ", "\u{2218}"),
            ("star", "\u{22c6}"),
            ("sum", "\u{2211}"),
            ("Delta", "\u{2206}"),
            ("cdot", "\u{22c5}"),
        ] {
            assert_eq!(folded(symbol(name).unwrap()), folded(glyph), "{name}");
        }
    }
}
