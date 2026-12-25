//! `fetch-models DIR`: puts the text recognition models into DIR, downloading
//! those that are not there intact. `cargo xtask dist` runs it; in the xtask
//! itself this crate and its dependencies would be built for every task.

use peekture_ocr::Step;
use std::ops::ControlFlow;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let dir = std::env::args_os()
        .nth(1)
        .ok_or("usage: fetch-models DIR")?;
    let mut said = None;
    peekture_ocr::ensure_models(dir.as_ref(), &mut |step| {
        if let Step::Downloading { done, total } = step
            && said != Some(done / 1_000_000)
        {
            said = Some(done / 1_000_000);
            eprintln!("{} of {} MB", done / 1_000_000, total / 1_000_000);
        }
        ControlFlow::Continue(())
    })?;
    Ok(())
}
