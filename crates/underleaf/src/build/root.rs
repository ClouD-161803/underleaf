use super::Target;
use super::source::{Command, clean, code, commands, home, read, real};
use std::collections::HashSet;
use std::path::{Path, PathBuf};

const TEX: &[&str] = &["tex"];
const IMAGE: &[&str] = &["pdf", "png", "jpg", "jpeg", "eps", "svg"];
const FIGURE_FOLDERS: &[&str] = &[
    "fig", "figs", "figure", "figures", "tikz", "img", "images", "plots", "diagrams", "graphics",
];
const READS: &[&str] = &[
    "input", "include", "subfile", "subfileinclude", "includestandalone", "InputIfFileExists",
    "loadglsentries", "import", "subimport", "inputfrom", "subinputfrom", "includefrom",
    "subincludefrom", "bibliography", "addbibresource", "addglobalbib", "bibliographystyle",
    "usepackage", "RequirePackage", "documentclass", "LoadClass", "includegraphics", "includesvg",
    "begin", "lstinputlisting", "verbatiminput", "inputminted", "graphicspath",
];

fn resolve(folder: &Path, name: &str, extensions: &[&str]) -> Option<PathBuf> {
    let name = name.trim().trim_matches('"');
    if name.is_empty() {
        return None;
    }
    let plain = clean(&folder.join(name));
    let with = extensions.iter().map(|extension| {
        let mut path = plain.clone().into_os_string();
        path.push(".");
        path.push(extension);
        PathBuf::from(path)
    });
    std::iter::once(plain.clone()).chain(with).find(|path| path.is_file())
}

fn reads(command: &Command, root: &Path, here: &Path, graphics: &[PathBuf]) -> Vec<PathBuf> {
    let Some(first) = command.args.first() else { return Vec::new() };
    let list = |extension: &str| -> Vec<PathBuf> {
        first.split(',').filter_map(|name| resolve(root, name, &[extension])).collect()
    };
    match command.name.as_str() {
        "import" | "inputfrom" | "includefrom" | "subimport" | "subinputfrom" | "subincludefrom" => {
            let base = if command.name.starts_with("sub") { here } else { root };
            let file = command.args.get(1).and_then(|file| resolve(&base.join(first), file, TEX));
            file.into_iter().collect()
        }
        "bibliography" | "addbibresource" | "addglobalbib" => list("bib"),
        "bibliographystyle" => list("bst"),
        "usepackage" | "RequirePackage" => list("sty"),
        "documentclass" | "LoadClass" => list("cls"),
        "includegraphics" | "includesvg" | "begin" | "includestandalone" => {
            let name = match command.name.as_str() {
                "begin" if first == "overpic" => command.args.get(1),
                "begin" => None,
                _ => Some(first),
            };
            let Some(name) = name else { return Vec::new() };
            let mut out = Vec::new();
            for folder in graphics {
                let image = resolve(folder, name, IMAGE);
                let source = match &image {
                    Some(image) => Some(image.with_extension("tex")).filter(|path| path.is_file()),
                    None => resolve(folder, name, TEX),
                };
                out.extend(image);
                out.extend(source);
            }
            out
        }
        "inputminted" => command.args.get(1).and_then(|file| resolve(root, file, &[])).into_iter().collect(),
        "graphicspath" => Vec::new(),
        _ => resolve(root, first, TEX).or_else(|| resolve(here, first, TEX)).into_iter().collect(),
    }
}

