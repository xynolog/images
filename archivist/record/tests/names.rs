//! What it takes to tell places apart. Whoever sends their URIs says how long
//! they are, and how many.

use std::alloc::{GlobalAlloc, Layout, System};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use xynolog_archivist_record::names::{Apart, Place};

/// The system's allocator, which counts what is held of it.
struct Counted;

static HELD: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);

#[global_allocator]
static ALLOCATOR: Counted = Counted;

// SAFETY: the system's allocator does each as it is asked.
unsafe impl GlobalAlloc for Counted {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let held = HELD.fetch_add(layout.size(), Ordering::SeqCst) + layout.size();
        MOST.fetch_max(held, Ordering::SeqCst);
        unsafe { System.alloc(layout) }
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        HELD.fetch_sub(layout.size(), Ordering::SeqCst);
        unsafe { System.dealloc(at, layout) }
    }
}

/// The most memory that is held at once to find room for a file `parts`
/// directories deep, none of which is there, and whether there is any.
fn held_for(parts: usize) -> (usize, Option<bool>) {
    let path = PathBuf::from(format!("/nowhere/{}a", "a/".repeat(parts)));
    let before = HELD.load(Ordering::SeqCst);
    MOST.store(before, Ordering::SeqCst);
    let mut places = Apart::default();
    let has_room = places.has_room_for(&Place::of(&path)).ok();
    (MOST.load(Ordering::SeqCst) - before, has_room)
}

// One test, since what is counted is the whole program's.
#[test]
fn a_path_takes_memory_as_its_length_and_little_when_it_is_too_long() {
    let ((once, one), (twice, other)) = (held_for(200), held_for(400));
    assert_eq!((one, other), (Some(true), Some(true)));
    assert!(twice < 3 * once, "{once} and then {twice} bytes");

    // Some copies of it, and nothing for each of its parts.
    let parts = 1_000_000;
    let (held, has_room) = held_for(parts);
    assert_eq!(has_room, None);
    assert!(held < 10 * 2 * parts, "{held} bytes");
}
