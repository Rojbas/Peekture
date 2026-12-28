//! Document commands: every discrete edit the editor can make, by id, with
//! JSON parameters and a JSON result.
//!
//! The UI's menus, shortcuts and context menus, the CLI and (later) the
//! control channel all reach the same [`CommandSpec`]s, so a feature has one
//! implementation. Ids follow the menu they live in (`image.rotate`,
//! `edit.selectAll`). Parameters arrive from outside (files, scripts,
//! agents) and are hostile: commands check them and return a
//! [`CommandError`], they never panic. A command records at most one undo
//! step.

use crate::lift::{LiftFill, LiftShape, MAX_POINTS};
use crate::{History, ops};
use peekture_doc::{Document, Effect, Object, ObjectKind, Pt, Rect, Style};
use serde_json::{Map, Value, json};

// The limits live in `peekture-doc`, so the renderer keeps to them too.
pub use peekture_doc::{MAX_PIXELS, MAX_SIDE, size_allowed};

/// Why `w` × `h` is refused, for error messages.
pub fn size_problem(w: u64, h: u64) -> String {
    format!(
        "the image would be {w} × {h} pixels; at most {} megapixels and {MAX_SIDE} pixels a side",
        MAX_PIXELS / 1_000_000
    )
}
/// Largest magnitude of any number in a command's parameters.
const MAX_NUMBER: f64 = 1_000_000.0;
/// Deepest nesting of arrays and objects in a command's parameters.
const MAX_DEPTH: usize = 16;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandError(pub String);

impl CommandError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl std::fmt::Display for CommandError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for CommandError {}

pub type Result<T> = std::result::Result<T, CommandError>;

/// The document a command acts on, with its history and the selection.
pub struct Session<'a> {
    pub doc: &'a mut Document,
    pub history: &'a mut History,
    /// Selected object ids, primary first. Commands may change it.
    pub selection: Vec<u64>,
    /// The whole image is selected, as one area, and no object by itself.
    pub whole: bool,
    /// The document changed (an edit was recorded, undone or redone).
    pub changed: bool,
    /// The image size changed: views should zoom to fit again.
    pub resized: bool,
    /// A short message for the status bar.
    pub status: Option<String>,
    /// The memory free for large work; `None` (unknown) allows all, as in
    /// tests and the command line.
    pub memory: Option<crate::memory::MemoryStatus>,
    /// Work that fits but may slow the computer down stops (before changing
    /// anything) instead of going ahead with a warning, so the user can be
    /// asked: set for what the user starts in the Editor.
    pub ask_if_slow: bool,
    /// Why the command stopped to ask, and the memory it needs.
    pub slow: Option<(String, u64)>,
    /// Work up to this size was already confirmed for this capture: it goes
    /// ahead with a warning, not asked about again.
    pub slow_approved: u64,
}

impl<'a> Session<'a> {
    /// Refuse work needing `need` bytes when that much memory is not free:
    /// an allocation that fails ends the program.
    pub fn room_for(&mut self, need: u64) -> Result<()> {
        use crate::memory::Verdict;
        match crate::memory::check(need, self.memory) {
            Verdict::Fits => Ok(()),
            Verdict::Refused(why) => Err(CommandError::new(why)),
            Verdict::Slow(why) if self.ask_if_slow && need > self.slow_approved => {
                self.slow = Some((why.clone(), need));
                Err(CommandError::new(why))
            }
            Verdict::Slow(why) => {
                self.status = Some(why);
                Ok(())
            }
        }
    }

    /// Bytes of the image now.
    fn image_bytes(&self) -> u64 {
        crate::memory::image_bytes(u64::from(self.doc.width()), u64::from(self.doc.height()))
    }

    /// Room for the first object on a capture with nothing drawn on it: it
    /// is then shown from a rendered copy, not from its own pixels.
    fn room_for_first_object(&mut self) -> Result<()> {
        let d = &*self.doc;
        if d.objects.is_empty() && d.effects.is_empty() && d.corner_radius < 0.5 {
            self.room_for(self.image_bytes())?;
        }
        Ok(())
    }

    pub fn new(doc: &'a mut Document, history: &'a mut History, selection: Vec<u64>) -> Self {
        Self {
            doc,
            history,
            selection,
            whole: false,
            changed: false,
            resized: false,
            status: None,
            memory: None,
            ask_if_slow: false,
            slow: None,
            slow_approved: 0,
        }
    }

    /// Run `f` on the document and record it as one undo step named `label`.
    /// On error, or when the result would be too large, the document is left
    /// as it was.
    pub fn edit<T>(
        &mut self,
        label: &str,
        f: impl FnOnce(&mut Document) -> Result<T>,
    ) -> Result<T> {
        let before = self.doc.clone();
        let size = (self.doc.width(), self.doc.height());
        let out = f(self.doc).and_then(|v| {
            self.doc.align_to_pixels();
            // Refused before it is done: the object went where the canvas
            // then could not grow to, out of sight
            // (`a_move_without_room_to_grow_changes_nothing`). Slow is only
            // said, as for a drag: each copy at the edge grows the canvas a
            // little, and asked again (`copies_at_the_edge_ask_nothing`).
            let ask = std::mem::replace(&mut self.ask_if_slow, false);
            let room = growth_need(&before, self.doc).and_then(|need| self.room_for(need));
            self.ask_if_slow = ask;
            room.map(|()| v)
        });
        match out {
            Ok(v) => {
                if self.history.push(label, before, self.doc) {
                    self.changed = true;
                    self.resized |= size != (self.doc.width(), self.doc.height());
                }
                Ok(v)
            }
            Err(e) => {
                *self.doc = before;
                Err(e)
            }
        }
    }

    /// The selection, without ids that no longer exist.
    fn live_selection(&self) -> Vec<u64> {
        self.selection
            .iter()
            .copied()
            .filter(|id| self.doc.get(*id).is_some())
            .collect()
    }
}

/// Why a command is unavailable, for greyed-out menu items.
pub type Enabled = fn(&Session) -> std::result::Result<(), &'static str>;

pub struct CommandSpec {
    /// Stable id, `<menu>.<camelCaseName>`.
    pub id: &'static str,
    /// Menu label.
    pub label: &'static str,
    /// Where the command sits in the menus, `/`-separated ("Image/Rotate").
    pub menu: &'static str,
    /// Keyboard shortcuts, the first one shown in menus ("Ctrl+Shift+T").
    pub keys: &'static [&'static str],
    /// The parameters, `{"name":type=default}`; what agents read, and the
    /// only names the command takes ([`check_names`]).
    pub params: &'static str,
    pub enabled: Enabled,
    pub run: fn(&mut Session, &Value) -> Result<Value>,
}

impl CommandSpec {
    /// The first shortcut, for menus.
    pub fn shortcut(&self) -> Option<&'static str> {
        self.keys.first().copied()
    }
}

impl std::fmt::Debug for CommandSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CommandSpec").field("id", &self.id).finish()
    }
}

/// Every document command.
pub fn specs() -> &'static [CommandSpec] {
    SPECS
}

pub fn find(id: &str) -> Option<&'static CommandSpec> {
    SPECS.iter().find(|c| c.id == id)
}

/// Check `params`, the command's enabled state, then run it.
pub fn execute(s: &mut Session, c: &CommandSpec, params: &Value) -> Result<Value> {
    check_params(params)?;
    check_names(params, c.params)?;
    (c.enabled)(s).map_err(CommandError::new)?;
    guarded(s, c.label, |s| (c.run)(s, params))
}

/// Run `f`, turning a panic (a bug) into an error that leaves the document,
/// its history and the selection as they were.
fn guarded(
    s: &mut Session,
    label: &str,
    f: impl FnOnce(&mut Session) -> Result<Value>,
) -> Result<Value> {
    let doc = s.doc.clone();
    let history = s.history.clone();
    let selection = s.selection.clone();
    let whole = s.whole;
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| f(s))) {
        Ok(out) => out,
        Err(payload) => {
            *s.doc = doc;
            *s.history = history;
            s.selection = selection;
            s.whole = whole;
            s.changed = false;
            s.resized = false;
            s.status = None;
            Err(CommandError::new(format!(
                "{}; the image was left as it was.",
                panic_message(label, payload.as_ref())
            )))
        }
    }
}

/// Look up `id` and [`execute`] it.
pub fn execute_id(s: &mut Session, id: &str, params: &Value) -> Result<Value> {
    let c = find(id).ok_or_else(|| CommandError::new(format!("unknown command “{id}”")))?;
    execute(s, c, params)
}

/// Parameters are a JSON object (or null) of bounded depth whose numbers
/// are all of a sane size.
pub fn check_params(params: &Value) -> Result<()> {
    fn walk(v: &Value, depth: usize) -> Result<()> {
        if depth > MAX_DEPTH {
            return Err(CommandError::new("parameters are nested too deeply"));
        }
        match v {
            Value::Number(n) => match n.as_f64() {
                Some(f) if f.is_finite() && f.abs() <= MAX_NUMBER => Ok(()),
                _ => Err(CommandError::new(format!("number out of range: {n}"))),
            },
            Value::Array(a) => a.iter().try_for_each(|x| walk(x, depth + 1)),
            Value::Object(o) => o.values().try_for_each(|x| walk(x, depth + 1)),
            _ => Ok(()),
        }
    }
    match params {
        Value::Null | Value::Object(_) => walk(params, 0),
        _ => Err(CommandError::new("parameters must be a JSON object")),
    }
}

/// The parameters that `doc`, a command's [`CommandSpec::params`], names: each
/// `"name":` in the outermost braces.
pub fn param_names(doc: &str) -> Vec<&str> {
    let (mut names, mut braces, mut brackets) = (Vec::new(), 0, 0);
    let mut parts = doc.split('"');
    let mut plain = parts.next().unwrap_or_default();
    while let (Some(quoted), Some(next)) = (parts.next(), parts.next()) {
        for c in plain.chars() {
            match c {
                '{' => braces += 1,
                '}' => braces -= 1,
                '[' => brackets += 1,
                ']' => brackets -= 1,
                _ => {}
            }
        }
        if (braces, brackets) == (1, 0) && next.starts_with(':') {
            names.push(quoted);
        }
        plain = next;
    }
    names
}

/// Refuse a parameter that `doc` does not name: skipped, a typo in a script
/// did something else than asked, without a word (`object.move {"dX":5}`).
/// `every_documented_parameter_is_read` keeps `doc` and the commands in step.
pub fn check_names(params: &Value, doc: &str) -> Result<()> {
    let names = param_names(doc);
    let mut given = params.as_object().into_iter().flat_map(|o| o.keys());
    match given.find(|k| !names.contains(&k.as_str())) {
        None => Ok(()),
        Some(k) if names.is_empty() => Err(bad(format!(
            "unknown parameter “{k}”: this command takes none"
        ))),
        Some(k) => Err(bad(format!(
            "unknown parameter “{k}”: this command takes {}",
            names.join(", ")
        ))),
    }
}

/// "Rotate failed (index out of bounds)": what a caught panic tells the user.
pub fn panic_message(label: &str, payload: &(dyn std::any::Any + Send)) -> String {
    let why = payload
        .downcast_ref::<&str>()
        .map(|m| (*m).to_owned())
        .or_else(|| payload.downcast_ref::<String>().cloned())
        .unwrap_or_else(|| "unknown error".into());
    format!("{} failed ({why})", label.trim_end_matches('…'))
}

/// The size of the canvas once it has grown (or shrunk) to fit the objects
/// of `doc`.
pub fn fitted_size(doc: &Document) -> (u64, u64) {
    let (l, t, r, b) = ops::fit_canvas_growth(doc).unwrap_or_default();
    // The growths saturate: a huge extent is refused, not wrapped.
    let side =
        |len: u32, a: i32, b: i32| (i64::from(len) + i64::from(a) + i64::from(b)).max(1) as u64;
    (side(doc.width(), l, r), side(doc.height(), t, b))
}

/// The memory it takes to grow the canvas around the objects of `doc` (the
/// new image and its render), that was `before`; or why the image cannot be
/// that large. 0 when the canvas does not grow, or no more than it wanted
/// already, when memory was short. An image too large already, from a file,
/// may stay so: its objects can be deleted and changed
/// (`what_fits_stays_editable`). The one check of the Editor and the
/// commands: with two, what one accepted the other refused.
pub fn growth_need(before: &Document, doc: &Document) -> Result<u64> {
    // As exported: a border or shadow grows the image (a border a million
    // pixels wide asked for terabytes and ended the program).
    let exported = |d: &Document| {
        let (w, h) = fitted_size(d);
        peekture_render::effects_size(w, h, &d.effects)
    };
    let ((w, h), (was_w, was_h)) = (exported(doc), exported(before));
    let larger = w.max(h) > was_w.max(was_h) || w.saturating_mul(h) > was_w.saturating_mul(was_h);
    if larger && !size_allowed(w, h) {
        return Err(CommandError::new(size_problem(w, h)));
    }
    let need = |d: &Document| {
        let grows = ops::fit_canvas_growth(d)
            .is_some_and(|(l, t, r, b)| [l, t, r, b].iter().any(|side| *side > 0));
        let (w, h) = fitted_size(d);
        if grows {
            crate::memory::image_bytes(w, h).saturating_mul(2)
        } else {
            0
        }
    };
    let now = need(doc);
    Ok(if now > need(before) { now } else { 0 })
}

