//! What the fuzzers of the window and of the canvas share: random numbers,
//! what must hold of a capture and its undo steps, and leaving out inputs
//! until the fewest that still fail are left.

use peekture_doc::Document;
use peekture_engine::History;
use std::collections::HashMap;

/// The document of a tab (its id) in each state its history named.
pub type States = HashMap<(u64, u64), Document>;

/// xorshift64*: deterministic, so a failure names a seed that reproduces it.
pub struct Rng(pub u64);

impl Rng {
    pub fn below(&mut self, n: usize) -> usize {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        (self.0.wrapping_mul(0x2545_F491_4F6C_DD1D) >> 16) as usize % n.max(1)
    }
    pub fn one_in(&mut self, n: usize) -> bool {
        self.below(n) == 0
    }
    pub fn pick<T: Copy>(&mut self, items: &[T]) -> T {
        items[self.below(items.len())]
    }
}

/// The same to the user: the pixels, and what is drawn over them.
pub fn same(a: &Document, b: &Document) -> bool {
    (std::sync::Arc::ptr_eq(&a.base, &b.base) || a.base == b.base)
        && a.objects == b.objects
        && a.effects == b.effects
        && a.corner_radius == b.corner_radius
        && a.canvas_color == b.canvas_color
        // The image within a canvas that grew: where it shrinks back to.
        && a.original == b.original
}

pub fn differs(a: &Document, b: &Document) -> String {
    if a.base.dimensions() != b.base.dimensions() {
        return format!("size {:?} / {:?}", a.base.dimensions(), b.base.dimensions());
    }
    if a.objects != b.objects {
        for (x, y) in a.objects.iter().zip(&b.objects) {
            if x != y {
                let style = if x.style == y.style { "" } else { ", style" };
                return format!("{:?} / {:?}{style}", x.kind, y.kind);
            }
        }
        return format!("{} / {} objects", a.objects.len(), b.objects.len());
    }
    "pixels, effects or colours".into()
}

/// The state a step just undone led to.
fn back_to(history: &peekture_engine::History, doc: &Document) -> Result<Document, String> {
    let (mut history, mut doc) = (history.clone(), doc.clone());
    history.redo(&mut doc)?;
    Ok(doc)
}

/// The kind of failure: what stays the same while inputs are left out.
pub fn sort_of(e: &str) -> &str {
    e.split([':', '“']).next().unwrap_or(e)
}

/// What must hold of `end`, the document of tab `id`, once nothing is in
/// progress: its file opens as the same, every undo step changes something
/// and leads to a state as it was, and redone it is the same again.
pub fn check_history(
    id: u64,
    end: &Document,
    history: &History,
    states: &States,
) -> Result<(), String> {
    let bytes = peekture_io::to_bytes(end).map_err(|e| format!("save: {e}"))?;
    let back = peekture_io::from_bytes(&bytes).map_err(|e| format!("reopen: {e}"))?;
    if !same(&back, end) {
        return Err(format!("saved as another: {}", differs(end, &back)));
    }
    let (mut history, mut doc) = (history.clone(), end.clone());
    let mut n = 0;
    while let Some(label) = history.undo(&mut doc)? {
        n += 1;
        let after = if n == 1 {
            end
        } else {
            &back_to(&history, &doc)?
        };
        // Turned over, a blank image is the same, and one a pixel wide may be.
        let turned = label.starts_with("Flip") || label.starts_with("Rotate");
        let mut pixels = doc.base.pixels();
        let first = pixels.next();
        let plain = doc.width().min(doc.height()) == 1 || pixels.all(|p| Some(p) == first);
        if !(turned && plain) && same(after, &doc) {
            return Err(format!("a step that changes nothing: “{label}”"));
        }
        if let Some(was) = states.get(&(id, history.state()))
            && !same(was, &doc)
        {
            return Err(format!(
                "undoing “{label}” gives another state: {}",
                differs(was, &doc)
            ));
        }
    }
    for _ in 0..n {
        history.redo(&mut doc)?;
    }
    if !same(end, &doc) {
        return Err(format!("redone to another: {}", differs(end, &doc)));
    }
    Ok(())
}

/// Leaves out inputs as long as `run` fails the same way: it says after how
/// many, and why.
pub fn fewest<A: Clone, F: Fn(&[A]) -> Option<(usize, String)>>(
    mut acts: Vec<A>,
    mut why: String,
    run: F,
) -> (Vec<A>, String) {
    let mut size = acts.len().div_ceil(2);
    while size > 0 {
        let mut i = 0;
        while i < acts.len() {
            let mut fewer = acts.clone();
            fewer.drain(i..(i + size).min(acts.len()));
            match run(&fewer) {
                Some((n, e)) if sort_of(&e) == sort_of(&why) => {
                    fewer.truncate(n);
                    (acts, why) = (fewer, e);
                }
                _ => i += size,
            }
        }
        size = if size == 1 { 0 } else { size.div_ceil(2) };
    }
    (acts, why)
}

pub fn report<A: std::fmt::Debug>(acts: &[A], why: &str) -> String {
    let acts: Vec<String> = acts.iter().map(|a| format!("  {a:?}")).collect();
    format!("{why}\n{}", acts.join("\n"))
}

/// Runs `f` with the random numbers of `count` seeds, or as many as
/// `PEEKTURE_FUZZ` says, from `PEEKTURE_FUZZ_FROM` on, and fails with what it
/// reports.
pub fn each_seed(count: u64, f: impl Fn(u64, &mut Rng) -> Option<String> + Sync) {
    let number = |name: &str| std::env::var(name).ok().and_then(|v| v.parse::<u64>().ok());
    let count = number("PEEKTURE_FUZZ").unwrap_or(count);
    let from = number("PEEKTURE_FUZZ_FROM").unwrap_or(1);
    let next = std::sync::atomic::AtomicU64::new(from);
    let failures = std::sync::Mutex::new(Vec::new());
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let seed = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    if seed >= from + count {
                        return;
                    }
                    let mut r = Rng(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
                    if let Some(e) = f(seed, &mut r) {
                        failures.lock().unwrap().push(format!("seed {seed}: {e}"));
                    }
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    assert!(failures.is_empty(), "{}", failures.join("\n\n"));
}
