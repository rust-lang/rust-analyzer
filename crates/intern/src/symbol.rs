//! Attempt at flexible symbol interning, allowing to intern and free strings at runtime while also
//! supporting compile time declaration of symbols that will never be freed.

use std::{
    alloc::Layout,
    fmt,
    hash::{BuildHasher, BuildHasherDefault, Hash},
    ptr::NonNull,
    sync::{
        OnceLock,
        atomic::{self, AtomicU32, Ordering},
    },
};

use dashmap::{DashMap, SharedValue};
use hashbrown::raw::RawTable;
use rustc_hash::FxHasher;
use triomphe::Arc;

pub mod symbols;

// some asserts for layout compatibility
const _: () = assert!(size_of::<Box<str>>() == size_of::<&str>());
const _: () = assert!(align_of::<Box<str>>() == align_of::<&str>());

const _: () = assert!(size_of::<Arc<Box<str>>>() == size_of::<&&str>());
const _: () = assert!(align_of::<Arc<Box<str>>>() == align_of::<&&str>());

const _: () = assert!(size_of::<*const *const str>() == size_of::<TaggedArcPtr>());
const _: () = assert!(align_of::<*const *const str>() == align_of::<TaggedArcPtr>());

const _: () = assert!(size_of::<Arc<Box<str>>>() == size_of::<TaggedArcPtr>());
const _: () = assert!(align_of::<Arc<Box<str>>>() == align_of::<TaggedArcPtr>());

#[repr(C, align(2))]
struct StaticSymbol<const N: usize> {
    len: u32,
    // INVARIANT: Always UTF-8 and sized `self.len`.
    text: [u8; N],
}

impl<const N: usize> StaticSymbol<N> {
    const fn new(text: [u8; N]) -> Self {
        assert!(text.is_ascii());
        Self { len: N as u32, text }
    }
}

/// A pointer that points to a `u32` length followed by `str`.
///
/// It may be backed as a `&'static StaticSymbol`, in which case the LSB is 0, or by a ref-counted heap allocation,
/// in which case:
///
///  - The allocation has size `size_of::<u32>() * 2 + len`.
///  - At offset `-size_of::<u32>()` there is an `AtomicU32` for the refcount.
///  - The LSB is tagged to be 1.
// FIXME: It might make sense to also have refcount for static symbols to avoid branching, but I suspect the contention
// cost (they're very commonly used) will be higher. Benchmark this.
#[derive(PartialEq, Eq, Hash, Copy, Clone, Debug)]
struct TaggedArcPtr {
    packed: NonNull<()>,
}

unsafe impl Send for TaggedArcPtr {}
unsafe impl Sync for TaggedArcPtr {}

impl TaggedArcPtr {
    const TAG_MASK: usize = 0b1;

    const fn static_symbol<const N: usize>(r: &'static StaticSymbol<N>) -> Self {
        let packed =
            unsafe { NonNull::new_unchecked(std::ptr::from_ref(r).cast::<()>().cast_mut()) };
        Self { packed }
    }

    fn arc_layout(text: &str) -> Layout {
        let align = std::cmp::max(align_of::<u32>(), align_of::<AtomicU32>());
        let size = (size_of::<u32>() * 2).strict_add(text.len());
        Layout::from_size_align(size, align).unwrap()
    }

    #[cold]
    fn arc_symbol(text: &str) -> Self {
        assert!(text.len() <= u32::MAX as usize);
        let layout = Self::arc_layout(text);
        unsafe {
            let Some(ptr) = NonNull::new(std::alloc::alloc(layout)) else {
                std::alloc::handle_alloc_error(layout);
            };
            let ptr = ptr.cast::<u32>();
            ptr.cast::<AtomicU32>().write(AtomicU32::new(1));
            ptr.add(1).write(text.len() as u32);
            ptr.add(2).cast::<u8>().as_ptr().copy_from_nonoverlapping(text.as_ptr(), text.len());
            Self { packed: ptr.add(1).map_addr(|addr| addr | 1).cast::<()>() }
        }
    }

    #[inline]
    fn is_arc(self) -> bool {
        (self.packed.addr().get() & Self::TAG_MASK) != 0
    }

    #[inline]
    fn ptr(self) -> *mut u32 {
        self.packed.as_ptr().map_addr(|addr| addr & !Self::TAG_MASK).cast::<u32>()
    }

    #[inline]
    fn as_str(&self) -> &str {
        // SAFETY: This all stems from the invariants of `Self`.
        unsafe {
            let ptr = self.ptr();
            let len = *ptr;
            let text = ptr.add(1).cast::<u8>();
            let text: &[u8] = std::slice::from_raw_parts(text, len as usize);
            std::str::from_utf8_unchecked(text)
        }
    }

    #[inline]
    fn refcount(&self) -> Option<&AtomicU32> {
        if self.is_arc() {
            // SAFETY: By our invariant, if the tag is active we have an `AtomicU32` at offset `-size_of::<u32>()`.
            Some(unsafe { &*self.ptr().sub(1).cast::<AtomicU32>() })
        } else {
            None
        }
    }

    #[inline]
    fn increase_refcount(self) {
        const MAX_REFCOUNT: u32 = (i32::MAX) as u32;

        let Some(refcount) = self.refcount() else { return };

        let old_size = refcount.fetch_add(1, Ordering::Relaxed);

        if old_size > MAX_REFCOUNT {
            std::process::abort();
        }
    }