// ------------------------------------------------------------ parameters

fn bad(msg: impl Into<String>) -> CommandError {
    CommandError::new(msg)
}

fn field<'v>(p: &'v Value, key: &str) -> Option<&'v Value> {
    p.get(key).filter(|v| !v.is_null())
}

fn num(p: &Value, key: &str) -> Result<Option<f64>> {
    match field(p, key) {
        None => Ok(None),
        Some(v) => v
            .as_f64()
            .map(Some)
            .ok_or_else(|| bad(format!("“{key}” must be a number"))),
    }
}

fn req_num(p: &Value, key: &str) -> Result<f64> {
    num(p, key)?.ok_or_else(|| bad(format!("missing “{key}”")))
}

/// A whole number in `range`.
fn int_in(p: &Value, key: &str, range: std::ops::RangeInclusive<i64>) -> Result<Option<i64>> {
    let Some(v) = num(p, key)? else {
        return Ok(None);
    };
    if v.fract() != 0.0 || !range.contains(&(v as i64)) {
        return Err(bad(format!(
            "“{key}” must be a whole number from {} to {}",
            range.start(),
            range.end()
        )));
    }
    Ok(Some(v as i64))
}

fn flag(p: &Value, key: &str) -> Result<Option<bool>> {
    match field(p, key) {
        None => Ok(None),
        Some(v) => v
            .as_bool()
            .map(Some)
            .ok_or_else(|| bad(format!("“{key}” must be true or false"))),
    }
}

fn text<'v>(p: &'v Value, key: &str) -> Result<Option<&'v str>> {
    match field(p, key) {
        None => Ok(None),
        Some(v) => v
            .as_str()
            .map(Some)
            .ok_or_else(|| bad(format!("“{key}” must be a string"))),
    }
}

/// `ids` from the parameters, or the selection. Unknown ids are an error.
fn target_ids(s: &Session, p: &Value) -> Result<Vec<u64>> {
    let Some(v) = field(p, "ids") else {
        return Ok(s.live_selection());
    };
    let arr = v
        .as_array()
        .ok_or_else(|| bad("“ids” must be an array of object ids"))?;
    let mut ids = Vec::with_capacity(arr.len().min(s.doc.objects.len()));
    for x in arr {
        let id = x
            .as_u64()
            .ok_or_else(|| bad("“ids” must be an array of object ids"))?;
        if s.doc.get(id).is_none() {
            return Err(bad(format!("no object with id {id}")));
        }
        if !ids.contains(&id) {
            ids.push(id);
        }
    }
    Ok(ids)
}

/// Deserialize `v` into `T`, starting from `base`'s fields. `T` must write all
/// of its fields: one that is not there is refused.
fn merged<T: serde::Serialize + serde::de::DeserializeOwned>(
    base: &T,
    v: &Value,
    what: &str,
) -> Result<T> {
    let mut out = serde_json::to_value(base).map_err(|e| bad(e.to_string()))?;
    match (out.as_object_mut(), v.as_object()) {
        (Some(o), Some(patch)) => {
            for (k, x) in patch {
                match o.get_mut(k) {
                    Some(field) => *field = x.clone(),
                    None => return Err(bad(format!("“{what}” has no “{k}”"))),
                }
            }
        }
        _ => return Err(bad(format!("“{what}” must be a JSON object"))),
    }
    serde_json::from_value(out).map_err(|e| bad(format!("bad “{what}”: {e}")))
}

fn style_param(p: &Value, base: &Style) -> Result<Option<Style>> {
    let Some(v) = field(p, "style") else {
        return Ok(None);
    };
    let mut s: Style = merged(base, v, "style")?;
    // Only a number the patch changes must be in range: resizing the image
    // can leave a width or font size outside it (a 10 × enlargement makes a
    // 50 px line 500 px wide), and such an object must still take a new
    // colour (`a_resized_object_takes_a_style_change`).
    let mut was = base.clone();
    let out_of_range = style_numbers(&mut s)
        .iter()
        .zip(style_numbers(&mut was))
        .any(|((x, lo, hi, _), (old, ..))| {
            x.to_bits() != old.to_bits() && !(x.is_finite() && (*lo..=*hi).contains(&**x))
        });
    if out_of_range {
        return Err(bad("“style” has a value out of range"));
    }
    Ok(Some(s))
}

/// The widest line, the largest font and the strongest blur a style command
/// sets, and so the panel's sliders.
pub const MAX_WIDTH: f32 = 400.0;
pub const MAX_FONT_SIZE: f32 = 1000.0;
pub const MAX_INTENSITY: f32 = 1000.0;

/// Each number of a style, with the range the style commands accept for
/// it ([`style_param`] refuses a style outside these), and whether
/// resizing the image scales it ([`Object::scale`]; the intensity only for
/// a blur, where it is the radius or pixel block). A file's styles are
/// brought into the same ranges when it opens ([`numbers_into_range`]),
/// except that a number resizing scales may be anywhere from 0 to
/// [`MAX_NUMBER`]: a 10 × enlargement makes a 50 px line 500 px wide, and
/// the file saved from it keeps it so
/// (`a_file_with_numbers_out_of_range_opens_and_saves_within_range` in
/// `peekture-io`).
fn style_numbers(s: &mut Style) -> [(&mut f32, f32, f32, bool); 9] {
    let max = MAX_NUMBER as f32;
    [
        (&mut s.width, 0.0, MAX_WIDTH, true),
        (&mut s.opacity, 0.0, 1.0, false),
        (&mut s.font_size, 1.0, MAX_FONT_SIZE, true),
        // Any blur strength renders at once (the renderer caps the radius:
        // `a_huge_blur_intensity_renders_at_once`), so a resized one is kept.
        (&mut s.intensity, 0.0, MAX_INTENSITY, true),
        (&mut s.zoom, 0.1, 64.0, false),
        (&mut s.start_size, -max, max, false),
        (&mut s.end_size, -max, max, false),
        (&mut s.dim, -max, max, false),
        (
            &mut s.fold,
            peekture_doc::MIN_FOLD,
            peekture_doc::MAX_FOLD,
            false,
        ),
    ]
}

/// Bring each number of `s` into the range a style command may set
/// (`style_numbers`); a number that is not finite takes its default. For a
/// tool's own style: an object's style may be outside these after a resize,
/// and must not become the style new objects are drawn with
/// (`a_resized_objects_style_is_kept_in_range_for_the_tool` in `peekture-ui`).
pub fn style_into_range(s: &mut Style) {
    let mut defaults = Style::default();
    let defaults = style_numbers(&mut defaults).map(|(d, ..)| *d);
    for ((x, lo, hi, _), d) in style_numbers(s).into_iter().zip(defaults) {
        *x = if x.is_finite() { x.clamp(lo, hi) } else { d };
    }
}

/// Bring each number of a style read from a file into the range a file may hold
/// ([`style_numbers`]): what resizing scales, up to [`MAX_NUMBER`]. For an
/// object of a document, and a Quick Style saved from one.
pub fn saved_style_into_range(s: &mut Style) {
    each_saved_style_number(s, &mut bring);
}

/// Calls `f` with each number of a saved style or document, the lowest and
/// highest it may be, and its default.
type EachNumber<'a> = &'a mut dyn FnMut(&mut f32, f32, f32, f32);

fn bring(x: &mut f32, lo: f32, hi: f32, default: f32) {
    *x = if x.is_finite() {
        x.clamp(lo, hi)
    } else {
        default
    };
}

fn each_saved_style_number(s: &mut Style, f: EachNumber) {
    let max = MAX_NUMBER as f32;
    let mut defaults = Style::default();
    let defaults = style_numbers(&mut defaults).map(|(d, ..)| *d);
    for ((x, lo, hi, scaled), d) in style_numbers(s).into_iter().zip(defaults) {
        let (lo, hi) = if scaled { (0.0, max) } else { (lo, hi) };
        f(x, lo, hi, d);
    }
}

/// Farthest from the origin a coordinate of an opened document may be: a
/// thousand times the longest image side, which no real object comes near,
/// and far enough below `f32::MAX` that moving and scaling stay finite.
pub const MAX_COORDINATE: f32 = 1000.0 * MAX_SIDE as f32;

/// Bring every number of a document read from a file into the range that
/// commands give it: each style number into `style_numbers`' range (0 to
/// [`MAX_NUMBER`] for the width and the font size, which resizing scales), each
/// coordinate within [`MAX_COORDINATE`], each effect setting and the corner
/// radius within what a command's parameters may hold. A value that is not
/// finite takes its default (0 for a coordinate or an effect setting).
///
/// JSON has no infinity, but a number too big for `f32` (`1e39`) reads as
/// one; it was saved back as `null`, and the saved file then failed to open
/// (`a_file_with_numbers_out_of_range_opens_and_saves_within_range` in
/// `peekture-io`).
pub fn numbers_into_range(doc: &mut Document) {
    for o in &mut doc.objects {
        match &mut o.kind {
            ObjectKind::Spotlight { corners, .. } => corners.truncate(MAX_POINTS),
            // The next step's number is one more.
            ObjectKind::Step { number, .. } => *number = (*number).min(MAX_NUMBER as u32),
            _ => {}
        }
    }
    each_number(doc, &mut bring);
}

/// Give each number of `doc` that is not finite its default, and leave every
/// other as it is: for a document about to be saved
/// (`a_document_with_numbers_that_are_not_finite_saves_a_file_that_opens` in
/// `peekture-io`). Whether there was one.
pub fn numbers_finite(doc: &mut Document) -> bool {
    let mut any = false;
    each_number(doc, &mut |x, _, _, default| {
        if !x.is_finite() {
            *x = default;
            any = true;
        }
    });
    any
}

fn each_number(doc: &mut Document, f: EachNumber) {
    fn coordinate(p: &mut Pt, f: EachNumber) {
        f(&mut p.x, -MAX_COORDINATE, MAX_COORDINATE, 0.0);
        f(&mut p.y, -MAX_COORDINATE, MAX_COORDINATE, 0.0);
    }
    for o in &mut doc.objects {
        each_saved_style_number(&mut o.style, f);
        o.for_each_point_mut(|p| coordinate(p, f));
        match &mut o.kind {
            ObjectKind::Spotlight { corners, .. } => {
                for c in corners {
                    f(&mut c.x, 0.0, 1.0, 0.0);
                    f(&mut c.y, 0.0, 1.0, 0.0);
                }
            }
            ObjectKind::Step { turn, stretch, .. } => {
                f(turn, -360.0, 360.0, Object::STEP_TURN);
                if let Some(s) = stretch {
                    f(&mut s.x, -1.0, 1.0, 1.0);
                    f(&mut s.y, Object::STEP_STRETCH, 1.0, 1.0);
                }
            }
            _ => {}
        }
    }
    if let Some(r) = &mut doc.original {
        coordinate(&mut r.min, f);
        coordinate(&mut r.max, f);
    }
    let max = MAX_NUMBER as f32;
    let mut setting = |x: &mut f32| f(x, -max, max, 0.0);
    setting(&mut doc.corner_radius);
    for e in &mut doc.effects {
        match e {
            Effect::Border { width, .. } => setting(width),
            Effect::Shadow { offset, blur, .. } => {
                setting(offset);
                setting(blur);
            }
            Effect::TornEdge { size, .. } => setting(size),
            Effect::ColorAdjust {
                brightness,
                contrast,
                saturation,
            } => {
                setting(brightness);
                setting(contrast);
                setting(saturation);
            }
            Effect::Watermark { opacity, .. } => setting(opacity),
            Effect::Grayscale | Effect::Sepia | Effect::Invert | Effect::CaptureInfo { .. } => {}
        }
    }
}

// ---------------------------------------------------------- availability

fn always(_: &Session) -> std::result::Result<(), &'static str> {
    Ok(())
}

fn can_undo(s: &Session) -> std::result::Result<(), &'static str> {
    if s.history.can_undo() {
        Ok(())
    } else {
        Err("There is nothing to undo.")
    }
}

fn can_redo(s: &Session) -> std::result::Result<(), &'static str> {
    if s.history.can_redo() {
        Ok(())
    } else {
        Err("There is nothing to redo.")
    }
}

fn has_objects(s: &Session) -> std::result::Result<(), &'static str> {
    if s.doc.objects.is_empty() {
        Err("The image has no objects.")
    } else {
        Ok(())
    }
}

