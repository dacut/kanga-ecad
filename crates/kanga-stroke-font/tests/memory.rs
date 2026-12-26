//! How much memory text takes while it is laid out.

use {
    kanga_stroke_font::{TextStyle, draw_text, scratch_bytes, text_box, wrap_text},
    std::{
        alloc::{GlobalAlloc, Layout, System},
        sync::atomic::{AtomicUsize, Ordering},
    },
};

/// Counts the memory in use, so there must be only one test in this file.
struct Counter;

static IN_USE: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static COUNTER: Counter = Counter;

// SAFETY: this is the allocator of the system. Counting does not allocate.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let in_use = IN_USE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
        MOST.fetch_max(in_use, Ordering::Relaxed);
        // SAFETY: the caller promises what this needs.
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, memory: *mut u8, layout: Layout) {
        IN_USE.fetch_sub(layout.size(), Ordering::Relaxed);
        // SAFETY: the caller promises what this needs.
        unsafe { System.dealloc(memory, layout) }
    }
}

#[test]
fn estimates() {
    let style = TextStyle::new(100, 100, 10);
    let parts = [
        "x",
        " ",
        "a ",
        "_{b}",
        "~{",
        "a_{^{b}c}",
        "{slash}",
        "http://x ",
        "a b\n",
        "}",
        "\n",
        "é",
    ];

    // The glyphs are only loaded once.
    draw_text("x", (0, 0), &style, |_| {});

    for part in parts {
        for count in [1, 10, 3_000] {
            let text = part.repeat(count);
            let before = IN_USE.load(Ordering::Relaxed);
            MOST.store(before, Ordering::Relaxed);
            draw_text(&text, (0, 0), &style, |_| {});
            text_box(&text, (0, 0), &style);
            let wrapped = wrap_text(&text, 1_000, &style);
            let most = MOST.load(Ordering::Relaxed) - before;

            let expected = scratch_bytes(&text) + 4 * text.len();
            assert!(most <= expected, "{count} times {part:?}: {most}, not {expected}");
            assert!(wrapped.len() <= 2 * text.len());
        }
    }
}