    /// # Safety
    ///
    /// You must not use this symbol after.
    #[inline]
    unsafe fn dealloc(self) {
        let layout = Self::arc_layout(self.as_str());
        // SAFETY: Our invariant.
        let ptr = unsafe { self.ptr().sub(1).cast::<u8>() };
        // SAFETY: Our precondition.
        unsafe {
            std::alloc::dealloc(ptr, layout);
        }
    }
}

#[derive(PartialEq, Eq, Hash)]
pub struct Symbol {
    repr: TaggedArcPtr,
}

impl fmt::Debug for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

const _: () = assert!(size_of::<Symbol>() == size_of::<NonNull<()>>());
const _: () = assert!(align_of::<Symbol>() == align_of::<NonNull<()>>());

type Map = DashMap<TaggedArcPtr, (), BuildHasherDefault<FxHasher>>;

#[inline]
fn map() -> &'static Map {
    static MAP: OnceLock<Map> = OnceLock::new();
    MAP.get_or_init(symbols::prefill)
}

impl Symbol {
    pub fn intern(s: &str) -> Self {
        let storage = map();
        let (mut shard, hash) = Self::select_shard(storage, s);
        // Atomically,
        // - check if `obj` is already in the map
        //   - if so, copy out its entry, conditionally bumping the backing Arc and return it
        //   - if not, put it into a box and then into an Arc, insert it, bump the ref-count and return the copy
        // This needs to be atomic (locking the shard) to avoid races with other thread, which could
        // insert the same object between us looking it up and inserting it.
        let repr = match shard.find_or_find_insert_slot(
            hash,
            |(other, _)| other.as_str() == s,
            |(x, _)| Self::hash(storage, x.as_str()),
        ) {
            Ok(bucket) => {
                // SAFETY: We just retrieved this bucket.
                let result = unsafe { bucket.as_ref().0 };
                result.increase_refcount();
                result
            }
            Err(insert_slot) => unsafe {
                let result = TaggedArcPtr::arc_symbol(s);
                // SAFETY: The slot came from `find_or_find_insert_slot()`, and the table wasn't modified since then.
                shard.insert_in_slot(hash, insert_slot, (result, SharedValue::new(())));
                result
            },
        };

        Symbol { repr }
    }

    pub fn empty() -> Self {
        symbols::__empty
    }

    #[inline]
    pub fn as_str(&self) -> &str {
        self.repr.as_str()
    }

    #[inline]
    fn select_shard(
        storage: &'static Map,
        s: &str,
    ) -> (dashmap::RwLockWriteGuard<'static, RawTable<(TaggedArcPtr, SharedValue<()>)>>, u64) {
        let hash = Self::hash(storage, s);
        let shard_idx = storage.determine_shard(hash as usize);
        let shard = &storage.shards()[shard_idx];
        (shard.write(), hash)
    }

    #[inline]
    fn hash(storage: &'static Map, s: &str) -> u64 {
        storage.hasher().hash_one(s)
    }

    #[cold]
    #[inline(never)]
    fn drop_slow(repr: TaggedArcPtr) {
        let storage = map();
        let text = repr.as_str();
        let (mut shard, hash) = Self::select_shard(storage, text);

        if repr.refcount().unwrap().load(Ordering::Relaxed) >= 1 {
            // Another thread has interned another copy.
            // Relaxed is enough because the map itself establishes happens-before.
            return;
        }

        shard.remove_entry(hash, |(x, _)| x.as_str() == text);

        // SAFETY: We're dropping, we have ownership.
        unsafe {
            repr.dealloc();
        }

        // Shrink the backing storage if the shard is less than 50% occupied.
        if shard.len() * 2 < shard.capacity() {
            let len = shard.len();
            shard.shrink_to(len, |(x, _)| Self::hash(storage, x.as_str()));
        }
    }
}

impl Drop for Symbol {
    #[inline]
    fn drop(&mut self) {
        let Some(refcount) = self.repr.refcount() else {
            return;
        };

        // When the last `Ref` is dropped, remove the object from the global map.
        if refcount.fetch_sub(1, Ordering::Release) != 1 {
            return;
        }

        atomic::fence(Ordering::Acquire);

        Self::drop_slow(self.repr);
    }
}

impl Clone for Symbol {
    #[inline]
    fn clone(&self) -> Self {
        self.repr.increase_refcount();
        Self { repr: self.repr }
    }
}

impl fmt::Display for Symbol {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.as_str().fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn smoke_test() {
        Symbol::intern("isize");
        let base_len = map().len();
        let hello = Symbol::intern("hello");
        let world = Symbol::intern("world");
        let more_worlds = world.clone();
        let bang = Symbol::intern("!");
        let q = Symbol::intern("?");
        assert_eq!(map().len(), base_len + 4);
        let bang2 = Symbol::intern("!");
        assert_eq!(map().len(), base_len + 4);
        drop(bang2);
        assert_eq!(map().len(), base_len + 4);
        drop(q);
        assert_eq!(map().len(), base_len + 3);
        let default = Symbol::intern("default");
        let many_worlds = world.clone();
        assert_eq!(map().len(), base_len + 3);
        assert_eq!(
            "hello default world!",
            format!("{} {} {}{}", hello.as_str(), default.as_str(), world.as_str(), bang.as_str())
        );
        drop(default);
        assert_eq!(
            "hello world!",
            format!("{} {}{}", hello.as_str(), world.as_str(), bang.as_str())
        );
        drop(many_worlds);
        drop(more_worlds);
        drop(hello);
        drop(world);
        drop(bang);
        assert_eq!(map().len(), base_len);
    }
}
