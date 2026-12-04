//! Room in memory for large work. Running out of memory ends the program
//! at once, past every guard, so work that needs more than can still be
//! committed is refused. Work that fits but not in the memory free (RAM)
//! would make the whole computer slow while the system moves memory to
//! disk: that is asked about, or said, but not refused.

/// The system's memory (bytes): what can still be committed (memory plus
/// page file; an allocation past it fails and ends the program), what is
/// free in memory itself, and the total memory.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MemoryStatus {
    pub available: u64,
    pub physical: u64,
    pub total: u64,
}

/// What work of a given size would do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    Fits,
    /// It fits, but not in the memory free: the computer may slow down.
    Slow(String),
    /// It would not fit: refused.
    Refused(String),
}

/// Work this small always goes ahead: refusing a fill on a small image
/// when memory is tight would help nothing.
const ALWAYS: u64 = 64 << 20;

/// Kept back from what can be committed: 5 % of the memory, at least 256 MB.
fn reserve(total: u64) -> u64 {
    (256u64 << 20).max(total / 20)
}

/// Kept free in memory for everything else running: 10 %, at least 512 MB.
fn working_room(total: u64) -> u64 {
    (512u64 << 20).max(total / 10)
}

fn gb(b: u64) -> f64 {
    b as f64 / f64::from(1u32 << 30)
}

/// What work needing `need` bytes would do with `status`; `Fits` when the
/// memory is not known (tests, macOS).
pub fn check(need: u64, status: Option<MemoryStatus>) -> Verdict {
    let Some(s) = status else {
        return Verdict::Fits;
    };
    if need <= ALWAYS {
        return Verdict::Fits;
    }
    let room = s.available.saturating_sub(reserve(s.total));
    if need > room {
        return Verdict::Refused(format!(
            "This needs about {:.1} GB of memory and only {:.1} GB is free. \
             Close other captures or programs and try again.",
            gb(need),
            gb(room)
        ));
    }
    let free = s.physical.saturating_sub(working_room(s.total));
    if need > free {
        return Verdict::Slow(format!(
            "This needs about {:.1} GB of memory and {:.1} GB is free: your \
             computer may slow down while it runs.",
            gb(need),
            gb(free)
        ));
    }
    Verdict::Fits
}

/// Why work needing `need` bytes is refused; `None` when it may go ahead
/// (even if slowly).
pub fn problem(need: u64, status: Option<MemoryStatus>) -> Option<String> {
    match check(need, status) {
        Verdict::Refused(why) => Some(why),
        Verdict::Fits | Verdict::Slow(_) => None,
    }
}

/// Bytes of a `w` × `h` RGBA image.
pub fn image_bytes(w: u64, h: u64) -> u64 {
    w.saturating_mul(h).saturating_mul(4)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GB: u64 = 1 << 30;

    /// 16 GB of memory: 0.8 GB kept back from what can be committed, 1.6 GB
    /// kept free in memory.
    fn status(available: u64, physical: u64) -> Option<MemoryStatus> {
        Some(MemoryStatus {
            available,
            physical,
            total: 16 * GB,
        })
    }

    #[test]
    fn work_is_refused_past_what_can_be_committed_and_asked_about_past_the_memory_free() {
        let s = status(8 * GB, 4 * GB);
        assert_eq!(check(2 * GB, s), Verdict::Fits);
        assert!(matches!(check(3 * GB, s), Verdict::Slow(why) if why.contains("slow down")));
        let why = problem(8 * GB, s).unwrap();
        assert!(why.contains("8.0 GB") && why.contains("7.2 GB"), "{why}");
        // Slow work is not refused.
        assert_eq!(problem(3 * GB, s), None);
        // Unknown memory: allowed, as before.
        assert_eq!(check(u64::MAX, None), Verdict::Fits);
    }

    #[test]
    fn small_work_always_goes_ahead() {
        // Less free than the reserves: nothing large fits, no wrap-around.
        let low = status(100 << 20, 100 << 20);
        assert!(matches!(check(65 << 20, low), Verdict::Refused(_)));
        assert_eq!(check(1, low), Verdict::Fits);
        assert_eq!(check(64 << 20, low), Verdict::Fits);
    }
}
