//! Always-on deterministic allocation gate for `verctl` hot paths.
//!
//! Runs inside `verify:test` on every pull request (macOS and Linux, no
//! Valgrind required) using a per-thread counting allocator wrapping
//! [`System`].

#![allow(
    missing_docs,
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "harness = false allocation gate prints concise pass/fail diagnostics"
)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::env;
use std::hint::black_box;
use std::path::Path;
use std::process::ExitCode;

use verctl_core::changelog::{summary_body, summary_has_terminal};
use verctl_core::fragment::{Bump, Group, is_fragment_path};

struct CountingAllocator;

thread_local! {
    static COUNTING: Cell<bool> = const { Cell::new(false) };
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

// SAFETY: delegates every GlobalAlloc method directly to std::alloc::System
// without altering layout, alignment, or memory validity.
#[expect(
    unsafe_code,
    reason = "delegates GlobalAlloc straight to std::alloc::System while counting on the current thread"
)]
unsafe impl GlobalAlloc for CountingAllocator {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        COUNTING.with(|active| {
            if active.get() {
                ALLOCATIONS.with(|count| count.set(count.get().saturating_add(1)));
            }
        });
        // SAFETY: forwards unchanged layout directly to the system allocator.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: forwards unchanged pointer and layout directly to System.
        unsafe { System.dealloc(ptr, layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        COUNTING.with(|active| {
            if active.get() {
                ALLOCATIONS.with(|count| count.set(count.get().saturating_add(1)));
            }
        });
        // SAFETY: forwards unchanged pointer, layout, and new_size directly to
        // System.
        unsafe { System.realloc(ptr, layout, new_size) }
    }
}

#[global_allocator]
static ALLOCATOR: CountingAllocator = CountingAllocator;

fn count_allocs<T>(f: impl FnOnce() -> T) -> (usize, T) {
    ALLOCATIONS.with(|count| count.set(0));
    COUNTING.with(|active| active.set(true));
    let out = f();
    COUNTING.with(|active| active.set(false));
    let n = ALLOCATIONS.with(Cell::get);
    (n, out)
}

fn check_pure_classifiers_allocate_nothing() -> Result<(), String> {
    let paths = [
        Path::new(".changeset/add-feature.md"),
        Path::new(".changeset/README.md"),
        Path::new(".changeset/config.md"),
        Path::new(".changeset/notes.txt"),
    ];
    let summaries = [
        "Ship fast release automation.",
        "Changes included:",
        "Preserve ellipsis...",
        "Keep :shortcode: intact",
    ];
    let (allocs, score) = count_allocs(|| {
        let mut hits = 0_usize;
        for path in paths {
            hits += usize::from(black_box(is_fragment_path(path)));
        }
        for summary in summaries {
            hits += black_box(summary_body(summary)).len();
            hits += usize::from(black_box(summary_has_terminal(summary)));
        }
        for raw in ["none", "patch", "minor", "major"] {
            hits += usize::from(black_box(Bump::parse(raw)).is_ok());
        }
        for raw in ["added", "changed", "fixed"] {
            hits += usize::from(black_box(Group::parse(raw)).is_ok());
        }
        hits
    });
    if score == 0 {
        return Err("expected non-zero classifier score".to_owned());
    }
    if allocs != 0 {
        return Err(format!(
            "pure fragment/changelog classifiers allocated {allocs} times (expected 0)"
        ));
    }
    Ok(())
}

type AllocCheck = (&'static str, fn() -> Result<(), String>);

fn run_harness(checks: &[AllocCheck]) -> ExitCode {
    let args: Vec<String> = env::args().skip(1).collect();
    let list = args.iter().any(|arg| arg == "--list");
    let ignored = args.iter().any(|arg| arg == "--ignored");
    let exact = args.iter().any(|arg| arg == "--exact");
    let mut filters: Vec<&str> = Vec::new();
    let mut skip_next = false;
    for arg in &args {
        if skip_next {
            skip_next = false;
            continue;
        }
        if matches!(
            arg.as_str(),
            "--format" | "--color" | "--test-threads" | "--logfile" | "--skip"
        ) {
            skip_next = true;
            continue;
        }
        if !arg.starts_with('-') {
            filters.push(arg.as_str());
        }
    }
    let selected = |name: &str| {
        filters.is_empty()
            || filters
                .iter()
                .any(|f| if exact { name == *f } else { name.contains(f) })
    };
    if list {
        if !ignored {
            for (name, _) in checks {
                if selected(name) {
                    println!("{name}: test");
                }
            }
        }
        return ExitCode::SUCCESS;
    }
    if ignored {
        return ExitCode::SUCCESS;
    }
    let mut failed = false;
    for &(name, check) in checks {
        if !selected(name) {
            continue;
        }
        match check() {
            Ok(()) => println!("ok {name}"),
            Err(msg) => {
                eprintln!("FAIL {name}: {msg}");
                failed = true;
            }
        }
    }
    if failed { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

fn main() -> ExitCode {
    let checks: [AllocCheck; 1] = [(
        "pure_classifiers_zero_alloc",
        check_pure_classifiers_allocate_nothing,
    )];
    run_harness(&checks)
}