fn has_selection(s: &Session) -> std::result::Result<(), &'static str> {
    if s.live_selection().is_empty() {
        Err("Select one or more objects first.")
    } else {
        Ok(())
    }
}

fn has_any_selection(s: &Session) -> std::result::Result<(), &'static str> {
    if s.whole { Ok(()) } else { has_selection(s) }
}

// --------------------------------------------------------------- commands

fn undo(s: &mut Session, _: &Value) -> Result<Value> {
    // A step's old pixels are kept packed: unpacked, they need room.
    s.room_for(s.history.undo_needs())?;
    let size = (s.doc.width(), s.doc.height());
    let label = s.history.undo(s.doc).map_err(CommandError::new)?;
    if let Some(l) = &label {
        s.changed = true;
        s.resized = size != (s.doc.width(), s.doc.height());
        s.selection.clear();
        s.status.get_or_insert(format!("Undo {l}"));
    }
    Ok(json!({ "undone": label }))
}

fn redo(s: &mut Session, _: &Value) -> Result<Value> {
    s.room_for(s.history.redo_needs())?;
    let size = (s.doc.width(), s.doc.height());
    let label = s.history.redo(s.doc).map_err(CommandError::new)?;
    if let Some(l) = &label {
        s.changed = true;
        s.resized = size != (s.doc.width(), s.doc.height());
        s.selection.clear();
        s.status.get_or_insert(format!("Redo {l}"));
    }
    Ok(json!({ "redone": label }))
}

fn revert(s: &mut Session, _: &Value) -> Result<Value> {
    s.room_for(s.history.revert_needs())?;
    let size = (s.doc.width(), s.doc.height());
    let n = s.history.revert(s.doc).map_err(CommandError::new)?;
    s.changed |= n > 0;
    s.resized = size != (s.doc.width(), s.doc.height());
    s.selection.clear();
    Ok(json!({ "undone": n }))
}

fn select(s: &mut Session, p: &Value) -> Result<Value> {
    s.selection = target_ids(s, p)?;
    s.whole = false;
    Ok(json!({ "selection": s.selection }))
}

/// Selects the image as one area, whatever is on it: Delete empties it,
/// Flatten takes every object.
fn select_all(s: &mut Session, _: &Value) -> Result<Value> {
    s.selection.clear();
    s.whole = true;
    // Its outline may be hard to see, and Delete empties the image.
    s.status = Some("Whole image selected".into());
    Ok(json!({ "everything": true }))
}

fn deselect_all(s: &mut Session, _: &Value) -> Result<Value> {
    s.selection.clear();
    s.whole = false;
    Ok(json!({ "selection": [] }))
}

fn delete(s: &mut Session, p: &Value) -> Result<Value> {
    if s.whole && field(p, "ids").is_none() {
        s.room_for(s.image_bytes())?;
        s.edit("Delete", |d| {
            ops::clear(d);
            Ok(())
        })?;
        s.whole = false;
        return Ok(json!({ "deleted": "everything" }));
    }
    let ids = target_ids(s, p)?;
    s.selection.retain(|id| !ids.contains(id));
    s.edit("Delete", |d| {
        for id in &ids {
            d.remove(*id);
        }
        Ok(())
    })?;
    Ok(json!({ "deleted": ids }))
}

/// Copies of the objects 16 px down-right, selected.
fn duplicate(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = target_ids(s, p)?;
    let objs: Vec<Object> = s
        .doc
        .objects
        .iter()
        .filter(|o| ids.contains(&o.id))
        .cloned()
        .collect();
    let new = s.edit("Duplicate", |d| {
        Ok(objs
            .into_iter()
            .map(|mut o| {
                o.translate(Pt::new(16.0, 16.0));
                ops::cut_copy(d, &mut o);
                d.add_copy(o)
            })
            .collect::<Vec<_>>())
    })?;
    s.selection = new.clone();
    Ok(json!({ "ids": new }))
}

fn flatten(s: &mut Session, p: &Value) -> Result<Value> {
    if s.whole && field(p, "ids").is_none() {
        return flatten_all(s, p);
    }
    let ids = target_ids(s, p)?;
    // A render (two copies while converted) and the new image.
    s.room_for(3 * s.image_bytes())?;
    s.selection.clear();
    let flat = s.edit("Flatten", |d| Ok(ops::flatten_objects(d, &ids)))?;
    Ok(json!({ "flattened": flat }))
}

fn flatten_all(s: &mut Session, _: &Value) -> Result<Value> {
    s.room_for(3 * s.image_bytes())?;
    s.selection.clear();
    let n = s.doc.objects.len();
    s.edit("Flatten All", |d| {
        ops::flatten(d);
        Ok(())
    })?;
    Ok(json!({ "flattened": n }))
}

fn bring_to_front(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = target_ids(s, p)?;
    s.edit("Bring to Front", |d| {
        ids.iter().for_each(|id| d.bring_to_front(*id));
        Ok(())
    })?;
    Ok(Value::Null)
}

fn send_to_back(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = target_ids(s, p)?;
    s.edit("Send to Back", |d| {
        ids.iter().rev().for_each(|id| d.send_to_back(*id));
        Ok(())
    })?;
    Ok(Value::Null)
}

fn size_json(d: &Document) -> Value {
    json!({ "width": d.width(), "height": d.height() })
}

fn trim(s: &mut Session, _: &Value) -> Result<Value> {
    s.room_for(2 * s.image_bytes())?;
    s.selection.clear();
    s.edit("Trim", |d| {
        ops::trim(d);
        Ok(())
    })?;
    Ok(size_json(s.doc))
}

fn crop(s: &mut Session, p: &Value) -> Result<Value> {
    let r = Rect::from_xywh(
        req_num(p, "x")? as f32,
        req_num(p, "y")? as f32,
        req_num(p, "width")? as f32,
        req_num(p, "height")? as f32,
    )
    .normalized();
    let part = crate::memory::image_bytes(r.width().max(0.0) as u64, r.height().max(0.0) as u64);
    s.room_for(2 * part.min(s.image_bytes()))?;
    s.selection.clear();
    s.edit("Crop", |d| {
        if ops::crop(d, r) {
            Ok(())
        } else {
            Err(bad("the crop rectangle is outside the image"))
        }
    })?;
    Ok(size_json(s.doc))
}

fn resize(s: &mut Session, p: &Value) -> Result<Value> {
    let side = 1..=i64::from(MAX_SIDE);
    let w = int_in(p, "width", side.clone())?;
    let h = int_in(p, "height", side)?;
    let (w0, h0) = (s.doc.width() as f64, s.doc.height() as f64);
    // One side given: keep the aspect ratio.
    let (w, h) = match (w, h) {
        (Some(w), Some(h)) => (w as f64, h as f64),
        (Some(w), None) => (w as f64, (w as f64 * h0 / w0).round()),
        (None, Some(h)) => ((h as f64 * w0 / h0).round(), h as f64),
        (None, None) => return Err(bad("give “width”, “height” or both")),
    };
    let max = f64::from(MAX_SIDE);
    let (w, h) = (w.clamp(1.0, max) as u32, h.clamp(1.0, max) as u32);
    // The same size changes nothing: no undo step, no unsaved mark, no "may
    // be slow" question. Apply in the Image Size popover with the size as it
    // was recorded an empty "Resize Image" step
    // (`resizing_to_the_same_size_changes_nothing`).
    if (w, h) == (s.doc.width(), s.doc.height()) {
        return Ok(size_json(s.doc));
    }
    // Before resizing: the new pixels are allocated at once.
    if !size_allowed(u64::from(w), u64::from(h)) {
        return Err(bad(size_problem(u64::from(w), u64::from(h))));
    }
    // Resizing first scales the height into a buffer of 16 bytes a pixel
    // (the old width × the new height): bounded too, or a very wide image
    // made very tall asked for terabytes, whatever the result's size.
    if !size_allowed(w0 as u64, u64::from(h)) {
        return Err(bad(format!(
            "resizing would pass through {} × {h} pixels; resize in two steps",
            w0 as u64
        )));
    }
    // Resizing first scales the height into a buffer of 16 bytes a pixel
    // (the old width × the new height), then the new image and its render.
    let between = (w0 as u64).saturating_mul(u64::from(h)).saturating_mul(16);
    let new = crate::memory::image_bytes(u64::from(w), u64::from(h));
    let mut need = 2 * new;
    // A copy without what filled rectangles hide, and that resized.
    let hides = |o: &peekture_doc::Object| ops::hidden_by(o, s.doc.width(), s.doc.height());
    if s.doc.objects.iter().any(|o| hides(o).is_some()) {
        need = need.saturating_add(s.image_bytes()).saturating_add(new);
    }
    s.room_for(between.saturating_add(need))?;
    s.edit("Resize Image", |d| {
        ops::resize(d, w, h);
        Ok(())
    })?;
    Ok(size_json(s.doc))
}

fn canvas_size(s: &mut Session, p: &Value) -> Result<Value> {
    let side = -i64::from(MAX_SIDE)..=i64::from(MAX_SIDE);
    let get = |k| int_in(p, k, side.clone()).map(|v| v.unwrap_or(0));
    let (l, t, r, b) = (get("left")?, get("top")?, get("right")?, get("bottom")?);
    let w = i64::from(s.doc.width()) + l + r;
    let h = i64::from(s.doc.height()) + t + b;
    let fits = u64::try_from(w)
        .ok()
        .zip(u64::try_from(h).ok())
        .is_some_and(|(w, h)| size_allowed(w, h));
    if !fits {
        return Err(bad(format!(
            "the canvas would be {w} × {h} pixels; at most {} megapixels and 1 to {MAX_SIDE} pixels a side",
            MAX_PIXELS / 1_000_000
        )));
    }
    // The new image and its render.
    s.room_for(2 * crate::memory::image_bytes(w as u64, h as u64))?;
    s.edit("Canvas Size", |d| {
        ops::expand_canvas(d, l as i32, t as i32, r as i32, b as i32);
        Ok(())
    })?;
    // Objects outside a smaller canvas are gone
    // (`a_smaller_canvas_deselects_what_it_takes`).
    s.selection = s.live_selection();
    Ok(size_json(s.doc))
}

fn rotate(s: &mut Session, p: &Value) -> Result<Value> {
    let (label, r) = match text(p, "direction")?.unwrap_or("right") {
        "right" => ("Rotate Right", ops::Rotation::Cw90),
        "left" => ("Rotate Left", ops::Rotation::Ccw90),
        "180" => ("Rotate 180°", ops::Rotation::Half),
        other => return Err(bad(format!("unknown direction “{other}” (right|left|180)"))),
    };
    s.room_for(2 * s.image_bytes())?;
    s.selection.clear();
    s.edit(label, |d| {
        ops::rotate(d, r);
        Ok(())
    })?;
    Ok(size_json(s.doc))
}

fn flip_horizontal(s: &mut Session, _: &Value) -> Result<Value> {
    // The flipped image and its render.
    s.room_for(2 * s.image_bytes())?;
    s.selection.clear();
    s.edit("Flip Horizontal", |d| {
        ops::flip(d, true);
        Ok(())
    })?;
    Ok(Value::Null)
}

fn flip_vertical(s: &mut Session, _: &Value) -> Result<Value> {
    s.room_for(2 * s.image_bytes())?;
    s.selection.clear();
    s.edit("Flip Vertical", |d| {
        ops::flip(d, false);
        Ok(())
    })?;
    Ok(Value::Null)
}

fn cut_out(s: &mut Session, p: &Value) -> Result<Value> {
    let vertical = flag(p, "vertical")?.unwrap_or(false);
    let (from, to) = (req_num(p, "from")? as f32, req_num(p, "to")? as f32);
    let seam = match text(p, "seam")? {
        None => ops::Seam::Straight,
        Some(name) => ops::Seam::ALL
            .into_iter()
            .find(|s| s.name().eq_ignore_ascii_case(name))
            .ok_or_else(|| bad("“seam” must be straight, fade, tear, sharktooth, wave or saw"))?,
    };
    // A tear is random; a seed repeats one.
    let seed = match int_in(p, "seed", 0..=i64::from(u32::MAX))? {
        Some(v) => v as u32,
        None => ops::random_seed(),
    };
    // The image with the cut objects drawn into it, a part of that, and the
    // joined image.
    s.room_for(3 * s.image_bytes())?;
    s.selection.clear();
    s.edit("Cut Out", |d| {
        if ops::cut_out(d, vertical, from, to, seam, seed) {
            Ok(())
        } else {
            Err(bad("the band to cut out is empty or outside the image"))
        }
    })?;
    Ok(size_json(s.doc))
}

