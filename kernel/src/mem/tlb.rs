//! The TLB's invalidations: the one place F2K drops a cached translation (Windows 2000's
//! KeFlushSingleTb and KeFlushEntireTb).
//!
//! Every page-table entry change that a processor may have cached ends here: an unmap, a
//! protection change, any rewrite of a user entry, the scratch window's re-pointing, the low
//! identity window's install and removal. The `invlpg` instruction and the CR3 reload that flushes
//! the whole TLB appear nowhere else in the kernel (a host test holds that).
//!
//! **Reach**, Windows' `AllProcessors` argument:
//!
//! - [`Reach::ThisProcessor`]: no other processor holds the translation for use: the scratch window
//!   (used only under the PFN lock, and every user flushes it on its own processor before its first
//!   access, so a translation another processor kept from its last use is never used); an entry
//!   going from not present to present (no processor caches an entry that is not present: the local
//!   flush is kept as the map always did it); the boot's steps before any other processor runs.
//! - [`Reach::AllProcessors`]: an entry other processors may have cached and must stop using: a
//!   kernel page's unmap (the kernel half's tables are shared by every directory), a user entry's
//!   rewrite, the low identity window's removal.
//!
//! **Today** no other processor is started (phase 3 does that), so both reaches are the local
//! instruction. **Phase 4** adds,
//! for [`Reach::AllProcessors`] only and here only, the shootdown: after the local flush, a flush
//! request to the other processors (every active one for a kernel page; for a user entry, those
//! running its address space, KPROCESS ActiveProcessors), and a wait until each has flushed
//! (Windows' KiIpiSendPacket and the stall on its targets). The caller keeps holding the lock its
//! store was made under (the PFN lock for the kernel half, the address space's for a user entry)
//! across the call, so a frame an unmap gives back is unreachable everywhere before anyone can
//! reuse it. A batch for many pages (KeFlushMultipleTb, one request for them all) belongs here too,
//! once an unmap of many pages measures the requests' cost.
//!
//! Address-space switches (the context switch's CR3 load,
//! [`super::paging::activate_address_space`]) are not flushes: they load another directory, which
//! drops every translation as a side effect (no F2K mapping is global), and phase 4 keeps them
//! local.
//!
//! On the host each test thread is a processor of its own, and the flushes it asks for are recorded
//! per thread ([`take_flushes`]), so a test sees exactly which flushes a step makes.

/// Which processors a flush reaches: KeFlushSingleTb's `AllProcessors`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reach {
    /// The running processor only: no other one holds the translation for use.
    ThisProcessor,
    /// Every processor that may have cached the translation (phase 4: the shootdown).
    AllProcessors,
}

/// Drop the translation of the page at `va` from the TLB of the processors `reach` names
/// (KeFlushSingleTb). The entry is stored already.
#[inline]
pub fn flush_single(va: u32, reach: Reach) {
    #[cfg(target_arch = "x86")]
    {
        // No other processor is started yet: both reaches are this flush (module notes: phase 4).
        let _ = reach;
        // SAFETY: invlpg only drops the page's cached translation, whether or not one is cached;
        // it changes no register and no memory.
        unsafe {
            core::arch::asm!("invlpg [{va}]", va = in(reg) va, options(nostack, preserves_flags));
        }
    }
    #[cfg(all(test, not(target_arch = "x86")))]
    record(Flush::Single(va, reach));
    #[cfg(all(not(test), not(target_arch = "x86")))]
    let _ = (va, reach);
}

/// Drop every translation from the TLB of the processors `reach` names (KeFlushEntireTb): a CR3
/// reload of the current directory on each.
#[inline]
pub fn flush_entire(reach: Reach) {
    #[cfg(target_arch = "x86")]
    {
        let _ = reach;
        let cr3: u32;
        // SAFETY: reading CR3 changes nothing; reloading it with the current directory keeps every
        // present mapping (the kernel half above all) in place, and drops every cached translation
        // (no F2K mapping is global).
        unsafe {
            core::arch::asm!("mov {}, cr3", out(reg) cr3, options(nomem, nostack, preserves_flags));
            core::arch::asm!("mov cr3, {}", in(reg) cr3, options(nostack, preserves_flags));
        }
    }
    #[cfg(all(test, not(target_arch = "x86")))]
    record(Flush::Entire(reach));
    #[cfg(all(not(test), not(target_arch = "x86")))]
    let _ = reach;
}

/// A flush a host test's processor asked for.
#[cfg(all(test, not(target_arch = "x86")))]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flush {
    /// [`flush_single`]'s.
    Single(u32, Reach),
    /// [`flush_entire`]'s.
    Entire(Reach),
}

#[cfg(all(test, not(target_arch = "x86")))]
std::thread_local! {
    /// The flushes this thread (a host processor) asked for, oldest first.
    static FLUSHES: core::cell::RefCell<std::vec::Vec<Flush>> =
        const { core::cell::RefCell::new(std::vec::Vec::new()) };
}

#[cfg(all(test, not(target_arch = "x86")))]
fn record(flush: Flush) {
    FLUSHES.with(|flushes| flushes.borrow_mut().push(flush));
}

/// The flushes this thread asked for since the last call, oldest first.
#[cfg(all(test, not(target_arch = "x86")))]
pub fn take_flushes() -> std::vec::Vec<Flush> {
    FLUSHES.with(|flushes| flushes.take())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each call is one flush with its reach, recorded on the processor that made it.
    #[test]
    fn each_flush_is_recorded_with_its_reach() {
        take_flushes();
        flush_single(0x8000_1000, Reach::AllProcessors);
        flush_single(0xC040_0000, Reach::ThisProcessor);
        flush_entire(Reach::ThisProcessor);
        assert_eq!(
            take_flushes(),
            [
                Flush::Single(0x8000_1000, Reach::AllProcessors),
                Flush::Single(0xC040_0000, Reach::ThisProcessor),
                Flush::Entire(Reach::ThisProcessor),
            ]
        );
        let other = std::thread::spawn(take_flushes)
            .join()
            .expect("a processor panicked");
        assert!(other.is_empty(), "another processor asked for nothing");
        assert!(take_flushes().is_empty(), "taken once");
    }

    /// The choke point is the only flush path: no other kernel source issues `invlpg` or names a
    /// whole-TLB reload, so phase 4's shootdown goes in one place.
    #[test]
    #[cfg_attr(miri, ignore)] // Reads the sources: nothing to interpret.
    fn no_other_source_flushes_the_tlb() {
        let needles = [["invlpg", " ["].concat(), ["reload", "_cr3"].concat()];
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src");
        let own = root.join("mem").join("tlb.rs");
        let mut pending = std::vec![root];
        let mut offenders = std::vec::Vec::new();
        let mut scanned = 0;
        while let Some(dir) = pending.pop() {
            for entry in std::fs::read_dir(&dir).expect("the kernel's sources") {
                let path = entry.expect("a source entry").path();
                if path.is_dir() {
                    pending.push(path);
                } else if path.extension().is_some_and(|ext| ext == "rs") && path != own {
                    scanned += 1;
                    let text = std::fs::read_to_string(&path).expect("a source file");
                    if needles.iter().any(|needle| text.contains(needle.as_str())) {
                        offenders.push(path);
                    }
                }
            }
        }
        assert!(scanned > 100, "the scan found the kernel's sources");
        assert!(
            offenders.is_empty(),
            "TLB flushes outside mem/tlb.rs: {offenders:?}"
        );
    }
}
