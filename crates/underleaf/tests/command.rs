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

fn command(folder: &std::path::Path, args: &[&str], input: &str) -> std::process::Output {
    use std::io::Write;
    use std::process::Stdio;
    let mut child = Command::new(env!("CARGO_BIN_EXE_underleaf"))
        .args(args)
        .current_dir(folder)
        .env("UNDERLEAF_CACHE", folder.join("cache"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let _ = child.stdin.take().unwrap().write_all(input.as_bytes());
    child.wait_with_output().unwrap()
}

#[test]
fn fix_writes_the_whole_buffer() {
    let folder = std::env::temp_dir().join(format!("underleaf-fix-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("tide.tex"), "Low ..., high\n").unwrap();
    let git = |args: &[&str]| {
        let identity = ["-c", "user.name=Test", "-c", "user.email=test@example.invalid", "-c", "commit.gpgsign=false"];
        assert!(Command::new("git").current_dir(&folder).args(identity).args(args).output().unwrap().status.success());
    };
    git(&["init"]);
    git(&["add", "tide.tex"]);
    git(&["commit", "-m", "change"]);
    let buffer = "Low ..., high\nHigh ..., low   \n";
    let new = command(&folder, &["fix", "--file", "tide.tex"], buffer);
    let missing = command(&folder, &["fix", "--file", "Untitled"], buffer);
    let usage = command(&folder, &["fix"], buffer);
    let cached = std::fs::read_dir(folder.join("cache/fixes")).unwrap().count();
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!((new.status.code(), new.stdout.as_slice()), (Some(0), "Low ..., high\nHigh \\dots, low\n".as_bytes()));
    assert_eq!((missing.status.code(), missing.stdout.as_slice()), (Some(0), buffer.as_bytes()));
    assert_eq!((usage.status.code(), usage.stdout.len()), (Some(64), 0));
    assert_eq!(cached, 2);
}

#[test]
fn words_of_a_paper_are_counted() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../testdocs/paper");
    let plain = command(&folder, &["words"], "");
    assert_eq!(String::from_utf8(plain.stdout).unwrap(), "words 2018\n");
    let json = command(&folder, &["words", "sections/dynamics.tex", "--json"], "");
    let value: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(
        (value["words"].as_u64(), value["body"].as_u64(), value["appendix"].as_u64()),
        (Some(2018), Some(2018), Some(0))
    );
    assert_eq!(value["files"].as_array().unwrap().len(), 6);
    assert!(value["root"].as_str().unwrap().ends_with("main.tex"));
}

#[test]
fn help_is_printed_on_stdout() {
    let folder = std::env::temp_dir();
    let wrong = command(&folder, &["none"], "");
    assert_eq!((wrong.status.code(), wrong.stdout.len()), (Some(64), 0));
    for flag in ["-h", "--help"] {
        let help = command(&folder, &[flag], "");
        assert_eq!((help.status.code(), help.stderr.len()), (Some(0), 0));
        assert_eq!(help.stdout, wrong.stderr);
    }
}

#[test]
fn a_git_that_hangs_or_fails_leaves_the_buffer_unchanged() {
    use std::io::Write;
    use std::os::unix::fs::PermissionsExt;
    use std::process::Stdio;
    let folder = std::env::temp_dir().join(format!("underleaf-git-{}", std::process::id()));
    let buffer = "Low ..., high   \n";
    let run = |name: &str, script: Option<&str>| {
        let bin = folder.join(name);
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(folder.join("tide.tex"), "One\n").unwrap();
        if let Some(script) = script {
            std::fs::write(bin.join("git"), script).unwrap();
            std::fs::set_permissions(bin.join("git"), PermissionsExt::from_mode(0o755)).unwrap();
        }
        let start = std::time::Instant::now();
        let mut child = Command::new(env!("CARGO_BIN_EXE_underleaf"))
            .args(["fix", "--file", "tide.tex"])
            .current_dir(&folder)
            .env("PATH", &bin)
            .env("UNDERLEAF_CACHE", folder.join("cache"))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        child.stdin.take().unwrap().write_all(buffer.as_bytes()).unwrap();
        let output = child.wait_with_output().unwrap();
        assert_eq!((output.status.code(), output.stdout.as_slice()), (Some(0), buffer.as_bytes()), "{name}");
        start.elapsed()
    };
    run("missing", None);
    run("failing", Some("#!/bin/sh\nexit 1\n"));
    let time = run("hanging", Some("#!/bin/sh\necho $$ > \"$0.pid\"\nexec /bin/sleep 12\n"));
    let child = run("child", Some("#!/bin/sh\n/bin/sleep 12 &\necho $! > \"$0.pid\"\nwait\n"));
    let real = Command::new("/bin/sh").args(["-c", "command -v git"]).output().unwrap().stdout;
    let real = String::from_utf8(real).unwrap();
    let init = Command::new(real.trim()).arg("-C").arg(&folder).args(["init", "-q"]).status().unwrap();
    let add = Command::new(real.trim()).arg("-C").arg(&folder).args(["add", "tide.tex"]).status().unwrap();
    assert!(init.success() && add.success());
    let script = "#!/bin/sh\ncase \"$*\" in\n*cat-file*) echo $$ > \"$0.pid\"; exec /bin/sleep 12 ;;\nesac\n";
    let late = run("late", Some(&format!("{script}exec '{}' \"$@\"\n", real.trim())));
    let alive = |name: &str| {
        let pid = std::fs::read_to_string(folder.join(name).join("git.pid")).unwrap();
        let end = std::time::Instant::now() + std::time::Duration::from_secs(2);
        while Command::new("/bin/kill").args(["-0", pid.trim()]).output().unwrap().status.success() {
            if std::time::Instant::now() > end {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        false
    };
    let alive = ["hanging", "child", "late"].map(alive);
    std::fs::remove_dir_all(&folder).unwrap();
    assert_eq!(alive, [false; 3]);
    assert!([time, child, late].iter().all(|time| time.as_secs() < 8), "{time:?} {child:?} {late:?}");
}