/// The box `x`, `y`, `width`, `height`.
fn rect_param(p: &Value) -> Result<Rect> {
    let (w, h) = (req_num(p, "width")?, req_num(p, "height")?);
    if w <= 0.0 || h <= 0.0 {
        return Err(bad("“width” and “height” must be more than 0"));
    }
    let (x, y) = (req_num(p, "x")?, req_num(p, "y")?);
    Ok(Rect::from_xywh(x as f32, y as f32, w as f32, h as f32))
}

/// `points`: [[x, y], …], three or more.
fn points_param(p: &Value) -> Result<Vec<Pt>> {
    let point = |v: &Value| match v.as_array().map(Vec::as_slice) {
        Some([x, y]) => Some(Pt::new(x.as_f64()? as f32, y.as_f64()? as f32)),
        _ => None,
    };
    let points = field(p, "points").and_then(Value::as_array);
    points
        .filter(|a| (3..=MAX_POINTS).contains(&a.len()))
        .and_then(|a| a.iter().map(point).collect())
        .ok_or_else(|| {
            bad(format!(
                "“points” must be 3 to {MAX_POINTS} points, each [x, y]"
            ))
        })
}

fn lift_selection(s: &mut Session, p: &Value) -> Result<Value> {
    let shape = match text(p, "shape")?.unwrap_or("rectangle") {
        "rectangle" => LiftShape::Rect(rect_param(p)?),
        "ellipse" => LiftShape::Ellipse(rect_param(p)?),
        "polygon" => LiftShape::Polygon(points_param(p)?),
        _ => return Err(bad("“shape” must be rectangle, ellipse or polygon")),
    };
    let fill = match text(p, "fill")?.unwrap_or("transparent") {
        "transparent" => LiftFill::Transparent,
        "auto" => LiftFill::AutoFill,
        _ => return Err(bad("“fill” must be transparent or auto")),
    };
    s.room_for(crate::lift::room(s.image_bytes(), &shape, fill))?;
    let id = s.edit("Selection", |d| {
        crate::lift::lift(d, &shape, fill)
            .ok_or_else(|| bad("the selection holds no whole pixel of the image"))
    })?;
    s.selection = vec![id];
    Ok(json!({ "id": id }))
}

fn add_object(s: &mut Session, p: &Value) -> Result<Value> {
    let kind_v = field(p, "kind").ok_or_else(|| bad("missing “kind”"))?;
    let kind: ObjectKind =
        serde_json::from_value(kind_v.clone()).map_err(|e| bad(format!("bad “kind”: {e}")))?;
    if matches!(kind, ObjectKind::Image { .. }) {
        return Err(bad("image objects can only be pasted"));
    }
    if let ObjectKind::Pen { points } | ObjectKind::Highlight { points } = &kind
        && (points.is_empty() || points.len() > 100_000)
    {
        return Err(bad("“points” must hold 1 to 100000 points"));
    }
    if let ObjectKind::Spotlight { corners, .. } = &kind {
        // As a file is read: elsewhere, saving and opening it moved them.
        let part = 0.0..=1.0;
        let inside = |c: &Pt| part.contains(&c.x) && part.contains(&c.y);
        if corners.len() > MAX_POINTS || !corners.iter().all(inside) {
            return Err(bad(format!(
                "“corners” must hold up to {MAX_POINTS} points, from 0 to 1 across the “rect”"
            )));
        }
    }
    if let ObjectKind::Step { turn, stretch, .. } = &kind {
        // As a file is read, too.
        if !(-360.0..=360.0).contains(turn) {
            return Err(bad("“turn” must be from -360 to 360 degrees"));
        }
        let least = peekture_doc::Object::STEP_STRETCH;
        let part = |v: f32| (least..=1.0).contains(&v);
        if stretch.is_some_and(|s| !part(s.x.abs()) || !part(s.y)) {
            return Err(bad(format!(
                "“stretch” must be from {least} to 1 (“x” negative: the point is on the left)"
            )));
        }
    }
    s.room_for_first_object()?;
    let tool = crate::tools::tool_for_kind(&kind).unwrap_or(crate::Tool::Move);
    let mut style = style_param(p, &tool.default_style())?.unwrap_or_else(|| tool.default_style());
    // One with a source has its lens apart from it.
    style.lens_apart |= matches!(
        kind,
        ObjectKind::Magnify {
            source: Some(_),
            ..
        }
    );
    let label = format!("Add {}", kind.name());
    let id = s.edit(&label, |d| {
        let (image, id) = (d.bounds(), d.add(kind, style));
        if let Some(o) = d.get_mut(id) {
            o.settle_lens(None, image);
        }
        Ok(id)
    })?;
    s.selection = vec![id];
    Ok(json!({ "id": id }))
}

fn set_style(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = target_ids(s, p)?;
    if ids.is_empty() {
        return Err(bad("no objects to change"));
    }
    if field(p, "style").is_none() {
        return Err(bad("missing “style”"));
    }
    // Each object keeps the fields the patch leaves out.
    let mut styles = Vec::with_capacity(ids.len());
    for id in &ids {
        let base = s.doc.get(*id).map(|o| o.style.clone()).unwrap_or_default();
        styles.push(style_param(p, &base)?.unwrap_or(base));
    }
    s.edit("Change Style", |d| {
        let image = d.bounds();
        for (id, st) in ids.iter().zip(styles) {
            if let Some(o) = d.get_mut(*id) {
                let old = o.style.clone();
                o.set_style(st);
                ops::grow_restyled_text_box(o, &old);
                o.settle_lens(Some(&old), image);
            }
        }
        Ok(())
    })?;
    Ok(json!({ "changed": ids }))
}

fn move_objects(s: &mut Session, p: &Value) -> Result<Value> {
    let ids = target_ids(s, p)?;
    let d = Pt::new(
        num(p, "dx")?.unwrap_or(0.0) as f32,
        num(p, "dy")?.unwrap_or(0.0) as f32,
    );
    s.edit("Move", |doc| {
        for id in &ids {
            if let Some(o) = doc.get_mut(*id) {
                o.translate(d);
                // Placed anew, whatever a crop cut off it.
                o.cut &= d == Pt::ZERO;
            }
        }
        Ok(())
    })?;
    Ok(json!({ "moved": ids }))
}

fn add_effect(s: &mut Session, p: &Value) -> Result<Value> {
    let v = field(p, "effect").ok_or_else(|| bad("missing “effect”"))?;
    let e: Effect =
        serde_json::from_value(v.clone()).map_err(|e| bad(format!("bad “effect”: {e}")))?;
    // The render with every effect, two copies while converted.
    let mut effects = s.doc.effects.clone();
    effects.push(e.clone());
    let (ew, eh) = peekture_render::effects_size(
        u64::from(s.doc.width()),
        u64::from(s.doc.height()),
        &effects,
    );
    s.room_for(2 * crate::memory::image_bytes(ew, eh))?;
    let label = format!("Add {}", e.name());
    s.edit(&label, |d| {
        d.effects.push(e);
        Ok(())
    })?;
    Ok(json!({ "index": s.doc.effects.len() - 1 }))
}

fn remove_effect(s: &mut Session, p: &Value) -> Result<Value> {
    let n = s.doc.effects.len() as i64;
    let i = int_in(p, "index", 0..=(n - 1).max(0))?.ok_or_else(|| bad("missing “index”"))?;
    let i = usize::try_from(i).map_err(|e| bad(e.to_string()))?;
    if i >= s.doc.effects.len() {
        return Err(bad("the image has no effects"));
    }
    s.edit("Remove Effect", |d| {
        d.effects.remove(i);
        Ok(())
    })?;
    Ok(Value::Null)
}

fn clear_effects(s: &mut Session, _: &Value) -> Result<Value> {
    if s.doc.effects.is_empty() {
        return Ok(Value::Null);
    }
    s.edit("Remove All Effects", |d| {
        d.effects.clear();
        Ok(())
    })?;
    Ok(Value::Null)
}

/// Size, objects, effects and selection, as JSON.
fn info(s: &mut Session, _: &Value) -> Result<Value> {
    let objects: Vec<Value> = s
        .doc
        .objects
        .iter()
        .map(|o| {
            let b = o.bounds();
            json!({
                "id": o.id,
                "kind": o.kind.name(),
                "bounds": [b.min.x, b.min.y, b.width(), b.height()],
            })
        })
        .collect();
    let effects: Vec<&str> = s.doc.effects.iter().map(Effect::name).collect();
    let mut m = Map::new();
    m.insert("width".into(), json!(s.doc.width()));
    m.insert("height".into(), json!(s.doc.height()));
    m.insert("objects".into(), Value::Array(objects));
    m.insert("effects".into(), json!(effects));
    m.insert("selection".into(), json!(s.live_selection()));
    m.insert("undo".into(), json!(s.history.undo_label()));
    m.insert("redo".into(), json!(s.history.redo_label()));
    Ok(Value::Object(m))
}

const SPECS: &[CommandSpec] = &[
    CommandSpec {
        id: "edit.undo",
        label: "Undo",
        menu: "Edit",
        keys: &["Ctrl+Z"],
        params: "{}",
        enabled: can_undo,
        run: undo,
    },
    CommandSpec {
        id: "edit.redo",
        label: "Redo",
        menu: "Edit",
        keys: &["Ctrl+Y", "Ctrl+Shift+Z"],
        params: "{}",
        enabled: can_redo,
        run: redo,
    },
    CommandSpec {
        id: "edit.revert",
        label: "Revert to Original",
        menu: "Edit",
        keys: &[],
        params: "{}",
        enabled: can_undo,
        run: revert,
    },
    CommandSpec {
        id: "edit.duplicate",
        label: "Duplicate",
        menu: "Edit",
        keys: &[],
        params: r#"{"ids":[id]=selection}"#,
        enabled: has_selection,
        run: duplicate,
    },
    CommandSpec {
        id: "edit.delete",
        label: "Delete",
        menu: "Edit",
        keys: &["Del"],
        params: r#"{"ids":[id]=selection}"#,
        enabled: has_any_selection,
        run: delete,
    },
    CommandSpec {
        id: "edit.select",
        label: "Select",
        menu: "",
        keys: &[],
        params: r#"{"ids":[id]}"#,
        enabled: always,
        run: select,
    },
    CommandSpec {
        id: "edit.selectAll",
        label: "Select All",
        menu: "Edit",
        keys: &["Ctrl+A"],
        params: "{}",
        enabled: always,
        run: select_all,
    },
    CommandSpec {
        id: "edit.deselectAll",
        label: "Deselect All",
        menu: "Edit",
        keys: &["Ctrl+D"],
        params: "{}",
        enabled: has_any_selection,
        run: deselect_all,
    },
    CommandSpec {
        id: "image.flatten",
        label: "Flatten",
        menu: "Image",
        keys: &["Ctrl+T"],
        params: r#"{"ids":[id]=selection}"#,
        enabled: has_any_selection,
        run: flatten,
    },
    CommandSpec {
        id: "image.flattenAll",
        label: "Flatten All",
        menu: "Image",
        keys: &["Ctrl+Shift+T"],
        params: "{}",
        enabled: has_objects,
        run: flatten_all,
    },
    CommandSpec {
        id: "object.bringToFront",
        label: "Bring to Front",
        menu: "Arrange",
        keys: &[],
        params: r#"{"ids":[id]=selection}"#,
        enabled: has_selection,
        run: bring_to_front,
    },
    CommandSpec {
        id: "object.sendToBack",
        label: "Send to Back",
        menu: "Arrange",
        keys: &[],
        params: r#"{"ids":[id]=selection}"#,
        enabled: has_selection,
        run: send_to_back,
    },
    CommandSpec {
        id: "image.trim",
        label: "Trim",
        menu: "Image",
        keys: &[],
        params: "{}",
        enabled: always,
        run: trim,
    },
    CommandSpec {
        id: "image.crop",
        label: "Crop",
        menu: "Image",
        keys: &[],
        params: r#"{"x":px,"y":px,"width":px,"height":px} (removes the objects outside; those reaching out are cut off at the edge)"#,
        enabled: always,
        run: crop,
    },
    CommandSpec {
        id: "image.resize",
        label: "Resize Image",
        menu: "Image",
        keys: &[],
        params: r#"{"width":px?,"height":px?} (one side keeps the aspect ratio)"#,
        enabled: always,
        run: resize,
    },
    CommandSpec {
        id: "image.canvasSize",
        label: "Canvas Size",
        menu: "Image",
        keys: &[],
        params: r#"{"left":px=0,"top":px=0,"right":px=0,"bottom":px=0} (negative removes, with the objects outside; those reaching out are cut off at the edge)"#,
        enabled: always,
        run: canvas_size,
    },
    CommandSpec {
        id: "image.rotate",
        label: "Rotate",
        menu: "Image/Rotate",
        keys: &[],
        params: r#"{"direction":"right|left|180"="right"}"#,
        enabled: always,
        run: rotate,
    },
    CommandSpec {
        id: "image.flipHorizontal",
        label: "Flip Horizontal",
        menu: "Image/Rotate",
        keys: &[],
        params: "{}",
        enabled: always,
        run: flip_horizontal,
    },
    CommandSpec {
        id: "image.flipVertical",
        label: "Flip Vertical",
        menu: "Image/Rotate",
        keys: &[],
        params: "{}",
        enabled: always,
        run: flip_vertical,
    },
    CommandSpec {
        id: "image.cutOut",
        label: "Cut Out",
        menu: "",
        keys: &[],
        params: r#"{"vertical":bool=false,"from":px,"to":px,"seam":"straight|fade|tear|sharktooth|wave|saw"=straight,"seed":int?}"#,
        enabled: always,
        run: cut_out,
    },
    CommandSpec {
        id: "image.liftSelection",
        label: "Lift Selection",
        menu: "",
        keys: &[],
        params: r#"{"shape":"rectangle|ellipse|polygon"=rectangle,"x":px,"y":px,"width":px,"height":px (for a polygon instead: "points":[[x,y],…]),"fill":"transparent|auto"=transparent} (that part becomes a movable object)"#,
        enabled: always,
        run: lift_selection,
    },
    CommandSpec {
        id: "object.add",
        label: "Add Object",
        menu: "",
        keys: &[],
        params: r#"{"kind":{"Arrow":{"a":{"x":0,"y":0},"b":{"x":9,"y":9}}}|…,"style":{…}=tool default}"#,
        enabled: always,
        run: add_object,
    },
    CommandSpec {
        id: "object.setStyle",
        label: "Change Style",
        menu: "",
        keys: &[],
        params: r#"{"ids":[id]=selection,"style":{"stroke":{"r":255,"g":0,"b":0,"a":255},…}}"#,
        enabled: always,
        run: set_style,
    },
    CommandSpec {
        id: "object.move",
        label: "Move",
        menu: "",
        keys: &[],
        params: r#"{"ids":[id]=selection,"dx":px=0,"dy":px=0}"#,
        enabled: always,
        run: move_objects,
    },
    CommandSpec {
        id: "effects.add",
        label: "Add Effect",
        menu: "",
        keys: &[],
        params: r#"{"effect":{"Border":{"width":4,"color":{…}}}|"Grayscale"|…}"#,
        enabled: always,
        run: add_effect,
    },
    CommandSpec {
        id: "effects.remove",
        label: "Remove Effect",
        menu: "",
        keys: &[],
        params: r#"{"index":n}"#,
        enabled: always,
        run: remove_effect,
    },
    CommandSpec {
        id: "effects.clear",
        label: "Remove All Effects",
        menu: "",
        keys: &[],
        params: "{}",
        enabled: always,
        run: clear_effects,
    },
    CommandSpec {
        id: "doc.info",
        label: "Document Info",
        menu: "",
        keys: &[],
        params: "{}",
        enabled: always,
        run: info,
    },
];

