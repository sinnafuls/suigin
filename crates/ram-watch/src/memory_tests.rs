use std::cell::RefCell;

use ram_core::memory::{BANNED_TEXT, CHALLENGE_TEXT};
use windows_sys::Win32::System::Memory::{
    MEM_COMMIT, MEM_FREE, MEM_RESERVE, PAGE_EXECUTE, PAGE_EXECUTE_READ, PAGE_EXECUTE_READWRITE,
    PAGE_EXECUTE_WRITECOPY, PAGE_GUARD, PAGE_NOACCESS, PAGE_READONLY, PAGE_READWRITE,
    PAGE_WRITECOPY,
};

use super::*;
use crate::win::memory::is_readable;

/// Regions back to back from zero, and what was read of them.
#[derive(Default)]
struct Fake {
    regions: Vec<(Vec<u8>, bool)>,
    reads: RefCell<Vec<(u64, usize)>>,
}

impl Fake {
    fn of(regions: Vec<(Vec<u8>, bool)>) -> Self {
        Self {
            regions,
            ..Self::default()
        }
    }

    fn find(&self, at: u64) -> Option<(u64, &(Vec<u8>, bool))> {
        let mut base = 0;
        for region in &self.regions {
            let end = base + region.0.len() as u64;
            if at < end {
                return Some((base, region));
            }
            base = end;
        }
        None
    }
}

impl Memory for Fake {
    fn region(&self, at: u64) -> Option<Region> {
        let (base, (bytes, readable)) = self.find(at)?;
        Some(Region {
            base,
            size: bytes.len() as u64,
            readable: *readable,
        })
    }

    fn read(&self, at: u64, into: &mut [u8]) -> usize {
        self.reads.borrow_mut().push((at, into.len()));
        let Some((base, (bytes, readable))) = self.find(at) else {
            return 0;
        };
        assert!(*readable, "read a region that must not be read");
        let start = (at - base) as usize;
        into.copy_from_slice(&bytes[start..start + into.len()]);
        into.len()
    }
}

fn wide(text: &str) -> Vec<u8> {
    text.encode_utf16().flat_map(u16::to_le_bytes).collect()
}

fn with(size: usize, at: usize, text: &[u8]) -> Vec<u8> {
    let mut bytes = vec![0; size];
    bytes[at..at + text.len()].copy_from_slice(text);
    bytes
}

fn scan(memory: &Fake, messages: &[String], from: u64, most: u64) -> ScanResult {
    walk(memory, messages, from, most, || false)
}

#[test]
fn markers_are_found_as_utf8_and_utf16() {
    let own = vec!["Your own message here".to_owned()];
    for (text, marker) in [
        (CHALLENGE_TEXT, Marker::Challenge),
        (BANNED_TEXT, Marker::Banned),
        ("Your own message here", Marker::Custom),
    ] {
        for bytes in [text.as_bytes().to_vec(), wide(text)] {
            let memory = Fake::of(vec![(with(4096, 100, &bytes), true)]);
            assert_eq!(
                scan(&memory, &own, 0, MOST_BYTES).found,
                Some(marker),
                "{text}"
            );
        }
    }
    let memory = Fake::of(vec![(with(4096, 0, b"have been banned"), true)]);
    assert_eq!(scan(&memory, &own, 0, MOST_BYTES), ScanResult::default());
}

#[test]
fn a_marker_cut_by_a_read_a_region_or_a_scan_is_found() {
    let text = wide(BANNED_TEXT);
    // Across two reads of one region.
    let memory = Fake::of(vec![(with(CHUNK * 2, CHUNK - 7, &text), true)]);
    assert_eq!(
        scan(&memory, &[], 0, MOST_BYTES).found,
        Some(Marker::Banned)
    );
    // Across two regions side by side.
    let (first, second) = text.split_at(9);
    let memory = Fake::of(vec![
        (with(4096, 4096 - first.len(), first), true),
        (with(4096, 0, second), true),
    ]);
    assert_eq!(
        scan(&memory, &[], 0, MOST_BYTES).found,
        Some(Marker::Banned)
    );
    // Across two scans.
    let memory = Fake::of(vec![(with(CHUNK * 2, CHUNK - 7, &text), true)]);
    let first = scan(&memory, &[], 0, CHUNK as u64);
    assert_eq!(first.found, None);
    assert!(first.next < CHUNK as u64 - 7, "{}", first.next);
    let second = scan(&memory, &[], first.next, CHUNK as u64 * 2);
    assert_eq!(second.found, Some(Marker::Banned));
}

#[test]
fn a_ban_outranks_a_challenge_wherever_it_is() {
    let memory = Fake::of(vec![
        (with(4096, 0, CHALLENGE_TEXT.as_bytes()), true),
        (with(4096, 0, BANNED_TEXT.as_bytes()), true),
    ]);
    assert_eq!(
        scan(&memory, &[], 0, MOST_BYTES).found,
        Some(Marker::Banned)
    );
}

