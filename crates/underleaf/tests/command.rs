use std::process::Command;

#[test]
fn errors_are_json_when_asked() {
    let folder = std::env::temp_dir().join(format!("underleaf-command-{}", std::process::id()));
    std::fs::create_dir_all(folder.join("p")).unwrap();
    std::fs::create_dir_all(folder.join("none")).unwrap();
    std::fs::write(folder.join("p/main.tex"), "\\documentclass{article}\n\\begin{document}\nx\n\\end{document}\n").unwrap();
    let run = |name: &str, args: &[&str]| {
        let mut command = Command::new(env!("CARGO_BIN_EXE_underleaf"));
        command.arg("status").arg(folder.join(name)).args(args).env("UNDERLEAF_CACHE", folder.join("cache"));
        command.output().unwrap()
    };
    let outputs = ["p", "none"].map(|name| (run(name, &["--json"]), run(name, &[])));
    std::fs::remove_dir_all(&folder).unwrap();
    for (json, plain) in outputs {
        let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
        assert_eq!(value["error"].as_str().unwrap(), String::from_utf8(plain.stderr).unwrap().trim());
        assert!(plain.stdout.is_empty());
        assert_eq!((json.status.code(), plain.status.code()), (Some(2), Some(2)));
    }
}