#[cfg(test)]
mod tests {
    use super::*;

    fn doc() -> Document {
        Document::new(peekture_doc::RgbaImage::new(100, 80))
    }

    fn run(doc: &mut Document, h: &mut History, id: &str, p: Value) -> Result<Value> {
        let mut s = Session::new(doc, h, Vec::new());
        execute_id(&mut s, id, &p)
    }

    fn arrow() -> Value {
        json!({ "kind": { "Arrow": { "a": { "x": 5, "y": 5 }, "b": { "x": 50, "y": 40 } } } })
    }

    #[test]
    fn ids_are_unique_and_documented() {
        let mut seen = std::collections::HashSet::new();
        for c in specs() {
            assert!(seen.insert(c.id), "duplicate id {}", c.id);
            assert!(c.id.contains('.'), "{}", c.id);
            assert!(!c.label.is_empty() && !c.params.is_empty(), "{}", c.id);
        }
    }

    #[test]
    fn add_style_undo_round_trip() {
        let (mut d, mut h) = (doc(), History::default());
        let id = run(&mut d, &mut h, "object.add", arrow()).unwrap()["id"]
            .as_u64()
            .unwrap();
        assert_eq!(d.objects.len(), 1);
        run(
            &mut d,
            &mut h,
            "object.setStyle",
            json!({ "ids": [id], "style": { "width": 12 } }),
        )
        .unwrap();
        assert_eq!(d.objects[0].style.width, 12.0);
        run(&mut d, &mut h, "edit.undo", json!({})).unwrap();
        assert_ne!(d.objects[0].style.width, 12.0);
        run(&mut d, &mut h, "edit.revert", json!({})).unwrap();
        assert!(d.objects.is_empty());
        assert!(run(&mut d, &mut h, "edit.undo", json!({})).is_err());
    }

    #[test]
    fn a_resized_object_takes_a_style_change() {
        let (mut d, mut h) = (doc(), History::default());
        let p = json!({ "kind": { "Text": {
            "rect": { "min": { "x": 5, "y": 5 }, "max": { "x": 50, "y": 40 } },
            "text": "Hi"
        } } });
        let id = run(&mut d, &mut h, "object.add", p).unwrap()["id"]
            .as_u64()
            .unwrap();
        // What resizing the image leaves: a width and a font size outside
        // the ranges a command may set.
        d.objects[0].style.width = 500.0;
        d.objects[0].style.font_size = 0.5;
        let red = json!({ "r": 255, "g": 0, "b": 0, "a": 255 });
        run(
            &mut d,
            &mut h,
            "object.setStyle",
            json!({ "ids": [id], "style": { "stroke": red } }),
        )
        .unwrap();
        assert_eq!(d.objects[0].style.stroke.r, 255);
        assert_eq!(d.objects[0].style.width, 500.0);
        // The whole style sent back unchanged is no change either.
        let whole = serde_json::to_value(&d.objects[0].style).unwrap();
        run(
            &mut d,
            &mut h,
            "object.setStyle",
            json!({ "ids": [id], "style": whole }),
        )
        .unwrap();
        // A number the patch sets is still checked.
        for bad in [json!({ "width": 600 }), json!({ "font_size": 0.4 })] {
            assert!(
                run(
                    &mut d,
                    &mut h,
                    "object.setStyle",
                    json!({ "ids": [id], "style": bad })
                )
                .is_err()
            );
        }
        assert_eq!(d.objects[0].style.width, 500.0);
    }

    /// Resizing to the size the image has is no step: it changes nothing,
    /// not even the original-image area a grown canvas keeps.
    #[test]
    fn resizing_to_the_same_size_changes_nothing() {
        let (mut d, mut h) = (doc(), History::default());
        let area = Rect::from_xywh(10.0, 10.0, 50.0, 50.0);
        d.original = Some(area);
        let mut s = Session::new(&mut d, &mut h, Vec::new());
        execute_id(
            &mut s,
            "image.resize",
            &json!({ "width": 100, "height": 80 }),
        )
        .unwrap();
        execute_id(&mut s, "image.resize", &json!({ "width": 100 })).unwrap();
        assert!(!s.changed);
        assert!(!h.can_undo());
        assert_eq!((d.width(), d.height()), (100, 80));
        assert_eq!(d.original, Some(area));
    }

    /// Undo and Redo name what the user picked. What a command adds, or which
    /// way it turns, is said instead of the command's own name.
    #[test]
    fn an_undo_step_is_named_after_its_command() {
        let effect = json!({ "effect": "Grayscale" });
        for (id, p) in [
            ("edit.duplicate", json!({ "ids": [1] })),
            ("edit.delete", json!({ "ids": [1] })),
            ("image.flatten", json!({ "ids": [1] })),
            ("image.flattenAll", json!({})),
            ("object.bringToFront", json!({ "ids": [1] })),
            ("object.sendToBack", json!({ "ids": [2] })),
            ("image.trim", json!({})),
            (
                "image.crop",
                json!({ "x": 0, "y": 0, "width": 9, "height": 9 }),
            ),
            ("image.resize", json!({ "width": 50 })),
            ("image.canvasSize", json!({ "left": 9 })),
            ("image.rotate", json!({})),
            ("image.flipHorizontal", json!({})),
            ("image.flipVertical", json!({})),
            ("image.cutOut", json!({ "from": 3, "to": 9 })),
            ("object.add", arrow()),
            (
                "object.setStyle",
                json!({ "ids": [1], "style": { "width": 12 } }),
            ),
            ("object.move", json!({ "ids": [1], "dx": 5 })),
            ("effects.add", effect.clone()),
            ("effects.remove", json!({ "index": 0 })),
            ("effects.clear", json!({})),
        ] {
            let (mut d, mut h) = (doc(), History::default());
            // Something to trim, flip and turn.
            for x in 30..40 {
                d.base_mut().put_pixel(x, 20, image::Rgba([9, 0, 0, 255]));
            }
            run(&mut d, &mut h, "object.add", arrow()).unwrap();
            run(&mut d, &mut h, "object.add", arrow()).unwrap();
            run(&mut d, &mut h, "effects.add", effect.clone()).unwrap();
            let mut s = Session::new(&mut d, &mut h, vec![1]);
            execute_id(&mut s, id, &p).unwrap();
            let label = h.undo_label().unwrap();
            match id {
                "object.add" => assert_eq!(label, "Add Arrow"),
                "effects.add" => assert_eq!(label, "Add Grayscale"),
                "image.rotate" => assert_eq!(label, "Rotate Right"),
                _ => assert_eq!(label, find(id).unwrap().label, "{id}"),
            }
        }
    }

    #[test]
    fn param_names_are_those_of_the_outermost_braces() {
        let names = |id| param_names(find(id).unwrap().params);
        assert!(names("doc.info").is_empty());
        assert_eq!(names("object.add"), ["kind", "style"]);
        assert_eq!(names("object.setStyle"), ["ids", "style"]);
        assert_eq!(names("effects.add"), ["effect"]);
        assert_eq!(
            names("image.liftSelection"),
            ["shape", "x", "y", "width", "height", "points", "fill"]
        );
    }

    /// The other way round, one that is read but not documented is refused
    /// before the command runs. Each command here takes `good`, and refuses it
    /// by name with any of its parameters spoilt.
    #[test]
    fn every_documented_parameter_is_read() {
        let rect = json!({ "x": 0, "y": 0, "width": 9, "height": 9 });
        let polygon = json!({ "shape": "polygon", "points": [[1, 1], [30, 1], [9, 30]] });
        let mut style = arrow();
        style["style"] = json!({ "width": 5 });
        for (id, good) in [
            ("edit.select", json!({ "ids": [1] })),
            ("edit.delete", json!({ "ids": [1] })),
            ("edit.duplicate", json!({ "ids": [1] })),
            ("image.flatten", json!({ "ids": [1] })),
            ("object.bringToFront", json!({ "ids": [1] })),
            ("object.sendToBack", json!({ "ids": [1] })),
            ("image.crop", rect.clone()),
            ("image.resize", json!({ "width": 9, "height": 9 })),
            (
                "image.canvasSize",
                json!({ "left": 1, "top": 1, "right": 1, "bottom": 1 }),
            ),
            ("image.rotate", json!({ "direction": "left" })),
            (
                "image.cutOut",
                json!({ "vertical": true, "from": 3, "to": 9, "seam": "wave", "seed": 1 }),
            ),
            ("image.liftSelection", rect),
            ("image.liftSelection", polygon),
            ("object.add", style),
            (
                "object.setStyle",
                json!({ "ids": [1], "style": { "width": 5 } }),
            ),
            ("object.move", json!({ "ids": [1], "dx": 1, "dy": 1 })),
            ("effects.add", json!({ "effect": "Grayscale" })),
            ("effects.remove", json!({ "index": 0 })),
        ] {
            let (mut d, mut h) = (doc(), History::default());
            run(&mut d, &mut h, "object.add", arrow()).unwrap();
            run(
                &mut d,
                &mut h,
                "effects.add",
                json!({ "effect": "Grayscale" }),
            )
            .unwrap();
            let with = |p: &Value| {
                let (mut d, mut h) = (d.clone(), h.clone());
                execute_id(&mut Session::new(&mut d, &mut h, vec![1]), id, p)
            };
            with(&good).unwrap_or_else(|e| panic!("{id}: {e}"));
            for name in param_names(find(id).unwrap().params) {
                // Not read with this `shape`.
                let other = if good["shape"] == "polygon" {
                    ["x", "y", "width", "height"].contains(&name)
                } else {
                    name == "points"
                };
                if other {
                    continue;
                }
                let mut spoilt = good.clone();
                spoilt[name] = json!([{}]);
                let error = with(&spoilt).unwrap_err().0;
                assert!(error.contains(&format!("“{name}”")), "{id} {name}: {error}");
            }
        }
    }

