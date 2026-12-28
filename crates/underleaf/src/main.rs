use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::LazyLock;
use underleaf::build::{self, Cancel, Options, Outcome};
use underleaf::{shield, spell, tex};

const USAGE: &str = "usage: underleaf status [path] [--json]
       underleaf build [path] [--json] [--stop-at-first-error]
       underleaf fix --file <path>          (reads stdin, writes stdout)
       underleaf words [path] [--json]
       underleaf spell                      (language server on stdin and stdout)";
const NO_ROOT: &str = "A LaTeX root document was not found at this path.";
const RUNNING: &str = "A build is already running and has not finished yet.";
const NOT_BUILT: &str = "This paper has not been built yet. Run underleaf build.";
const NOT_COUNTED: &str = "The words of this paper could not be counted.";

static CANCEL: LazyLock<Cancel> = LazyLock::new(Cancel::default);

extern "C" fn stop(_: libc::c_int) {
    CANCEL.cancel();
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("status") => outcome(&args[1..], false),
        Some("build") => outcome(&args[1..], true),
        Some("fix") => fix(&args[1..]),
        Some("words") => words(&args[1..]),
        Some("spell") if args.len() == 1 => {
            shield::install(|_| {});
            spell::serve();
            ExitCode::SUCCESS
        }
        Some("-h" | "--help") => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => usage(),
    }
}

fn usage() -> ExitCode {
    eprintln!("{USAGE}");
    ExitCode::from(64)
}

fn outcome(args: &[String], run: bool) -> ExitCode {
    let mut path = PathBuf::from(".");
    let mut options = Options::default();
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            "--stop-at-first-error" if run => options.stop_at_first_error = true,
            arg if arg.starts_with('-') => return usage(),
            arg => path = PathBuf::from(arg),
        }
    }
    let Some(root) = build::find_root(&path, None) else { return fail(NO_ROOT, json) };
    let target = build::paper(&root);
    let result = if run {
        LazyLock::force(&CANCEL);
        for signal in [libc::SIGINT, libc::SIGTERM, libc::SIGHUP] {
            unsafe { libc::signal(signal, stop as *const () as libc::sighandler_t) };
        }
        match target.build(&options, &CANCEL) {
            Ok(outcome) => outcome,
            Err(error) => return fail(&error.to_string(), json),
        }
    } else {
        match target.last() {
            Some(outcome) => outcome,
            None => return fail(if target.building() { RUNNING } else { NOT_BUILT }, json),
        }
    };
    let (building, stale) = (target.building(), target.stale());
    if json {
        let mut value = serde_json::to_value(&result).unwrap_or_default();
        value["building"] = building.into();
        value["stale"] = stale.into();
        println!("{value:#}");
    } else {
        print(&result, building, stale);
    }
    if result.ok { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

fn fix(args: &[String]) -> ExitCode {
    let [flag, path] = args else { return usage() };
    if flag != "--file" {
        return usage();
    }
    shield::install(|_| {});
    match tex::run_fix_cli(Path::new(path)) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => fail(&error.to_string(), false),
    }
}

fn words(args: &[String]) -> ExitCode {
    let mut path = PathBuf::from(".");
    let mut json = false;
    for arg in args {
        match arg.as_str() {
            "--json" => json = true,
            arg if arg.starts_with('-') => return usage(),
            arg => path = PathBuf::from(arg),
        }
    }
    let Some(root) = build::find_root(&path, None) else { return fail(NO_ROOT, json) };
    shield::install(|_| {});
    let count = match shield::run(|| tex::count_words(&root)) {
        Some(Ok(count)) => count,
        Some(Err(error)) => return fail(&error.to_string(), json),
        None => return fail(NOT_COUNTED, json),
    };
    if json {
        let mut value = serde_json::to_value(&count).unwrap_or_default();
        value["root"] = root.to_string_lossy().into();
        value["words"] = count.total().into();
        println!("{value:#}");
    } else if count.appendix > 0 {
        println!("words {}", count.total());
        println!("body {}", count.body);
        println!("appendix {}", count.appendix);
    } else {
        println!("words {}", count.total());
    }
    ExitCode::SUCCESS
}

fn fail(message: &str, json: bool) -> ExitCode {
    if json {
        println!("{:#}", serde_json::json!({ "error": message }));
    } else {
        eprintln!("{message}");
    }
    ExitCode::from(2)
}

fn print(outcome: &Outcome, building: bool, stale: bool) {
    let mut state = vec![if outcome.ok { "ok" } else { "failed" }];
    state.extend(building.then_some("building"));
    state.extend(stale.then_some("stale"));
    state.extend(outcome.in_place.then_some("in place"));
    println!("{}", state.join(", "));
    line("root", &outcome.root);
    outcome.pdf.iter().for_each(|pdf| line("pdf", pdf));
    line("log", &outcome.log);
    for finding in &outcome.findings {
        println!("{}:{}:{}: {}", finding.file.display(), finding.line, finding.start + 1, finding.message);
    }
}

fn line(name: &str, path: &Path) {
    println!("{name} {}", path.display());
}
