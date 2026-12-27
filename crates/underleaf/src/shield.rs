use std::cell::Cell;
use std::panic::{AssertUnwindSafe, PanicHookInfo, catch_unwind, set_hook, take_hook};
use std::sync::Once;

thread_local! {
    static DEPTH: Cell<u32> = const { Cell::new(0) };
}

static INSTALL: Once = Once::new();

struct Guard;

impl Guard {
    fn new() -> Self {
        let _ = DEPTH.try_with(|depth| depth.set(depth.get().saturating_add(1)));
        Guard
    }
}

impl Drop for Guard {
    fn drop(&mut self) {
        let _ = DEPTH.try_with(|depth| depth.set(depth.get().saturating_sub(1)));
    }
}

pub fn active() -> bool {
    DEPTH.try_with(|depth| depth.get() > 0).unwrap_or(false)
}

pub fn install(report: impl Fn(&PanicHookInfo) + Send + Sync + 'static) {
    INSTALL.call_once(|| {
        let old = take_hook();
        set_hook(Box::new(move |info| {
            if active() {
                report(info);
            } else {
                old(info);
            }
        }));
    });
}

pub fn run<T>(work: impl FnOnce() -> T) -> Option<T> {
    let _guard = Guard::new();
    match catch_unwind(AssertUnwindSafe(work)) {
        Ok(value) => Some(value),
        Err(payload) => {
            if let Err(other) = catch_unwind(AssertUnwindSafe(|| drop(payload))) {
                std::mem::forget(other);
            }
            None
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::sync::atomic::{AtomicU32, Ordering};

    static REPORTS: AtomicU32 = AtomicU32::new(0);

    fn child(name: &str) -> Option<i32> {
        Command::new(std::env::current_exe().unwrap())
            .args([
                &format!("shield::tests::{name}"),
                "--exact",
                "--test-threads=1",
            ])
            .env("UNDERLEAF_SHIELD_CHILD", "1")
            .status()
            .unwrap()
            .code()
    }

    fn as_in_the_editor() {
        set_hook(Box::new(|_| std::process::exit(7)));
        install(|_| {
            REPORTS.fetch_add(1, Ordering::SeqCst);
        });
    }

    #[test]
    fn a_panic_inside_is_caught_before_the_hook_of_the_editor() {
        if std::env::var_os("UNDERLEAF_SHIELD_CHILD").is_none() {
            assert_eq!(
                child("a_panic_inside_is_caught_before_the_hook_of_the_editor"),
                Some(0)
            );
            return;
        }
        as_in_the_editor();
        assert_eq!(run(|| -> u32 { panic!("inside") }), None);
        assert_eq!(REPORTS.load(Ordering::SeqCst), 1);
        assert!(!active());
        assert_eq!(
            run(|| run(|| -> u32 { panic!("nested") }).unwrap_or(2)),
            Some(2)
        );
        assert_eq!(run(|| 3), Some(3));
        let other = std::thread::spawn(|| run(|| -> u32 { panic!("other thread") }));
        assert_eq!(other.join().unwrap(), None);
        assert_eq!(REPORTS.load(Ordering::SeqCst), 3);
        std::process::exit(0);
    }

    struct Bomb;

    impl Drop for Bomb {
        fn drop(&mut self) {
            panic!("dropped");
        }
    }

    #[test]
    fn a_panic_whose_value_panics_is_caught() {
        let caught = catch_unwind(|| run(|| -> u32 { std::panic::panic_any(Bomb) }));
        assert!(matches!(caught, Ok(None)));
        assert!(!active());
    }

    #[test]
    fn a_panic_outside_still_reaches_the_hook_of_the_editor() {
        if std::env::var_os("UNDERLEAF_SHIELD_CHILD").is_none() {
            assert_eq!(
                child("a_panic_outside_still_reaches_the_hook_of_the_editor"),
                Some(7)
            );
            return;
        }
        as_in_the_editor();
        assert_eq!(run(|| 1), Some(1));
        panic!("outside");
    }

    #[test]
    fn a_panic_in_a_thread_started_inside_is_not_caught() {
        if std::env::var_os("UNDERLEAF_SHIELD_CHILD").is_none() {
            assert_eq!(
                child("a_panic_in_a_thread_started_inside_is_not_caught"),
                Some(7)
            );
            return;
        }
        as_in_the_editor();
        let _ = run(|| std::thread::spawn(|| panic!("unshielded thread")).join());
        std::process::exit(0);
    }
}