#[test]
fn only_committed_readable_pages_are_readable() {
    for protect in [
        PAGE_READONLY,
        PAGE_READWRITE,
        PAGE_WRITECOPY,
        PAGE_EXECUTE_READ,
        PAGE_EXECUTE_READWRITE,
        PAGE_EXECUTE_WRITECOPY,
    ] {
        assert!(is_readable(MEM_COMMIT, protect), "{protect:#x}");
        assert!(
            !is_readable(MEM_COMMIT, protect | PAGE_GUARD),
            "{protect:#x}"
        );
        assert!(!is_readable(MEM_RESERVE, protect), "{protect:#x}");
        assert!(!is_readable(MEM_FREE, protect), "{protect:#x}");
    }
    for protect in [PAGE_NOACCESS, PAGE_EXECUTE, 0] {
        assert!(!is_readable(MEM_COMMIT, protect), "{protect:#x}");
    }
}

#[test]
fn a_region_that_may_not_be_read_is_not() {
    let memory = Fake::of(vec![
        (with(4096, 0, BANNED_TEXT.as_bytes()), false),
        (vec![0; 4096], true),
    ]);
    assert_eq!(scan(&memory, &[], 0, MOST_BYTES).found, None);
    assert_eq!(*memory.reads.borrow(), [(4096, 4096)]);
}

#[test]
fn reads_are_bounded_in_size_and_in_total_and_go_on_next_time() {
    let memory = Fake::of(vec![(vec![0; CHUNK * 9], true)]);
    let first = scan(&memory, &[], 0, CHUNK as u64 * 4);
    assert!(memory.reads.borrow().iter().all(|(_, len)| *len <= CHUNK));
    let total: usize = memory.reads.borrow().iter().map(|(_, len)| len).sum();
    assert_eq!(total, CHUNK * 4);
    assert!(first.next > 0 && first.next <= CHUNK as u64 * 4);
    // The end of memory starts over.
    assert_eq!(scan(&memory, &[], first.next, MOST_BYTES).next, 0);
}

#[test]
fn only_the_start_of_a_very_large_region_is_read() {
    let big = MOST_PER_REGION as usize + CHUNK;
    let memory = Fake::of(vec![
        (with(big, big - 100, BANNED_TEXT.as_bytes()), true),
        (with(4096, 0, CHALLENGE_TEXT.as_bytes()), true),
    ]);
    let found = scan(&memory, &[], 0, MOST_BYTES);
    assert_eq!(found.found, Some(Marker::Challenge));
    let reads = memory.reads.borrow();
    let of_big: usize = reads
        .iter()
        .filter(|(at, _)| *at < big as u64)
        .map(|(_, len)| len)
        .sum();
    assert_eq!(of_big as u64, MOST_PER_REGION);
}

#[test]
fn a_scan_stops_when_its_time_is_up() {
    let memory = Fake::of(vec![(vec![0; CHUNK * 4], true)]);
    let calls = std::cell::Cell::new(0);
    let done = || {
        calls.set(calls.get() + 1);
        calls.get() > 2
    };
    let found = walk(&memory, &[], 0, MOST_BYTES, done);
    assert_eq!(memory.reads.borrow().len(), 2);
    assert!(found.next > 0);
}

#[test]
fn a_region_that_wraps_the_address_space_ends_the_scan() {
    struct Wraps;
    impl Memory for Wraps {
        fn region(&self, at: u64) -> Option<Region> {
            Some(Region {
                base: at,
                size: u64::MAX,
                readable: true,
            })
        }
        fn read(&self, _: u64, _: &mut [u8]) -> usize {
            panic!("nothing to read");
        }
    }
    assert_eq!(
        walk(&Wraps, &[], 8, MOST_BYTES, || false),
        ScanResult::default()
    );
}

#[test]
fn a_process_that_is_not_the_named_one_is_refused() {
    // This test's own process, with another creation time.
    let other = ProcessKey {
        pid: std::process::id(),
        started: 1,
    };
    let scanned = WindowsMemoryScanner.scan(other, &[], 0, &AtomicBool::new(true));
    assert!(matches!(scanned, Err(WatchError::Gone)), "{scanned:?}");
}

#[test]
fn the_real_calls_find_a_marker_in_this_process() {
    // The marker texts are constants of this very program.
    let pid = std::process::id();
    let own = crate::win::Process::open(pid, crate::win::Access::Query).unwrap();
    let key = ProcessKey {
        pid,
        started: own.times().unwrap().created,
    };
    let wanted = AtomicBool::new(true);
    let mut from = 0;
    for _ in 0..1000 {
        let result = WindowsMemoryScanner.scan(key, &[], from, &wanted).unwrap();
        if result.found.is_some() {
            return;
        }
        from = result.next;
        if from == 0 {
            break;
        }
    }
    panic!("nothing found in this process");
}