    /// An edit that leaves the document as it was is no step: it does not
    /// mark the capture changed, the redo steps survive it, and the area a
    /// grown canvas keeps stays. Canvas Size with every side 0, a crop of the
    /// whole image, a style set to what it is, and the same size again.
    #[test]
    fn an_edit_that_changes_nothing_is_no_step() {
        let (mut d, mut h) = (doc(), History::default());
        let id = run(&mut d, &mut h, "object.add", arrow()).unwrap()["id"]
            .as_u64()
            .unwrap();
        let style = json!({ "ids": [id], "style": { "width": 12 } });
        run(&mut d, &mut h, "object.setStyle", style.clone()).unwrap();
        run(&mut d, &mut h, "edit.undo", json!({})).unwrap();
        let area = Rect::from_xywh(10.0, 10.0, 50.0, 50.0);
        d.original = Some(area);
        let (w, h0) = (d.width(), d.height());
        let width = d.objects[0].style.width;
        let same = [
            (
                "image.canvasSize",
                json!({ "left": 0, "top": 0, "right": 0, "bottom": 0 }),
            ),
            (
                "image.crop",
                json!({ "x": 0, "y": 0, "width": w, "height": h0 }),
            ),
            (
                "object.setStyle",
                json!({ "ids": [id], "style": { "width": width } }),
            ),
            ("image.resize", json!({ "width": w, "height": h0 })),
        ];
        for (cmd, p) in same {
            let mut s = Session::new(&mut d, &mut h, Vec::new());
            execute_id(&mut s, cmd, &p).unwrap();
            assert!(!s.changed, "{cmd} changed the capture");
            assert!(h.can_redo(), "{cmd} threw the redo step away");
            assert_eq!(d.original, Some(area), "{cmd}");
        }
        run(&mut d, &mut h, "edit.redo", json!({})).unwrap();
        assert_eq!(d.objects[0].style.width, 12.0);

        // Trim again, with the canvas grown around an object.
        let mut d = doc();
        for x in 30..40 {
            d.base_mut().put_pixel(x, 40, image::Rgba([0, 0, 0, 255]));
        }
        let rect = Rect::from_xywh(5.0, 5.0, 10.0, 10.0);
        d.add(ObjectKind::Shape { rect }, Default::default());
        run(&mut d, &mut h, "image.trim", json!({})).unwrap();
        assert_eq!((d.width(), d.height()), (10, 1));
        assert!(ops::fit_canvas_to_objects(&mut d).is_some());
        let mut s = Session::new(&mut d, &mut h, Vec::new());
        execute_id(&mut s, "image.trim", &json!({})).unwrap();
        assert!(!s.changed, "Trim changed a trimmed capture");
    }

    /// Canvas Size takes the objects outside the smaller image: they are not
    /// selected any more, the others stay so, also one cut off.
    #[test]
    fn a_smaller_canvas_deselects_what_it_takes() {
        let (mut d, mut h) = (doc(), History::default());
        let [near, cut, far] = [(10.0, 10.0), (40.0, 50.0), (70.0, 10.0)].map(|(x, y)| {
            let rect = Rect::from_xywh(x, y, 20.0, 20.0);
            d.add(ObjectKind::Shape { rect }, Default::default())
        });
        let mut s = Session::new(&mut d, &mut h, vec![far, cut, near]);
        execute_id(&mut s, "image.canvasSize", &json!({ "right": -50 })).unwrap();
        assert_eq!(s.selection, [cut, near]);
        assert_eq!(d.objects.len(), 2);
    }

    /// The part of an object that a crop cut off is on no canvas: it does not
    /// keep the image, the object scaled along, from being made larger, and
    /// the size is the one asked for. Moved, the object counts whole.
    #[test]
    fn an_image_with_a_cut_object_can_be_enlarged() {
        let (mut d, mut h) = (
            Document::new(peekture_doc::RgbaImage::new(4000, 200)),
            History::default(),
        );
        let rect = Rect::from_xywh(100.0, 50.0, 3800.0, 20.0);
        let id = d.add(ObjectKind::Shape { rect }, Default::default());
        let area = json!({ "x": 0, "y": 0, "width": 200, "height": 100 });
        run(&mut d, &mut h, "image.crop", area).unwrap();
        run(&mut d, &mut h, "image.resize", json!({ "width": 20_000 })).unwrap();
        assert!(d.get(id).unwrap().cut);
        assert_eq!(ops::fit_canvas_growth(&d), None);
        assert_eq!((d.width(), d.height()), (20_000, 10_000));
        let still = json!({ "ids": [id] });
        run(&mut d, &mut h, "object.move", still).unwrap();
        assert!(d.get(id).unwrap().cut);
        let out = run(
            &mut d,
            &mut h,
            "object.move",
            json!({ "ids": [id], "dx": 1 }),
        );
        assert!(out.unwrap_err().0.contains("the image would be"));
        run(&mut d, &mut h, "image.resize", json!({ "width": 200 })).unwrap();
        run(
            &mut d,
            &mut h,
            "object.move",
            json!({ "ids": [id], "dx": 1 }),
        )
        .unwrap();
        assert!(!d.get(id).unwrap().cut);
    }

    /// An object moved to where there is no memory to grow the canvas stays
    /// where it was; where that would only be slow, it is moved and the
    /// status bar says so. One moved within the canvas, or back towards it,
    /// needs neither.
    #[test]
    fn a_move_without_room_to_grow_changes_nothing() {
        let status = |available: u64| crate::memory::MemoryStatus {
            available,
            physical: 1 << 20,
            total: 8 << 30,
        };
        let mut d = Document::new(peekture_doc::RgbaImage::new(3000, 300));
        let mut h = History::default();
        let rect = Rect::from_xywh(100.0, 50.0, 30.0, 20.0);
        let id = d.add(ObjectKind::Shape { rect }, Default::default());
        let by = |dy: i32| json!({ "ids": [id], "dy": dy });
        let was = d.clone();
        let mut s = Session::new(&mut d, &mut h, vec![]);
        s.memory = Some(status(1 << 20));
        s.ask_if_slow = true;
        let e = execute_id(&mut s, "object.move", &by(4000)).unwrap_err();
        assert!(e.0.contains("GB of memory") && s.slow.is_none(), "{e}");
        assert!(s.doc.same_as(&was) && !s.history.can_undo());
        execute_id(&mut s, "object.move", &by(10)).unwrap();
        let was = s.doc.clone();
        s.memory = Some(status(32 << 30));
        execute_id(&mut s, "object.move", &by(4000)).unwrap();
        assert!(!s.doc.same_as(&was) && s.slow.is_none());
        assert!(s.status.take().unwrap().contains("may slow down"));
        s.memory = Some(status(1 << 20));
        execute_id(&mut s, "object.move", &by(-100)).unwrap();
        assert_eq!(s.status, None);
    }

    /// Copies of an object at the edge of a large image, one after the other:
    /// each grows the canvas a little and none asks whether to go on. Other
    /// slow work still does.
    #[test]
    fn copies_at_the_edge_ask_nothing() {
        let mut d = Document::new(peekture_doc::RgbaImage::new(5000, 4000));
        let mut h = History::default();
        let rect = Rect::from_xywh(4900.0, 3900.0, 90.0, 90.0);
        let id = d.add(ObjectKind::Shape { rect }, Default::default());
        let mut s = Session::new(&mut d, &mut h, vec![id]);
        s.memory = Some(crate::memory::MemoryStatus {
            available: 32 << 30,
            physical: 512 << 20,
            total: 8 << 30,
        });
        s.ask_if_slow = true;
        for n in 1..=4 {
            execute_id(&mut s, "edit.duplicate", &json!({})).unwrap();
            assert!(s.slow.is_none(), "copy {n}");
            assert!(s.status.take().unwrap().contains("may slow down"));
            assert!(ops::fit_canvas_to_objects(s.doc).is_some());
        }
        let half = json!({ "width": 4000 });
        execute_id(&mut s, "image.resize", &half).unwrap_err();
        assert!(s.slow.is_some());
    }

    /// Where the Editor lets an object be placed, on a long capture as far
    /// aside as its size allows, the commands work too, on it and on the
    /// others. In an image too large already they do as well, but do not
    /// make it larger.
    #[test]
    fn what_fits_stays_editable() {
        let style = || peekture_doc::Style {
            shadow: false,
            ..Default::default()
        };
        let edits = |d: &mut Document, h: &mut History, id: u64| {
            for (c, p) in [
                ("object.setStyle", json!({ "style": { "width": 5 } })),
                ("object.bringToFront", json!({})),
                ("object.move", json!({ "dx": 1 })),
                ("edit.delete", json!({})),
            ] {
                let mut s = Session::new(d, h, vec![id]);
                execute_id(&mut s, c, &p).unwrap_or_else(|e| panic!("{c}: {e}"));
            }
        };
        let boxed = |x| ObjectKind::Shape {
            rect: Rect::from_xywh(x, 50.0, 40.0, 20.0),
        };
        let mut d = Document::new(peekture_doc::RgbaImage::new(100, 100_000));
        let mut h = History::default();
        let (far, near) = (d.add(boxed(20.0), style()), d.add(boxed(20.0), style()));
        d.add(boxed(30.0), style());
        let was = d.clone();
        d.get_mut(far).unwrap().translate(Pt::new(3920.0, 0.0));
        d.align_to_pixels();
        assert!(growth_need(&was, &d).unwrap() > 0);
        assert!(fitted_size(&d).0 > 3950);
        edits(&mut d, &mut h, near);
        ops::fit_canvas_to_objects(&mut d).unwrap();
        let far_again = json!({ "ids": [far], "dx": 100 });
        run(&mut d, &mut h, "object.move", far_again).unwrap_err();
        edits(&mut d, &mut h, far);

        let mut d = Document::new(peekture_doc::RgbaImage::new(100, 100));
        let mut h = History::default();
        let (a, b) = (d.add(boxed(20.0), style()), d.add(boxed(30.0), style()));
        d.effects.push(peekture_doc::Effect::Border {
            width: 1e6,
            color: peekture_doc::Color::BLUE,
        });
        edits(&mut d, &mut h, a);
        let out = json!({ "ids": [b], "dx": 500 });
        run(&mut d, &mut h, "object.move", out).unwrap_err();
    }

    #[test]
    fn image_commands_change_size() {
        let (mut d, mut h) = (doc(), History::default());
        run(
            &mut d,
            &mut h,
            "image.rotate",
            json!({ "direction": "left" }),
        )
        .unwrap();
        assert_eq!((d.width(), d.height()), (80, 100));
        run(&mut d, &mut h, "image.resize", json!({ "width": 40 })).unwrap();
        assert_eq!((d.width(), d.height()), (40, 50));
        run(
            &mut d,
            &mut h,
            "image.canvasSize",
            json!({ "left": 10, "bottom": -10 }),
        )
        .unwrap();
        assert_eq!((d.width(), d.height()), (50, 40));
        let crop = json!({ "x": 5, "y": 5, "width": 20, "height": 10 });
        run(&mut d, &mut h, "image.crop", crop).unwrap();
        assert_eq!((d.width(), d.height()), (20, 10));
    }

    #[test]
    fn selection_commands() {
        let (mut d, mut h) = (doc(), History::default());
        run(&mut d, &mut h, "object.add", arrow()).unwrap();
        run(&mut d, &mut h, "object.add", arrow()).unwrap();
        let mut s = Session::new(&mut d, &mut h, Vec::new());
        assert!(execute_id(&mut s, "edit.delete", &json!({})).is_err());
        let ids: Vec<u64> = s.doc.objects.iter().map(|o| o.id).collect();
        execute_id(&mut s, "edit.select", &json!({ "ids": ids })).unwrap();
        execute_id(&mut s, "edit.duplicate", &json!({})).unwrap();
        assert_eq!(s.doc.objects.len(), 4);
        execute_id(&mut s, "edit.delete", &json!({})).unwrap();
        assert_eq!(s.doc.objects.len(), 2);
        assert!(s.selection.is_empty());
    }

