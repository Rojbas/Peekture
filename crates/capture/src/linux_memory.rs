//! The memory a program can still get on Linux, from the text of the files
//! where the kernel says so.

#[cfg(target_os = "linux")]
pub fn status() -> Option<(u64, u64, u64)> {
    let read = |p: &std::path::Path| std::fs::read_to_string(p).unwrap_or_default();
    let info = read("/proc/meminfo".as_ref());
    let overcommit = read("/proc/sys/vm/overcommit_memory".as_ref());
    let root = std::path::Path::new("/sys/fs/cgroup");
    let own = read("/proc/self/cgroup".as_ref());
    // Each group above it limits the program too.
    let groups: Vec<Group> = root
        .join(group_path(&own))
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .map(|dir| Group {
            max: read(&dir.join("memory.max")),
            current: read(&dir.join("memory.current")),
            stat: read(&dir.join("memory.stat")),
        })
        .collect();
    status_from(&info, &overcommit, &groups)
}

/// What a control group (version 2) says of its memory: the files
/// `memory.max`, `memory.current` and `memory.stat`, empty when missing.
struct Group {
    max: String,
    current: String,
    stat: String,
}

/// The program's group in `/proc/self/cgroup` (its line `0::/path`), below
/// the folder of all groups.
fn group_path(own: &str) -> &str {
    let path = own.lines().find_map(|l| l.strip_prefix("0::"));
    path.unwrap_or_default().trim_start_matches('/')
}

/// The number after `key` in lines of a name and a number.
fn number(text: &str, key: &str) -> Option<u64> {
    text.lines().find_map(|l| {
        let mut words = l.split_whitespace();
        (words.next()? == key).then(|| words.next()?.parse().ok())?
    })
}

/// What can still be had, what is free in memory, and the total.
fn status_from(info: &str, overcommit: &str, groups: &[Group]) -> Option<(u64, u64, u64)> {
    let bytes = |key: &str| number(info, key).map(|kb| kb.saturating_mul(1024));
    let mut free = bytes("MemAvailable:")?;
    let mut total = bytes("MemTotal:")?;
    let mut available = free.saturating_add(bytes("SwapFree:").unwrap_or(0));
    // 2: the system promises no more than it has; past the limit an
    // allocation fails, however much memory is free.
    if overcommit.trim() == "2"
        && let (Some(limit), Some(promised)) = (bytes("CommitLimit:"), bytes("Committed_AS:"))
    {
        available = available.min(limit.saturating_sub(promised));
    }
    for g in groups {
        // "max": no limit.
        let (Ok(max), Ok(current)) = (g.max.trim().parse::<u64>(), g.current.trim().parse()) else {
            continue;
        };
        // Files kept in memory count as used, but make way when it runs short.
        let cached = number(&g.stat, "inactive_file").unwrap_or(0);
        let left = max.saturating_sub(u64::saturating_sub(current, cached));
        free = free.min(left);
        available = available.min(left);
        total = total.min(max);
    }
    Some((available, free, total))
}

#[cfg(test)]
mod tests {
    use super::*;

    const INFO: &str = "MemTotal:       16000 kB\nMemFree:          900 kB\n\
        MemAvailable:    8000 kB\nSwapFree:        2000 kB\n\
        CommitLimit:    10000 kB\nCommitted_AS:    7000 kB\n";
    const KB: u64 = 1024;

    fn group(max: &str, current: u64, cached: u64) -> Group {
        Group {
            max: format!("{max}\n"),
            current: format!("{current}\n"),
            stat: format!("anon 5\ninactive_file {cached}\nactive_file 7\n"),
        }
    }

    #[test]
    fn the_memory_free_is_what_the_system_and_the_group_allow() {
        let plain = Some((10_000 * KB, 8000 * KB, 16_000 * KB));
        assert_eq!(status_from(INFO, "0\n", &[]), plain);
        assert_eq!(status_from(INFO, "", &[group("max", 5, 0)]), plain);
        // No group files, or ones that make no sense.
        let none = Group {
            max: String::new(),
            current: String::new(),
            stat: String::new(),
        };
        assert_eq!(status_from(INFO, "1\n", &[none]), plain);
        assert_eq!(status_from("MemTotal: 5 kB\n", "0", &[]), None);

        // Nothing promised past the commit limit.
        let strict = status_from(INFO, "2\n", &[]);
        assert_eq!(strict, Some((3000 * KB, 8000 * KB, 16_000 * KB)));

        // The narrowest group counts, its file cache as free.
        let max = (4000 * KB).to_string();
        let groups = [group("max", 1, 0), group(&max, 3000 * KB, 500 * KB)];
        let limited = Some((1500 * KB, 1500 * KB, 4000 * KB));
        assert_eq!(status_from(INFO, "0\n", &groups), limited);
        let over = [group(&max, 5000 * KB, 0)];
        assert_eq!(status_from(INFO, "0\n", &over), Some((0, 0, 4000 * KB)));
    }

    #[test]
    fn the_programs_group_is_found() {
        assert_eq!(group_path("0::/user.slice/a.scope\n"), "user.slice/a.scope");
        assert_eq!(group_path("5:cpu:/x\n0::/\n"), "");
        assert_eq!(group_path("4:memory:/x\n"), "");
    }
}