pub fn members(root: &Path) -> Vec<PathBuf> {
    let root = clean(root);
    let folder = root.parent().unwrap_or(Path::new("/")).to_path_buf();
    let mut graphics = vec![folder.clone()];
    let mut seen = HashSet::from([root.clone()]);
    let mut out = vec![root];
    let mut at = 0;
    while at < out.len() {
        let path = out[at].clone();
        at += 1;
        let extension = path.extension().and_then(|extension| extension.to_str()).unwrap_or("");
        if !matches!(extension, "tex" | "sty" | "cls" | "ltx") {
            continue;
        }
        let Some(text) = read(&path) else { continue };
        let here = path.parent().unwrap_or(&folder).to_path_buf();
        for command in commands(&code(&text), READS) {
            if command.name == "graphicspath" {
                let inner = command.args.first().map(String::as_str).unwrap_or("");
                graphics.extend(inner.split(['{', '}']).filter(|part| !part.trim().is_empty()).map(|part| folder.join(part)));
                continue;
            }
            for file in reads(&command, &folder, &here, &graphics) {
                if seen.insert(file.clone()) {
                    out.push(file);
                }
            }
        }
    }
    out
}

pub fn class(text: &str) -> Option<Command> {
    commands(&code(text), &["documentclass", "documentstyle"]).into_iter().find(|command| !command.args.is_empty())
}

fn is_tex(path: &Path) -> bool {
    path.extension().is_some_and(|extension| extension == "tex" || extension == "ltx")
}

fn candidates(folder: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(folder) else { return Vec::new() };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| is_tex(path) && path.is_file())
        .filter(|path| read(path).and_then(|text| class(&text)).is_some_and(|class| class.args[0].trim() != "subfiles"))
        .collect();
    out.sort_by_key(|path| rank(path));
    out
}

fn rank(path: &Path) -> (u8, String) {
    let stem = path.file_stem().unwrap_or_default().to_string_lossy().to_lowercase();
    let folder = path.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().to_lowercase();
    let rank = match stem.as_str() {
        "main" => 0,
        "paper" => 1,
        stem if stem == folder => 2,
        stem if ["paper", "main", "article", "thesis", "report"].iter().any(|word| stem.contains(word)) => 3,
        _ => 4,
    };
    (rank, stem)
}

fn magic(path: &Path, text: &str) -> Option<PathBuf> {
    let folder = path.parent()?;
    for line in text.lines().take(20) {
        let Some(rest) = line.trim_start().strip_prefix('%') else { continue };
        let rest = rest.trim_start_matches(['%', ' ', '\t']);
        let lower = rest.to_ascii_lowercase();
        if !lower.starts_with("!tex root") && !lower.starts_with("! tex root") {
            continue;
        }
        let (_, name) = rest.split_once('=')?;
        return resolve(folder, name, TEX);
    }
    None
}

fn defaults(folder: &Path) -> Vec<PathBuf> {
    let Some(text) = latexmkrc(folder).and_then(|path| read(&path)) else { return Vec::new() };
    for line in text.lines() {
        let line = line.split('#').next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("@default_files") else { continue };
        let names = rest.split(['\'', '"']).skip(1).step_by(2);
        return names.filter_map(|name| resolve(folder, name, TEX)).collect();
    }
    Vec::new()
}

pub fn latexmkrc(folder: &Path) -> Option<PathBuf> {
    ["latexmkrc", ".latexmkrc"].iter().map(|name| folder.join(name)).find(|path| path.is_file())
}

pub fn ancestors(folder: &Path) -> Vec<PathBuf> {
    let home = home().map(|home| real(&home));
    let mut out = Vec::new();
    for folder in folder.ancestors().take(6) {
        if home.as_ref() == Some(&real(folder)) || folder.parent().is_none() {
            break;
        }
        out.push(folder.to_path_buf());
        if folder.join(".git").exists() {
            break;
        }
    }
    out
}

fn choose(roots: &[PathBuf], shown: Option<&Path>) -> Option<PathBuf> {
    let shown = shown.map(real);
    roots.iter().find(|root| Some(real(root)) == shown).or(roots.first()).cloned()
}

fn under(folder: &Path, path: &Path) -> Option<PathBuf> {
    let path = clean(path);
    if path.starts_with(folder) {
        return Some(path);
    }
    real(&path).strip_prefix(real(folder)).ok().map(|rest| folder.join(rest))
}

