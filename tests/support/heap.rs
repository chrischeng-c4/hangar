//! Counts what a test binary holds on its heap. A test names it as its global
//! allocator. Only the memory of Rust is counted here; [`malloc`] says what the
//! whole process holds.

#![allow(dead_code)]

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Mutex;

/// The return addresses kept for one block.
const DEPTH: usize = 40;

static BYTES: AtomicUsize = AtomicUsize::new(0);
static BLOCKS: AtomicUsize = AtomicUsize::new(0);
static MOST: AtomicUsize = AtomicUsize::new(0);
static TRACED: AtomicBool = AtomicBool::new(false);
static OWNERS: Mutex<Option<Owners>> = Mutex::new(None);

type Stack = [usize; DEPTH];

#[derive(Default)]
struct Owners {
    /// Each live block: its size and the number of its stack.
    live: HashMap<usize, (usize, u32)>,
    numbers: HashMap<Stack, u32>,
    stacks: Vec<Stack>,
}

thread_local! {
    /// The tables of the counter allocate too, and are not counted.
    static INSIDE: Cell<bool> = const { Cell::new(false) };
}

pub struct Counting;

extern "C" {
    fn backtrace(array: *mut *mut libc::c_void, size: libc::c_int) -> libc::c_int;
}

fn own(work: impl FnOnce(&mut Owners)) {
    INSIDE.with(|inside| {
        if inside.replace(true) {
            return;
        }
        if let Some(owners) = OWNERS.lock().unwrap().as_mut() {
            work(owners);
        }
        inside.set(false);
    });
}

fn inside() -> bool {
    INSIDE.with(Cell::get)
}

fn came(at: *mut u8, size: usize) {
    if at.is_null() || inside() {
        return;
    }
    let now = BYTES.fetch_add(size, Ordering::Relaxed) + size;
    MOST.fetch_max(now, Ordering::Relaxed);
    BLOCKS.fetch_add(1, Ordering::Relaxed);
    if TRACED.load(Ordering::Relaxed) {
        let mut stack: Stack = [0; DEPTH];
        // SAFETY: the array has room for `DEPTH` addresses.
        unsafe { backtrace(stack.as_mut_ptr().cast(), DEPTH as libc::c_int) };
        own(|owners| {
            let next = owners.stacks.len() as u32;
            let number = *owners.numbers.entry(stack).or_insert(next);
            if number == next {
                owners.stacks.push(stack);
            }
            owners.live.insert(at as usize, (size, number));
        });
    }
}

fn went(at: *mut u8, size: usize) {
    if inside() {
        return;
    }
    BYTES.fetch_sub(size, Ordering::Relaxed);
    BLOCKS.fetch_sub(1, Ordering::Relaxed);
    if TRACED.load(Ordering::Relaxed) {
        own(|owners| {
            owners.live.remove(&(at as usize));
        });
    }
}

// SAFETY: each call goes to `System` as it is; the rest only counts.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let at = System.alloc(layout);
        came(at, layout.size());
        at
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let at = System.alloc_zeroed(layout);
        came(at, layout.size());
        at
    }

    unsafe fn dealloc(&self, at: *mut u8, layout: Layout) {
        // Before the block is free: another thread may get the same address.
        went(at, layout.size());
        System.dealloc(at, layout);
    }

    unsafe fn realloc(&self, at: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        went(at, layout.size());
        let new = System.realloc(at, layout, size);
        if new.is_null() {
            came(at, layout.size());
        } else {
            came(new, size);
        }
        new
    }
}

/// What is held now: bytes and blocks.
#[derive(Clone, Copy, Debug, Default)]
pub struct Held {
    pub bytes: usize,
    pub blocks: usize,
}

/// What Rust holds.
pub fn held() -> Held {
    Held {
        bytes: BYTES.load(Ordering::SeqCst),
        blocks: BLOCKS.load(Ordering::SeqCst),
    }
}

/// The most bytes that Rust held since the last call.
pub fn most() -> usize {
    MOST.swap(BYTES.load(Ordering::SeqCst), Ordering::SeqCst)
}

/// What the whole process holds, also the frameworks of macOS.
pub fn malloc() -> Held {
    // SAFETY: a null zone means all zones; the struct is filled in.
    let all = unsafe {
        let mut all: libc::malloc_statistics_t = std::mem::zeroed();
        libc::malloc_zone_statistics(std::ptr::null_mut(), &mut all);
        all
    };
    Held {
        bytes: all.size_in_use,
        blocks: all.blocks_in_use as usize,
    }
}

/// From now on each new block keeps where it was made. Slow.
pub fn trace() {
    INSIDE.with(|inside| inside.set(true));
    *OWNERS.lock().unwrap() = Some(Owners::default());
    INSIDE.with(|inside| inside.set(false));
    TRACED.store(true, Ordering::SeqCst);
}

/// The live blocks by where they were made: bytes, blocks and the stack of
/// each place, one in a line. `atos` gives the addresses names.
pub fn write_owners(file: &std::path::Path) {
    use std::io::Write;
    INSIDE.with(|inside| inside.set(true));
    {
        let owners = OWNERS.lock().unwrap();
        let owners = owners.as_ref().expect("traced");
        let mut sums = vec![Held::default(); owners.stacks.len()];
        for (size, number) in owners.live.values() {
            sums[*number as usize].bytes += size;
            sums[*number as usize].blocks += 1;
        }
        let mut out = std::io::BufWriter::new(std::fs::File::create(file).expect("a file"));
        for (sum, stack) in sums.iter().zip(&owners.stacks) {
            if sum.blocks > 0 {
                write!(out, "{} {}", sum.bytes, sum.blocks).unwrap();
                for address in stack.iter().take_while(|address| **address != 0) {
                    write!(out, " {address:x}").unwrap();
                }
                writeln!(out).unwrap();
            }
        }
    }
    INSIDE.with(|inside| inside.set(false));
}