    /// Select All selects the image as one area. Delete leaves an image of
    /// the size it has, in the canvas colour, with its effects, though the
    /// canvas had grown around an object; one undo step brings all back.
    #[test]
    fn deleting_the_whole_image_leaves_its_canvas() {
        let (mut d, mut h) = (doc(), History::default());
        let size = (d.width(), d.height());
        d.canvas_color = peekture_doc::Color::RED;
        d.original = Some(Rect::from_xywh(0.0, 0.0, 10.0, 10.0));
        run(&mut d, &mut h, "object.add", arrow()).unwrap();
        run(
            &mut d,
            &mut h,
            "effects.add",
            json!({ "effect": "Grayscale" }),
        )
        .unwrap();
        let was = d.clone();
        let id = d.objects[0].id;
        let mut s = Session::new(&mut d, &mut h, vec![id]);
        execute_id(&mut s, "edit.selectAll", &json!({})).unwrap();
        assert!(s.whole && s.selection.is_empty());
        assert_eq!(s.status.as_deref(), Some("Whole image selected"));
        assert!(execute_id(&mut s, "edit.duplicate", &json!({})).is_err());
        execute_id(&mut s, "edit.deselectAll", &json!({})).unwrap();
        assert!(execute_id(&mut s, "edit.delete", &json!({})).is_err());
        execute_id(&mut s, "edit.selectAll", &json!({})).unwrap();
        execute_id(&mut s, "edit.delete", &json!({})).unwrap();
        assert!(!s.whole);
        assert_eq!((s.doc.width(), s.doc.height()), size);
        assert!(s.doc.objects.is_empty());
        let c = was.canvas_color;
        assert!(s.doc.base.pixels().all(|p| p.0 == [c.r, c.g, c.b, c.a]));
        assert_eq!(s.doc.effects, was.effects);
        ops::fit_canvas_to_objects(s.doc);
        assert_eq!((s.doc.width(), s.doc.height()), size, "shrunk");
        execute_id(&mut s, "edit.undo", &json!({})).unwrap();
        assert!(s.doc.same_as(&was));
        // Flatten takes every object, and the image stays selected.
        execute_id(&mut s, "edit.selectAll", &json!({})).unwrap();
        execute_id(&mut s, "image.flatten", &json!({})).unwrap();
        assert!(s.whole && s.doc.objects.is_empty());
    }

    #[test]
    fn long_scrolling_captures_can_be_edited() {
        // Narrow, so the test stays light; the rule is about the long side.
        let mut d = Document::new(peekture_doc::RgbaImage::new(10, 50_000));
        let mut h = History::default();
        run(
            &mut d,
            &mut h,
            "image.canvasSize",
            json!({ "bottom": 10_000 }),
        )
        .unwrap();
        assert_eq!(d.height(), 60_000);
        run(&mut d, &mut h, "image.resize", json!({ "height": 120_000 })).unwrap();
        assert_eq!((d.width(), d.height()), (20, 120_000));
        run(
            &mut d,
            &mut h,
            "image.rotate",
            json!({ "direction": "right" }),
        )
        .unwrap();
        assert_eq!((d.width(), d.height()), (120_000, 20));
        // Memory is still bounded: too many pixels is refused, document untouched.
        let err = run(&mut d, &mut h, "image.resize", json!({ "height": 4_000 })).unwrap_err();
        assert!(err.to_string().contains("megapixels"), "{err}");
        assert_eq!((d.width(), d.height()), (120_000, 20));
    }

    /// With too little memory free, every command that makes a new image (or
    /// the first object, which needs a rendered copy) is refused, and neither
    /// the image nor the undo history changes: running out of memory part way
    /// ended the program. Unknown memory (tests, the command line) allows it.
    /// Resizing first scales the height into a buffer of the old width × the
    /// new height, 16 bytes a pixel: a wide image made very tall asked for
    /// terabytes, however small the result, and ended the program.
    /// Work that fits but not in the memory free (RAM) goes ahead with a
    /// warning, or, when the session asks (the user started it in the
    /// Editor), stops before changing anything; once confirmed for this
    /// size, it goes ahead.
    #[test]
    fn work_that_may_slow_the_computer_down_is_asked_about_or_said() {
        let slow = crate::memory::MemoryStatus {
            available: 32 << 30,
            physical: 512 << 20,
            total: 8 << 30,
        };
        let large = || Document::new(peekture_doc::RgbaImage::new(5000, 4000));
        let flip = |d: &mut Document, h: &mut History, ask: bool, approved: u64| {
            let mut s = Session::new(d, h, Vec::new());
            s.memory = Some(slow);
            s.ask_if_slow = ask;
            s.slow_approved = approved;
            let out = execute_id(&mut s, "image.flipHorizontal", &json!({}));
            (out.is_ok(), s.slow.clone(), s.status.clone())
        };
        let (mut d, mut h) = (large(), History::default());
        let (ok, asked, said) = flip(&mut d, &mut h, false, 0);
        assert!(ok && asked.is_none() && h.can_undo());
        assert!(said.is_some_and(|s| s.contains("slow down")));
        let (mut d, mut h) = (large(), History::default());
        let base = std::sync::Arc::as_ptr(&d.base);
        let (ok, asked, _) = flip(&mut d, &mut h, true, 0);
        let (_, need) = asked.unwrap();
        assert!(!ok && !h.can_undo() && std::sync::Arc::as_ptr(&d.base) == base);
        let (ok, asked, _) = flip(&mut d, &mut h, true, need);
        assert!(ok && asked.is_none() && h.can_undo());
    }

    /// Undo unpacks the step's old pixels into a new image: without room for
    /// it, it is refused and nothing changes.
    #[test]
    fn an_undo_without_room_to_unpack_is_refused() {
        let low = crate::memory::MemoryStatus {
            available: 1 << 20,
            physical: 1 << 20,
            total: 8 << 30,
        };
        let mut d = Document::new(peekture_doc::RgbaImage::new(5000, 4000));
        let mut h = History::with_budgets(200, crate::history::PIXEL_BUDGET, 0);
        run(&mut d, &mut h, "image.flipHorizontal", json!({})).unwrap();
        assert_eq!(h.undo_needs(), 5000 * 4000 * 4);
        let base = std::sync::Arc::as_ptr(&d.base);
        let mut s = Session::new(&mut d, &mut h, Vec::new());
        s.memory = Some(low);
        let err = execute_id(&mut s, "edit.undo", &json!({})).unwrap_err();
        assert!(err.0.contains("memory"), "{err}");
        assert!(std::sync::Arc::as_ptr(&d.base) == base);
        assert_eq!(h.undo_label(), Some("Flip Horizontal"));
        run(&mut d, &mut h, "edit.undo", json!({})).unwrap();
        assert!(!h.can_undo());
    }

    /// Cut Out holds three images at once, and a resize one more of the old
    /// and of the new size to keep what a filled rectangle hides from showing.
    #[test]
    fn all_images_held_at_once_are_counted() {
        let image = 80_000_000u64;
        // The buffer between, the new image and its render.
        let resized = 5000 * 2000 * 16 + 2 * image / 4;
        let cases = [
            (
                "image.cutOut",
                json!({ "from": 10, "to": 20 }),
                false,
                3 * image,
            ),
            ("image.resize", json!({ "width": 2500 }), false, resized),
            (
                "image.resize",
                json!({ "width": 2500 }),
                true,
                resized + image + image / 4,
            ),
        ];
        for (id, p, covered, need) in cases {
            for (free, fits) in [(need - 1, false), (need, true)] {
                let mut d = Document::new(peekture_doc::RgbaImage::new(5000, 4000));
                if covered {
                    let rect = Rect::from_xywh(100.0, 100.0, 300.0, 50.0);
                    let style = Style {
                        fill: peekture_doc::Color::BLUE,
                        ..Style::default()
                    };
                    d.add(ObjectKind::Shape { rect }, style);
                }
                let mut h = History::default();
                let mut s = Session::new(&mut d, &mut h, Vec::new());
                // 1 GB in all, of which 256 MB are kept back.
                s.memory = Some(crate::memory::MemoryStatus {
                    available: (256 << 20) + free,
                    physical: 1 << 30,
                    total: 1 << 30,
                });
                let done = execute_id(&mut s, id, &p);
                assert_eq!(done.is_ok(), fits, "{id} {covered} {free}: {done:?}");
            }
        }
    }

    #[test]
    fn a_resize_through_too_many_pixels_is_refused() {
        let mut d = Document::new(peekture_doc::RgbaImage::new(1000, 10));
        let mut h = History::default();
        let err = run(
            &mut d,
            &mut h,
            "image.resize",
            json!({ "width": 1, "height": 1_000_000 }),
        )
        .unwrap_err();
        assert!(err.0.contains("two steps"), "{err}");
        assert_eq!((d.width(), d.height()), (1000, 10));
    }

    #[test]
    fn work_needing_more_memory_than_is_free_is_refused() {
        let low = crate::memory::MemoryStatus {
            available: 1 << 20,
            physical: 1 << 20,
            total: 8 << 30,
        };
        let border = json!({ "effect": { "Border": { "width": 4, "color": { "r": 0, "g": 0, "b": 0, "a": 255 } } } });
        let cases = [
            ("image.canvasSize", json!({ "right": 10 })),
            (
                "image.crop",
                json!({ "x": 0, "y": 0, "width": 4000, "height": 4000 }),
            ),
            ("image.cutOut", json!({ "from": 10, "to": 20 })),
            (
                "image.liftSelection",
                json!({ "x": 5, "y": 5, "width": 9, "height": 9 }),
            ),
            ("image.flatten", json!({})),
            ("image.flattenAll", json!({})),
            ("image.flipHorizontal", json!({})),
            ("image.flipVertical", json!({})),
            ("image.resize", json!({ "width": 4000 })),
            ("image.rotate", json!({})),
            ("image.trim", json!({})),
            ("effects.add", border),
            (
                "object.add",
                json!({ "kind": { "Step": { "center": { "x": 5, "y": 5 }, "number": 1 } } }),
            ),
        ];
        // Flattening needs an object to flatten. Large enough (80 MB) that
        // the work is not small enough to always go ahead.
        let fresh = |id: &str, large: bool| {
            let mut d = if large {
                Document::new(peekture_doc::RgbaImage::new(5000, 4000))
            } else {
                doc()
            };
            if id.starts_with("image.flatten") {
                let step = ObjectKind::Step {
                    center: Pt::new(5.0, 5.0),
                    number: 1,
                    turn: peekture_doc::Object::STEP_TURN,
                    stretch: None,
                };
                d.add(step, Style::default());
            }
            d
        };
        for (id, p) in cases {
            let (mut d, mut h) = (fresh(id, true), History::default());
            let objects = d.objects.len();
            let base = std::sync::Arc::as_ptr(&d.base);
            let all: Vec<u64> = d.objects.iter().map(|o| o.id).collect();
            let mut s = Session::new(&mut d, &mut h, all.clone());
            s.memory = Some(low);
            let err = execute_id(&mut s, id, &p).unwrap_err();
            assert!(err.0.contains("memory"), "{id}: {err}");
            assert!(!h.can_undo(), "{id}: recorded");
            assert_eq!(std::sync::Arc::as_ptr(&d.base), base, "{id}: image changed");
            assert!(d.objects.len() == objects && d.effects.is_empty(), "{id}");
            let (mut d, mut h) = (fresh(id, false), History::default());
            let all: Vec<u64> = d.objects.iter().map(|o| o.id).collect();
            let mut s = Session::new(&mut d, &mut h, all);
            assert!(execute_id(&mut s, id, &p).is_ok(), "{id} without a status");
        }
    }

    #[test]
    fn a_selection_is_lifted_and_selected() {
        let area = |shape| json!({ "shape": shape, "x": 10, "y": 10, "width": 30, "height": 20 });
        let grey = image::Rgba([90, 90, 90, 255]);
        for p in [
            json!({ "x": 10, "y": 10, "width": 30, "height": 20 }),
            area("ellipse"),
            json!({ "shape": "polygon", "points": [[10, 10], [40, 10], [40, 30], [10, 30]] }),
        ] {
            for (fill, left) in [("transparent", [0; 4]), ("auto", grey.0)] {
                let grey = peekture_doc::RgbaImage::from_pixel(100, 80, grey);
                let (mut d, mut h) = (Document::new(grey), History::default());
                let was = d.clone();
                let mut p = p.clone();
                p["fill"] = fill.into();
                let mut s = Session::new(&mut d, &mut h, Vec::new());
                let out = execute_id(&mut s, "image.liftSelection", &p).unwrap();
                assert_eq!(s.selection, [out["id"].as_u64().unwrap()]);
                assert_eq!(s.doc.base.get_pixel(25, 20).0, left, "{p}");
                let r = s.doc.objects[0].bounds();
                assert_eq!(r, Rect::from_xywh(10.0, 10.0, 30.0, 20.0), "{p}");
                execute_id(&mut s, "edit.undo", &json!({})).unwrap();
                assert!(s.doc.same_as(&was));
            }
        }
    }