fn in_folder(folder: &Path, shown: Option<&Path>, depth: usize) -> Option<PathBuf> {
    if let Some(shown) = shown.and_then(|shown| under(folder, shown)).filter(|shown| shown.is_file()) {
        return Some(shown);
    }
    if let Some(root) = defaults(folder).into_iter().next() {
        return Some(root);
    }
    let found = candidates(folder);
    let used: HashSet<PathBuf> = found.iter().flat_map(|root| members(root).into_iter().skip(1)).collect();
    if let Some(root) = found.iter().find(|root| !used.contains(*root)).or(found.first()) {
        return Some(root.clone());
    }
    if depth == 0 {
        return None;
    }
    let mut folders: Vec<PathBuf> = std::fs::read_dir(folder)
        .ok()?
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.is_dir() && !path.file_name().unwrap_or_default().to_string_lossy().starts_with('.'))
        .collect();
    folders.sort();
    folders.iter().find_map(|folder| in_folder(folder, None, depth - 1))
}

pub fn find_root(path: &Path, shown: Option<&Path>) -> Option<PathBuf> {
    let path = clean(path);
    if path.is_dir() {
        let below = in_folder(&path, shown, 2);
        return below.or_else(|| ancestors(&path).iter().skip(1).find_map(|folder| in_folder(folder, shown, 0)));
    }
    let text = if is_tex(&path) { read(&path).unwrap_or_default() } else { String::new() };
    if let Some(root) = magic(&path, &text) {
        return Some(root);
    }
    let folder = path.parent()?;
    let own = class(&text);
    if let Some(main) = own.as_ref().filter(|class| class.args[0].trim() == "subfiles")
        && let Some(root) = resolve(folder, &main.option, TEX)
    {
        return Some(root);
    }
    let above = ancestors(folder);
    let actual = real(&path);
    let uses = |root: &PathBuf| real(root) != actual && members(root).iter().any(|member| real(member) == actual);
    let mut nearest = Vec::new();
    for folder in &above {
        let found = candidates(folder);
        let users: Vec<PathBuf> = found.iter().filter(|root| uses(root)).cloned().collect();
        if !users.is_empty() {
            return choose(&users, shown);
        }
        if nearest.is_empty() {
            nearest = found;
        }
    }
    if own.is_some() {
        return Some(path);
    }
    let beside = |shown: PathBuf| {
        let mut paths = above.iter().map(|folder| folder.join(shown.file_name().unwrap_or_default()));
        paths.find(|path| real(path) == real(&shown))
    };
    if let Some(shown) = shown.map(clean).and_then(beside) {
        return Some(shown);
    }
    above.iter().find_map(|folder| defaults(folder).into_iter().next()).or_else(|| choose(&nearest, shown))
}

pub fn figure(path: &Path, root: &Path) -> Option<Target> {
    let path = clean(path);
    let root = clean(root);
    if path == root || !is_tex(&path) {
        return None;
    }
    let folder = root.parent()?;
    let inside = path.parent()?.strip_prefix(folder).unwrap_or(Path::new(path.parent()?.file_name()?));
    let named = inside.components().any(|part| {
        FIGURE_FOLDERS.contains(&part.as_os_str().to_string_lossy().to_lowercase().as_str())
    });
    if !named {
        return None;
    }
    let text = code(&read(&path)?);
    let drawn = class(&text).is_some() || !commands(&text, &["begin", "includegraphics", "tikz"]).is_empty();
    drawn.then(|| Target { figure: Some(path), ..super::paper(&root) })
}

pub fn name(root: &Path) -> String {
    let folder = real(root).parent().map(Path::to_path_buf).unwrap_or_default();
    let mut hash = 0xcbf29ce484222325u64;
    for byte in folder.as_os_str().as_encoded_bytes() {
        hash = (hash ^ *byte as u64).wrapping_mul(0x100000001b3);
    }
    let name = plain(&folder.file_name().unwrap_or_default().to_string_lossy());
    format!("{name}-{:08x}", hash as u32 ^ (hash >> 32) as u32)
}

pub fn plain(name: &str) -> String {
    name.chars().map(|c| if c.is_ascii_alphanumeric() || "._-".contains(c) { c } else { '-' }).collect()
}