    #[test]
    fn hostile_params_are_errors() {
        let (mut d, mut h) = (doc(), History::default());
        for (id, p) in [
            ("image.resize", json!({ "width": 1e9 })),
            ("image.resize", json!({ "width": -3 })),
            ("image.resize", json!({ "width": 2.5 })),
            ("image.resize", json!({ "width": "wide" })),
            ("image.canvasSize", json!({ "left": -100 })),
            (
                "image.canvasSize",
                json!({ "right": 999_000, "bottom": 999_000 }),
            ),
            ("image.canvasSize", json!({ "right": 1_000_001 })),
            (
                "image.resize",
                json!({ "width": 1_000_000, "height": 1_000_000 }),
            ),
            (
                "image.crop",
                json!({ "x": 500, "y": 500, "width": 5, "height": 5 }),
            ),
            ("image.rotate", json!({ "direction": "up" })),
            ("image.cutOut", json!({ "from": 3 })),
            (
                "image.cutOut",
                json!({ "from": 3, "to": 9, "seam": "zigzag" }),
            ),
            ("image.cutOut", json!({ "from": 3, "to": 9, "seam": 2 })),
            ("image.cutOut", json!({ "from": 3, "to": 9, "seed": -1 })),
            ("image.liftSelection", json!({})),
            (
                "image.liftSelection",
                json!({ "x": 5, "y": 5, "width": 0, "height": 9 }),
            ),
            (
                "image.liftSelection",
                json!({ "x": 5, "y": 5, "width": -9, "height": 9 }),
            ),
            (
                "image.liftSelection",
                json!({ "x": 500, "y": 5, "width": 9, "height": 9 }),
            ),
            (
                "image.liftSelection",
                json!({ "shape": "star", "x": 5, "y": 5, "width": 9, "height": 9 }),
            ),
            (
                "image.liftSelection",
                json!({ "fill": 1, "x": 5, "y": 5, "width": 9, "height": 9 }),
            ),
            (
                "image.liftSelection",
                json!({ "fill": "red", "x": 5, "y": 5, "width": 9, "height": 9 }),
            ),
            ("image.liftSelection", json!({ "shape": "polygon" })),
            (
                "image.liftSelection",
                json!({ "shape": "polygon", "points": [[1, 1], [9, 9]] }),
            ),
            (
                "image.liftSelection",
                json!({ "shape": "polygon", "points": [[1, 1], [9, 9], [1]] }),
            ),
            (
                "image.liftSelection",
                json!({ "shape": "polygon", "points": [[1, 1], [9, 9], [1, "9"]] }),
            ),
            (
                "image.liftSelection",
                json!({ "shape": "polygon", "points": vec![[1, 1]; MAX_POINTS + 1] }),
            ),
            // A line: no area.
            (
                "image.liftSelection",
                json!({ "shape": "polygon", "points": [[1, 1], [9, 9], [20, 20]] }),
            ),
            ("object.add", json!({ "kind": "Arrow" })),
            ("object.add", json!({ "kind": { "HighlightArea": {} } })),
            (
                "object.add",
                json!({ "kind": { "HighlightArea": { "rect": {
                    "min": { "x": 900000, "y": 900000 }, "max": { "x": 900009, "y": 900009 },
                } } } }),
            ),
            ("object.add", json!({ "kind": { "Pen": { "points": [] } } })),
            (
                "object.add",
                json!({ "kind": { "Spotlight": {
                    "rect": { "min": { "x": 0, "y": 0 }, "max": { "x": 9, "y": 9 } },
                    "corners": [{ "x": 0, "y": 0 }, { "x": 1, "y": 0 }, { "x": 0, "y": 1.5 }],
                } } }),
            ),
            (
                "object.add",
                json!({ "kind": { "Spotlight": {
                    "rect": { "min": { "x": 0, "y": 0 }, "max": { "x": 9, "y": 9 } },
                    "corners": vec![json!({ "x": 0, "y": 0 }); MAX_POINTS + 1],
                } } }),
            ),
            (
                "object.add",
                json!({ "kind": { "Step": { "center": { "x": 5, "y": 5 }, "number": 1, "turn": 450 } } }),
            ),
            (
                "object.add",
                json!({ "kind": { "Step": { "center": { "x": 5, "y": 5 }, "number": 1, "stretch": { "x": 0, "y": 1 } } } }),
            ),
            (
                "object.add",
                json!({ "kind": { "Step": { "center": { "x": 5, "y": 5 }, "number": 1, "stretch": { "x": 1, "y": -1 } } } }),
            ),
            (
                "object.add",
                json!({ "kind": { "Step": { "center": { "x": 900000, "y": 900000 }, "number": 1 } } }),
            ),
            ("object.move", json!({ "ids": [42], "dx": 1 })),
            // Typing errors: each did nothing, or something else, in silence.
            ("object.move", json!({ "dX": 5 })),
            ("doc.info", json!({ "size": true })),
            (
                "image.crop",
                json!({ "x": 1, "y": 1, "width": 9, "height": 9, "w": 5 }),
            ),
            (
                "object.add",
                json!({ "kind": arrow()["kind"], "style": { "widht": 5 } }),
            ),
            ("object.setStyle", json!({ "style": { "width": 5 } })),
            ("effects.add", json!({ "effect": "Sparkle" })),
            // Larger than any image may be: it ended the program on render.
            (
                "effects.add",
                json!({ "effect": { "Border": { "width": 1e6, "color": { "r": 0, "g": 0, "b": 0, "a": 255 } } } }),
            ),
            (
                "effects.add",
                json!({ "effect": { "Shadow": { "offset": 1e6, "blur": 4, "color": { "r": 0, "g": 0, "b": 0, "a": 255 } } } }),
            ),
            ("effects.remove", json!({ "index": 0 })),
            ("nope", json!({})),
        ] {
            assert!(run(&mut d, &mut h, id, p.clone()).is_err(), "{id} {p}");
        }
        assert!(run(&mut d, &mut h, "doc.info", json!([1])).is_err());
        let mut deep = json!(1);
        for _ in 0..40 {
            deep = json!([deep]);
        }
        assert!(run(&mut d, &mut h, "doc.info", json!({ "x": deep })).is_err());
        // Nothing was recorded and the image is untouched.
        assert!(!h.can_undo());
        assert_eq!((d.width(), d.height()), (100, 80));
    }

    #[test]
    fn a_panicking_command_leaves_everything_as_it_was() {
        let (mut d, mut h) = (doc(), History::default());
        run(&mut d, &mut h, "object.add", arrow()).unwrap();
        let mut s = Session::new(&mut d, &mut h, vec![1]);
        let err = guarded(&mut s, "Break…", |s| {
            s.doc.objects.clear();
            s.selection.clear();
            assert!(s.history.push(
                "half done",
                Document::new(peekture_doc::RgbaImage::new(1, 1)),
                &Document::default(),
            ));
            s.changed = true;
            panic!("boom");
        })
        .unwrap_err();
        assert!(err.0.starts_with("Break failed (boom)"), "{err}");
        assert_eq!(s.doc.objects.len(), 1);
        assert_eq!(s.selection, vec![1]);
        assert!(!s.changed);
        assert_ne!(s.history.undo_label(), Some("half done"));
        execute_id(&mut s, "edit.undo", &json!({})).unwrap();
        assert!(s.doc.objects.is_empty());
        assert!(!s.history.can_undo());
    }

    /// Junk for every parameter name the commands read, in every shape.
    fn junk() -> Vec<Value> {
        let names = [
            "width",
            "height",
            "x",
            "y",
            "left",
            "right",
            "top",
            "bottom",
            "direction",
            "ids",
            "id",
            "kind",
            "style",
            "dx",
            "dy",
            "index",
            "effect",
            "from",
            "to",
            "percent",
            "keepAspect",
            "vertical",
            "seam",
            "seed",
            "start",
            "end",
            "shape",
            "points",
            "fill",
        ];
        let shapes = [
            json!(null),
            json!(true),
            json!(-1),
            json!(0),
            json!(0.5),
            json!(1e6),
            json!(-1e6),
            json!("x"),
            json!([]),
            json!([1e6, -1]),
            json!({}),
            json!({ "x": "y" }),
        ];
        let mut out = vec![json!(null), json!({})];
        for shape in &shapes {
            out.push(Value::Object(
                names
                    .iter()
                    .map(|n| ((*n).to_owned(), shape.clone()))
                    .collect(),
            ));
            for n in names {
                out.push(json!({ n: shape }));
            }
        }
        // Selections that are well formed but odd.
        for shape in ["rectangle", "ellipse", "polygon"] {
            for fill in ["transparent", "auto"] {
                for (at, size) in [(-1e6, 1e6), (0.0, 1e6), (0.5, 0.1), (-3.0, 9.0)] {
                    out.push(json!({
                        "shape": shape, "fill": fill,
                        "x": at, "y": at, "width": size, "height": size,
                        "points": [[at, at], [size, at], [at, size], [size, 1e6]],
                    }));
                }
            }
        }
        out
    }

    /// Documents in the states commands care about: tiny, with objects and
    /// a selection, with history to undo and redo.
    fn states() -> Vec<(Document, History, Vec<u64>)> {
        let tiny = (
            Document::new(peekture_doc::RgbaImage::new(1, 1)),
            History::default(),
            Vec::new(),
        );
        let (mut d, mut h) = (doc(), History::default());
        run(&mut d, &mut h, "object.add", arrow()).unwrap();
        let text = json!({ "kind": { "Text": { "rect": { "min": { "x": 1, "y": 1 }, "max": { "x": 30, "y": 12 } }, "text": "hi" } } });
        run(&mut d, &mut h, "object.add", text).ok();
        run(
            &mut d,
            &mut h,
            "effects.add",
            json!({ "effect": "Grayscale" }),
        )
        .ok();
        run(&mut d, &mut h, "edit.undo", json!({})).ok();
        let ids: Vec<u64> = d.objects.iter().map(|o| o.id).collect();
        vec![tiny, (doc(), History::default(), Vec::new()), (d, h, ids)]
    }

    #[test]
    fn no_command_panics_on_junk() {
        for (d, h, sel) in states() {
            for c in specs() {
                for p in junk() {
                    let (mut d, mut h) = (d.clone(), h.clone());
                    let mut s = Session::new(&mut d, &mut h, sel.clone());
                    // Unguarded on purpose: a panic fails the test.
                    if check_params(&p).is_ok() && (c.enabled)(&s).is_ok() {
                        let before = s.doc.clone();
                        let out = (c.run)(&mut s, &p);
                        if out.is_ok() {
                            growth_need(&before, s.doc)
                                .unwrap_or_else(|e| panic!("{} {p}: {e}", c.id));
                        }
                    }
                }
            }
        }
    }

    #[test]
    fn moving_far_off_canvas_is_refused() {
        let (mut d, mut h) = (doc(), History::default());
        run(&mut d, &mut h, "object.add", arrow()).unwrap();
        let before = d.objects[0].bounds();
        let p = json!({ "ids": [d.objects[0].id], "dx": 999_999 });
        assert!(run(&mut d, &mut h, "object.move", p).is_err());
        assert_eq!(d.objects[0].bounds(), before);
    }

    /// Added or changed to have its lens beside it, a magnifier gets a source,
    /// and loses it with the lens in place.
    #[test]
    fn a_magnifiers_lens_follows_its_style() {
        let (mut d, mut h) = (doc(), History::default());
        let kind = json!({ "Magnify": { "rect": { "min": { "x": 10, "y": 10 }, "max": { "x": 20, "y": 20 } } } });
        let add = json!({ "kind": kind, "style": { "lens_apart": true, "zoom": 3 } });
        let id = run(&mut d, &mut h, "object.add", add).unwrap()["id"].clone();
        let part = Rect::from_xywh(10.0, 10.0, 10.0, 10.0);
        let source = |d: &Document| d.objects[0].lens_source();
        assert_eq!(source(&d), Some(part));
        let mut style = |d: &mut Document, style: Value| {
            run(
                d,
                &mut h,
                "object.setStyle",
                json!({ "ids": [id], "style": style }),
            )
            .unwrap();
        };
        style(&mut d, json!({ "lens_apart": false }));
        assert_eq!(source(&d), None);
        style(&mut d, json!({ "lens_apart": true }));
        assert_eq!(source(&d), Some(part));
        // A source given is kept, whatever the style says.
        let kind = json!({ "Magnify": {
            "rect": { "min": { "x": 30, "y": 10 }, "max": { "x": 50, "y": 30 } },
            "source": { "min": { "x": 4, "y": 4 }, "max": { "x": 14, "y": 14 } }
        } });
        run(&mut d, &mut h, "object.add", json!({ "kind": kind })).unwrap();
        assert_eq!(
            d.objects[1].lens_source().unwrap().center(),
            Pt::new(9.0, 9.0)
        );
    }

    /// A number that is not finite is saved as `null`, and the file no longer
    /// opened.
    #[test]
    fn the_corners_of_a_spotlight_are_brought_into_its_box() {
        let mut doc = Document::new(image::RgbaImage::new(20, 20));
        let kind = ObjectKind::Spotlight {
            rect: Rect::from_xywh(0.0, 0.0, 10.0, 10.0),
            corners: vec![Pt::new(f32::INFINITY, -3.0), Pt::new(0.5, 7.0)],
        };
        doc.add(kind, Default::default());
        numbers_into_range(&mut doc);
        let ObjectKind::Spotlight { corners, .. } = &doc.objects[0].kind else {
            panic!("{:?}", doc.objects);
        };
        assert_eq!(corners, &[Pt::new(0.0, 0.0), Pt::new(0.5, 1.0)]);
    }
}
